use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{anyhow, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{children, publish, read_file, Operation, MAX_GRAPH, VERSION};

const MAX_RECORDS: usize = 24;
const MAX_MANIFEST: u64 = 8192;
const MAX_REGISTRY: u64 = 256 * 1024;

#[derive(Clone, Serialize, Deserialize)]
struct Projection {
    id: String,
    root: PathBuf,
    manifest_path: PathBuf,
    manifest: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    approval: Option<String>,
    generation: u64,
    #[serde(default)]
    attempts: u64,
    #[serde(default)]
    history: Vec<u64>,
    #[serde(default)]
    pinned: Option<u64>,
    #[serde(default)]
    watching: bool,
    #[serde(default)]
    canvas: super::canvas::Canvas,
    last_success: Option<u64>,
    status: Status,
    diagnostic: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Registered,
    Extracting,
    Ready,
    Stale,
    Failed,
}

impl Projection {
    fn info(&self) -> Value {
        let mut result = serde_json::to_value(self).expect("Serializable projection");
        result["authorized"] = json!(self.approval.is_some());
        result["viewer"] = json!(self.id);
        result
            .as_object_mut()
            .expect("Projection object")
            .remove("approval");
        result
    }

    fn artifact(&self) -> String {
        self.generation_file(self.generation)
    }

    fn generation_file(&self, generation: u64) -> String {
        format!("{}-{}.json", self.id, generation)
    }
}

pub(super) struct Registry {
    directory: PathBuf,
    journal: super::journal::Journal,
    records: BTreeMap<String, Projection>,
    viewer: Option<children::Viewer>,
    shown: BTreeMap<String, u64>,
}

impl Registry {
    pub fn open(directory: &Path) -> Result<Self> {
        let path = directory.join("registry.json");
        let records = if path.try_exists()? {
            serde_json::from_slice::<BTreeMap<String, Projection>>(&read_file(
                &path,
                MAX_REGISTRY,
            )?)?
        } else {
            BTreeMap::new()
        };
        ensure!(records.len() <= MAX_RECORDS, "Registry exceeds capacity");
        let mut registry = Self {
            directory: directory.to_owned(),
            journal: super::journal::Journal::new()?,
            records,
            viewer: None,
            shown: BTreeMap::new(),
        };
        let mut recovered = registry.records.clone();
        for (id, record) in &mut recovered {
            ensure!(
                id == &record.id && id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()),
                "Invalid projection identity in registry"
            );
            if record.history.is_empty() && record.generation > 0 {
                record.history.push(record.generation);
            }
            ensure!(record.history.len() <= 4, "Invalid history length");
            if record.status == Status::Extracting {
                record.status = Status::Stale;
                record.diagnostic = Some("Runtime stopped during extraction".to_owned());
            }
        }
        registry.commit(recovered)?;
        let kept: BTreeSet<_> = registry
            .records
            .values()
            .flat_map(|record| {
                record
                    .history
                    .iter()
                    .map(|generation| record.generation_file(*generation))
            })
            .collect();
        for item in fs::read_dir(directory)? {
            let item = item?;
            let name = item.file_name();
            if let Some(name) = name.to_str() {
                if artifact_name(name) && !kept.contains(name) {
                    fs::remove_file(item.path())?;
                }
            }
        }
        Ok(registry)
    }

    fn commit(&mut self, records: BTreeMap<String, Projection>) -> Result<()> {
        let bytes = serde_json::to_vec(&records)?;
        ensure!(
            bytes.len() as u64 <= MAX_REGISTRY,
            "Projection metadata exceeds registry capacity"
        );
        publish(&self.directory.join("registry.json"), &bytes)?;
        self.records = records;
        Ok(())
    }

    fn update(&mut self, record: Projection) -> Result<()> {
        let mut records = self.records.clone();
        records.insert(record.id.clone(), record);
        self.commit(records)
    }

    fn record(&self, id: &str) -> Result<&Projection> {
        self.records
            .get(id)
            .with_context(|| format!("Unknown projection {id}"))
    }

    pub fn apply(&mut self, operation: Operation) -> Result<Value> {
        match operation {
            Operation::Status { id: Some(id) } => Ok(self.record(&id)?.info()),
            Operation::Status { id: None } => Ok(
                json!({"running": true, "version": VERSION, "pid": std::process::id(), "projections": self.records.len(), "viewer_pid": self.viewer.as_ref().map(children::Viewer::pid)}),
            ),
            Operation::List => Ok(json!(self
                .records
                .values()
                .map(Projection::info)
                .collect::<Vec<_>>())),
            Operation::Register {
                root,
                manifest,
                authorize,
            } => self.register(&root, manifest.as_deref(), authorize),
            Operation::Get { id } => {
                let record = self.record(&id)?;
                let mut result = record.info();
                if record.generation > 0 {
                    result["graph"] = serde_json::from_slice(&read_file(
                        &self.directory.join(record.artifact()),
                        MAX_GRAPH,
                    )?)?;
                }
                Ok(result)
            }
            Operation::CanvasState { id } => {
                self.reconcile_selection(&id)?;
                self.canvas_state(&id)
            }
            Operation::CanvasEdit { id, revision, edit } => {
                self.reconcile_selection(&id)?;
                let mut record = self.record(&id)?.clone();
                let graph = if record.generation > 0 {
                    self.graph(&record, record.generation)?
                } else {
                    Value::Null
                };
                let kind = record
                    .canvas
                    .edit(&graph, record.generation, revision, edit)?;
                self.update(record.clone())?;
                self.event(kind, &id, Some(record.generation), None);
                let mut result = self.canvas_state(&id)?;
                if let Err(error) = self.sync_canvas(&record, &graph) {
                    result["viewer_diagnostic"] = json!(format!("{error:#}"));
                }
                Ok(result)
            }
            Operation::Watch { .. } => unreachable!("Handled by scheduler"),
            Operation::Activity { activity } => {
                self.journal.activity(activity)?;
                Ok(Value::Null)
            }
            Operation::Events { epoch, after } => Ok(self.journal.read(epoch.as_deref(), after)),
            Operation::History { id } => {
                let record = self.record(&id)?;
                Ok(
                    json!({"id": id, "generation": record.generation, "retained": record.history, "pinned": record.pinned}),
                )
            }
            Operation::Pin { id, generation } => {
                let mut record = self.record(&id)?.clone();
                ensure!(
                    generation.is_none_or(|generation| record.history.contains(&generation)),
                    "Generation is not retained"
                );
                record.pinned = generation;
                self.update(record.clone())?;
                Ok(json!({"id": id, "pinned": record.pinned}))
            }
            Operation::Generation { id, generation } => {
                let record = self.record(&id)?;
                Ok(
                    json!({"id": id, "generation": generation, "graph": self.graph(record, generation)?}),
                )
            }
            Operation::Compare { id, from, to } => {
                let record = self.record(&id)?;
                let left = self.graph(record, from)?;
                let right = self.graph(record, to)?;
                Ok(
                    json!({"id": id, "from": from, "to": to, "diff": super::graph::compare(&left, &right)?}),
                )
            }
            Operation::Query {
                id,
                generation,
                query,
            } => {
                let record = self.record(&id)?;
                let generation = generation.unwrap_or(record.generation);
                let graph = self.graph(record, generation)?;
                Ok(
                    json!({"id": id, "generation": generation, "result": super::graph::query(&graph, query)?}),
                )
            }
            Operation::Refresh { .. } | Operation::RefreshAsync { .. } => {
                unreachable!("Handled by scheduler")
            }
            Operation::Show { id } => self.show(id.as_deref()),
            Operation::Remove { id } => self.remove(&id),
            Operation::Stop => unreachable!("Handled by service"),
        }
    }

    fn canvas_state(&self, id: &str) -> Result<Value> {
        let record = self.record(id)?;
        let graph = if record.generation > 0 {
            self.graph(record, record.generation)?
        } else {
            Value::Null
        };
        Ok(
            json!({"id": id, "generation": record.generation, "canvas": record.canvas.state(&graph)?}),
        )
    }

    fn sync_canvas(&mut self, record: &Projection, graph: &Value) -> Result<()> {
        let Some(viewer) = &mut self.viewer else {
            return Ok(());
        };
        if self.shown.get(&record.id) != Some(&record.generation) {
            return Ok(());
        }
        viewer.send(
            record
                .canvas
                .message(&record.id, record.generation, graph)?,
        )?;
        Ok(())
    }

    fn reconcile_selection(&mut self, id: &str) -> Result<()> {
        let mut record = self.record(id)?.clone();
        if self.shown.get(id) != Some(&record.generation) {
            return Ok(());
        }
        let Some(viewer) = &mut self.viewer else {
            return Ok(());
        };
        if !viewer.running()? {
            return Ok(());
        }
        let response = viewer.send(json!({"operation": "inspect", "viewer": id}))?;
        if response["human"] != true || response["structural_generation"] != record.generation {
            return Ok(());
        }
        let graph = self.graph(&record, record.generation)?;
        let selection = response["selection"].as_str().map(str::to_owned);
        if let Some(kind) =
            record
                .canvas
                .select_from_viewer(&graph, record.generation, selection)?
        {
            self.update(record.clone())?;
            self.event(kind, id, Some(record.generation), None);
            self.sync_canvas(&record, &graph)?;
        }
        Ok(())
    }

    fn graph(&self, record: &Projection, generation: u64) -> Result<Value> {
        ensure!(
            record.history.contains(&generation),
            "Generation is not retained"
        );
        Ok(serde_json::from_slice(&read_file(
            &self.directory.join(record.generation_file(generation)),
            MAX_GRAPH,
        )?)?)
    }

    fn register(&mut self, root: &Path, selection: Option<&str>, authorize: bool) -> Result<Value> {
        let root = root.canonicalize()?;
        ensure!(
            root.is_dir() && root.to_str().is_some(),
            "Expected a UTF-8 project directory"
        );
        let mut matches = BTreeMap::new();
        for folder in [".github/projections", ".projections"] {
            let directory = root.join(folder);
            if !directory.try_exists()? {
                continue;
            }
            ensure!(
                directory.canonicalize()?.starts_with(&root),
                "Manifest directory escapes project"
            );
            for (index, item) in fs::read_dir(directory)?.enumerate() {
                ensure!(index < 128, "Manifest directory exceeds 128 direct entries");
                let item = item?;
                let path = item.path();
                if path.extension().and_then(|x| x.to_str()) != Some("json")
                    || !item.file_type()?.is_file()
                {
                    continue;
                }
                let Ok((definition, _)) = manifest(&root, &path) else {
                    continue;
                };
                let name = definition["id"]
                    .as_str()
                    .context("Missing manifest ID")?
                    .to_owned();
                if selection.is_some_and(|selection| selection != name) {
                    continue;
                }
                ensure!(
                    matches
                        .insert(name.to_owned(), (path, definition))
                        .is_none(),
                    "Duplicate projection {name}"
                );
                ensure!(
                    matches.len() <= MAX_RECORDS,
                    "Select an individual manifest"
                );
            }
        }
        ensure!(
            !matches.is_empty(),
            "No compatible projection manifest found"
        );
        let mut records = self.records.clone();
        let mut registered = Vec::new();
        for (name, (path, manifest)) in matches {
            let hash = blake3::hash(&serde_json::to_vec(&(&root, &name))?);
            let id = hash.to_hex()[..32].to_owned();
            let previous = records.remove(&id);
            let approval = if authorize {
                Some(fingerprint(&root, &path)?)
            } else {
                previous.as_ref().and_then(|old| old.approval.clone())
            };
            let record = Projection {
                id: id.clone(),
                root: root.clone(),
                manifest_path: path,
                manifest,
                approval,
                generation: previous.as_ref().map_or(0, |old| old.generation),
                attempts: previous.as_ref().map_or(0, |old| old.attempts),
                watching: previous.as_ref().is_some_and(|old| old.watching),
                canvas: previous
                    .as_ref()
                    .map_or_else(Default::default, |old| old.canvas.clone()),
                pinned: previous.as_ref().and_then(|old| old.pinned),
                history: previous
                    .as_ref()
                    .map_or_else(Vec::new, |old| old.history.clone()),
                last_success: previous.as_ref().and_then(|old| old.last_success),
                status: previous.as_ref().map_or(Status::Registered, |old| {
                    if old.status == Status::Extracting && authorize {
                        Status::Stale
                    } else {
                        old.status
                    }
                }),
                diagnostic: previous.and_then(|old| old.diagnostic),
            };
            registered.push(record.info());
            records.insert(id, record);
        }
        ensure!(records.len() <= MAX_RECORDS, "Projection registry is full");
        self.commit(records)?;
        for record in &registered {
            if let Some(id) = record["id"].as_str() {
                self.event(
                    super::journal::Kind::ProjectionRegistered,
                    id,
                    record["generation"].as_u64(),
                    None,
                );
            }
        }
        Ok(json!(registered))
    }

    pub(super) fn begin(&mut self, id: &str) -> Result<Option<Extraction>> {
        let mut record = self.record(id)?.clone();
        let approval = record.approval.clone().context(
            "Authorize this extractor with ferrite projections register ROOT MANIFEST --authorize",
        )?;
        if fingerprint(&record.root, &record.manifest_path)
            .ok()
            .as_deref()
            != Some(&approval)
        {
            record.status = Status::Stale;
            record.approval = None;
            record.diagnostic =
                Some("Extractor definition or declared source changed; authorize again".into());
            self.update(record)?;
            return Ok(None);
        }
        record.status = Status::Extracting;
        record.attempts = record
            .attempts
            .checked_add(1)
            .context("Attempt counter exhausted")?;
        record.diagnostic = None;
        self.update(record.clone())?;
        self.event(
            super::journal::Kind::ExtractionStarted,
            id,
            Some(record.generation),
            Some(record.attempts),
        );
        Ok(Some(Extraction {
            record,
            directory: self.directory.clone(),
            approval,
        }))
    }

    pub(super) fn watch_specs(
        &self,
        change: Option<(&str, bool)>,
    ) -> Result<Vec<super::watcher::Spec>> {
        self.records
            .values()
            .filter(|record| {
                change
                    .filter(|(id, _)| *id == record.id)
                    .map_or(record.watching, |(_, on)| on)
            })
            .map(|record| {
                super::watcher::Spec::new(
                    &record.id,
                    &record.root,
                    &record.manifest_path,
                    &record.manifest,
                )
            })
            .collect()
    }

    pub(super) fn set_watch(&mut self, id: &str, enabled: bool) -> Result<Value> {
        let mut record = self.record(id)?.clone();
        record.watching = enabled;
        self.update(record.clone())?;
        Ok(record.info())
    }

    pub(super) fn invalidate(
        &mut self,
        id: &str,
        approval_changed: bool,
        overflow: bool,
    ) -> Result<bool> {
        let mut record = self.record(id)?.clone();
        let kind = super::journal::Kind::ProjectionInvalidated;
        if record.status != Status::Stale
            || approval_changed && record.approval.is_some()
            || overflow
        {
            record.status = Status::Stale;
            if approval_changed {
                record.approval = None;
                record.diagnostic =
                    Some("Extractor definition or declared source changed; authorize again".into());
            } else if overflow {
                record.diagnostic = Some(
                    "Filesystem watch coverage lost; verify inputs and re-enable the watch".into(),
                );
            }
            self.update(record.clone())?;
            self.event(kind, id, Some(record.generation), Some(record.attempts));
        }
        Ok(record.approval.is_some() && !overflow)
    }

    pub(super) fn event(
        &mut self,
        kind: super::journal::Kind,
        id: &str,
        generation: Option<u64>,
        attempt: Option<u64>,
    ) {
        self.journal.push(kind, id, generation, attempt);
    }

    pub(super) fn directory(&self) -> &Path {
        &self.directory
    }

    pub(super) fn info(&self, id: &str) -> Result<Value> {
        Ok(self.record(id)?.info())
    }

    pub(super) fn finish(&mut self, job: &Extraction, result: Result<Vec<u8>>) -> Result<Value> {
        let mut record = self.record(&job.record.id)?.clone();
        let id = job.record.id.as_str();
        ensure!(
            record.attempts == job.record.attempts && record.status == Status::Extracting,
            "Extraction superseded before publication"
        );
        if record.approval.as_deref() != Some(&job.approval)
            || fingerprint(&record.root, &record.manifest_path)
                .ok()
                .as_deref()
                != Some(&job.approval)
        {
            record.status = Status::Stale;
            record.approval = None;
            record.diagnostic =
                Some("Extractor definition or declared source changed; authorize again".into());
            self.update(record.clone())?;
            return Ok(record.info());
        }
        let prior = (record.generation > 0).then(|| record.artifact());
        match result {
            Ok(graph) => {
                record.last_success = Some(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs());
                record.status = Status::Ready;
                if let Some(prior) = &prior {
                    let old = read_file(&self.directory.join(prior), MAX_GRAPH)?;
                    if payload(&old)? == payload(&graph)? {
                        self.update(record.clone())?;
                        self.event(
                            super::journal::Kind::ExtractionCompleted,
                            id,
                            Some(record.generation),
                            Some(record.attempts),
                        );
                        return Ok(record.info());
                    }
                }
                record.generation = record
                    .generation
                    .checked_add(1)
                    .context("Generation exhausted")?;
                publish(&self.directory.join(record.artifact()), &graph)?;
                record.history.push(record.generation);
                let evicted = (record.history.len() > 4).then(|| {
                    let index = record
                        .history
                        .iter()
                        .position(|generation| Some(*generation) != record.pinned)
                        .expect("At most one generation is pinned");
                    record.history.remove(index)
                });
                self.update(record.clone())?;
                self.event(
                    super::journal::Kind::ExtractionCompleted,
                    id,
                    Some(record.generation),
                    Some(record.attempts),
                );
                self.event(
                    super::journal::Kind::GenerationPublished,
                    id,
                    Some(record.generation),
                    Some(record.attempts),
                );
                if let Some(old) = evicted {
                    let _ = fs::remove_file(self.directory.join(record.generation_file(old)));
                }
                if self.shown.contains_key(id) {
                    if let Err(error) = self.show(Some(id)) {
                        record.diagnostic = Some(
                            format!("Graph published; viewer update failed: {error:#}")
                                .chars()
                                .take(2048)
                                .collect(),
                        );
                        self.update(record.clone())?;
                        self.event(
                            super::journal::Kind::ViewerSynchronizationFailed,
                            id,
                            Some(record.generation),
                            Some(record.attempts),
                        );
                    } else {
                        self.event(
                            super::journal::Kind::ViewerSynchronized,
                            id,
                            Some(record.generation),
                            Some(record.attempts),
                        );
                    }
                }
            }
            Err(error) => {
                record.status = Status::Failed;
                record.diagnostic = Some(format!("{error:#}").chars().take(2048).collect());
                self.update(record.clone())?;
                self.event(
                    super::journal::Kind::ExtractionFailed,
                    id,
                    Some(record.generation),
                    Some(record.attempts),
                );
            }
        }
        Ok(record.info())
    }

    fn show(&mut self, id: Option<&str>) -> Result<Value> {
        if let Some(id) = id {
            self.reconcile_selection(id)?;
        }
        let record = id.map(|id| self.record(id).cloned()).transpose()?;
        if let Some(record) = &record {
            ensure!(
                record.generation > 0,
                "Refresh this projection before opening its viewer"
            );
        }
        if let Some(viewer) = &mut self.viewer {
            if !viewer.running()? {
                self.viewer.take();
                self.shown.clear();
            }
        }
        if self.viewer.is_none() {
            self.viewer = Some(children::Viewer::start(
                &children::bundled()?,
                &self.directory,
            )?);
        }
        let viewer = self.viewer.as_mut().context("Viewer unavailable")?;
        let url = viewer.url.clone();
        if let Some(record) = record {
            if self.shown.get(&record.id) != Some(&record.generation) {
                let document = self.directory.join(record.artifact());
                viewer.send(
                    json!({"operation": "show", "viewer": record.id, "document": document}),
                )?;
                self.shown.insert(record.id.clone(), record.generation);
                let graph = self.graph(&record, record.generation)?;
                self.sync_canvas(&record, &graph)?;
            }
            let mut result = record.info();
            result["url"] = json!(format!("{}?viewer={}", url, record.id));
            return Ok(result);
        }
        Ok(json!({"url": url, "viewer": "default"}))
    }

    fn remove(&mut self, id: &str) -> Result<Value> {
        let record = self.record(id)?.clone();
        let mut records = self.records.clone();
        records.remove(id);
        self.commit(records)?;
        if self.shown.remove(id).is_some() {
            if let Some(viewer) = &mut self.viewer {
                if viewer
                    .send(json!({"operation": "remove", "viewer": id}))
                    .is_err()
                {
                    self.viewer.take();
                    self.shown.clear();
                }
            }
        }
        for generation in &record.history {
            let _ = fs::remove_file(self.directory.join(record.generation_file(*generation)));
        }
        self.event(
            super::journal::Kind::ProjectionRemoved,
            id,
            Some(record.generation),
            None,
        );
        Ok(json!({"id": id, "removed": true}))
    }

    pub fn shutdown(&mut self) {
        self.viewer.take();
    }
}

