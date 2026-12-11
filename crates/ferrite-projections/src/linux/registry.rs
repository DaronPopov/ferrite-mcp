use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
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
        format!("{}-{}.json", self.id, self.generation)
    }
}

pub(super) struct Registry {
    directory: PathBuf,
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
            if record.status == Status::Extracting {
                record.status = Status::Stale;
                record.diagnostic = Some("Runtime stopped during extraction".to_owned());
            }
        }
        registry.commit(recovered)?;
        let kept: BTreeSet<_> = registry
            .records
            .values()
            .filter(|record| record.generation > 0)
            .map(Projection::artifact)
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
            Operation::Refresh { id } => self.refresh(&id),
            Operation::Show { id } => self.show(id.as_deref()),
            Operation::Remove { id } => self.remove(&id),
            Operation::Stop => unreachable!("Handled by service"),
        }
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
                last_success: previous.as_ref().and_then(|old| old.last_success),
                status: previous
                    .as_ref()
                    .map_or(Status::Registered, |old| old.status),
                diagnostic: previous.and_then(|old| old.diagnostic),
            };
            registered.push(record.info());
            records.insert(id, record);
        }
        ensure!(records.len() <= MAX_RECORDS, "Projection registry is full");
        self.commit(records)?;
        Ok(json!(registered))
    }

    fn refresh(&mut self, id: &str) -> Result<Value> {
        let mut record = self.record(id)?.clone();
        let approval = record.approval.clone().context(
            "Authorize this extractor with ferrite projections register ROOT MANIFEST --authorize",
        )?;
        if fingerprint(&record.root, &record.manifest_path)? != approval {
            record.status = Status::Stale;
            record.diagnostic =
                Some("Extractor definition or declared source changed; authorize again".into());
            self.update(record.clone())?;
            return Ok(record.info());
        }
        let executable = children::bundled()?;
        let prior = (record.generation > 0).then(|| record.artifact());
        record.status = Status::Extracting;
        record.diagnostic = None;
        self.update(record.clone())?;
        let result = (|| -> Result<Vec<u8>> {
            let graph =
                children::extract(&executable, &self.directory, &record.root, &record.manifest)?;
            ensure!(
                fingerprint(&record.root, &record.manifest_path)? == approval,
                "Extractor definition changed during execution"
            );
            let value: Value = serde_json::from_slice(&graph)?;
            ensure!(
                value["format"] == "projections.extraction"
                    && value["version"] == 0
                    && value["projection"]["id"] == record.manifest["id"]
                    && value["extraction"]["entities"].is_array(),
                "Upstream returned an unexpected document"
            );
            Ok(graph)
        })();
        match result {
            Ok(graph) => {
                record.generation = record
                    .generation
                    .checked_add(1)
                    .context("Generation exhausted")?;
                record.last_success = Some(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs());
                record.status = Status::Ready;
                publish(&self.directory.join(record.artifact()), &graph)?;
                self.update(record.clone())?;
                if let Some(old) = prior {
                    let _ = fs::remove_file(self.directory.join(old));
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
                    }
                }
            }
            Err(error) => {
                record.status = Status::Failed;
                record.diagnostic = Some(format!("{error:#}").chars().take(2048).collect());
                self.update(record.clone())?;
            }
        }
        Ok(record.info())
    }

    fn show(&mut self, id: Option<&str>) -> Result<Value> {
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
        if let Some(record) = record {
            if self.shown.get(&record.id) != Some(&record.generation) {
                let document = self.directory.join(record.artifact());
                viewer.send(
                    json!({"operation": "show", "viewer": record.id, "document": document}),
                )?;
                self.shown.insert(record.id.clone(), record.generation);
            }
            let mut result = record.info();
            result["url"] = json!(format!("{}?viewer={}", viewer.url, record.id));
            return Ok(result);
        }
        Ok(json!({"url": viewer.url, "viewer": "default"}))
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
        if record.generation > 0 {
            let _ = fs::remove_file(self.directory.join(record.artifact()));
        }
        Ok(json!({"id": id, "removed": true}))
    }

    pub fn shutdown(&mut self) {
        self.viewer.take();
    }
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