pub(super) struct Extraction {
    record: Projection,
    directory: PathBuf,
    approval: String,
}

impl Extraction {
    pub fn run(&self, cancel: &AtomicBool) -> Result<Vec<u8>> {
        let executable = children::bundled()?;
        ensure!(!cancel.load(Ordering::Acquire), "Extraction cancelled");
        ensure!(
            fingerprint(&self.record.root, &self.record.manifest_path)? == self.approval,
            "Extractor authorization changed while queued"
        );
        let graph = children::extract(
            &executable,
            &self.directory,
            &self.record.root,
            &self.record.manifest,
            cancel,
        )?;
        let value: Value = serde_json::from_slice(&graph)?;
        ensure!(
            value["format"] == "projections.extraction"
                && value["version"] == 0
                && value["projection"]["id"] == self.record.manifest["id"]
                && value["extraction"]["entities"].is_array(),
            "Upstream returned an unexpected document"
        );
        Ok(graph)
    }
}

fn payload(bytes: &[u8]) -> Result<[u8; 32]> {
    let value: Value = serde_json::from_slice(bytes)?;
    Ok(*blake3::hash(&serde_json::to_vec(&value["extraction"])?).as_bytes())
}

fn artifact_name(name: &str) -> bool {
    let Some((id, generation)) = name
        .strip_suffix(".json")
        .and_then(|name| name.split_once('-'))
    else {
        return false;
    };
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) && generation.parse::<u64>().is_ok()
}

fn manifest(root: &Path, path: &Path) -> Result<(Value, Vec<u8>)> {
    ensure!(
        path.canonicalize()?.starts_with(root),
        "Manifest escapes the project"
    );
    let bytes = read_file(path, MAX_MANIFEST)?;
    let value: Value = serde_json::from_slice(&bytes)?;
    let id = value["id"]
        .as_str()
        .ok_or_else(|| anyhow!("Manifest missing id"))?;
    ensure!(
        !id.is_empty()
            && id.len() < 100
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
        "Invalid manifest id"
    );
    ensure!(
        value["renderer"] == "graph"
            && value["extractor"]["command"].is_array()
            && value["extractor"]["access"] == "files",
        "Expected a file extractor with the built-in graph renderer"
    );
    Ok((value, bytes))
}

fn fingerprint(root: &Path, path: &Path) -> Result<String> {
    let (value, bytes) = manifest(root, path)?;
    let mut hash = blake3::Hasher::new();
    hash.update(blake3::hash(&bytes).as_bytes());
    let sources = value["extractor"]["sources"]
        .as_array()
        .context("Declare extractor source paths")?;
    ensure!(
        !sources.is_empty() && sources.len() <= 32,
        "Expected 1 to 32 extractor sources"
    );
    for source in sources {
        let source = root
            .join(source.as_str().context("Invalid extractor source")?)
            .canonicalize()?;
        ensure!(source.starts_with(root), "Extractor source escapes project");
        hash.update(blake3::hash(&read_file(&source, 1024 * 1024)?).as_bytes());
    }
    Ok(hash.finalize().to_hex().to_string())
}
