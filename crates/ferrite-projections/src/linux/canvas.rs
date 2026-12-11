use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::journal::Kind;
use crate::CanvasEdit;

const MAX_ANNOTATIONS: usize = 8;
const MAX_SELECTION: usize = 8;
const MAX_TEXT: usize = 512;
const MAX_ID: usize = 256;

#[derive(Clone, Default, Deserialize, Serialize)]
pub(super) struct Canvas {
    revision: u64,
    focus: Option<String>,
    selected: Vec<String>,
    annotations: BTreeMap<u64, Annotation>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Annotation {
    entity: Option<String>,
    generation: u64,
    author: String,
    kind: Value,
    text: String,
    created: u64,
    modified: u64,
}

impl Canvas {
    pub fn state(&self, graph: &Value) -> Result<Value> {
        let annotations = self
            .annotations
            .iter()
            .map(|(id, note)| {
                let mut value = serde_json::to_value(note)?;
                value["id"] = json!(id);
                value["resolved"] =
                    json!(note.entity.as_deref().is_none_or(|id| exists(graph, id)));
                Ok(value)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(
            json!({"revision": self.revision, "focus": self.focus, "selected": self.selected, "annotations": annotations}),
        )
    }

    pub fn message(&self, id: &str, generation: u64, graph: &Value) -> Result<Value> {
        let state = self.state(graph)?;
        let notes: Vec<_> = state["annotations"].as_array().into_iter().flatten().map(|note| {
            json!({"text": note["text"], "author": note["author"], "resolved": note["resolved"]})
        }).collect();
        let selection = self
            .focus
            .as_ref()
            .or_else(|| self.selected.first())
            .filter(|selection| exists(graph, selection));
        Ok(
            json!({"operation": "canvas", "viewer": id, "revision": self.revision,
            "structural_generation": generation, "selection": selection, "notes": notes}),
        )
    }

    pub fn select_from_viewer(
        &mut self,
        graph: &Value,
        generation: u64,
        selection: Option<String>,
    ) -> Result<Option<Kind>> {
        if selection == self.focus
            || selection
                .as_ref()
                .is_some_and(|id| id.len() > MAX_ID || !exists(graph, id))
        {
            return Ok(None);
        }
        self.edit(
            graph,
            generation,
            self.revision,
            CanvasEdit::Select {
                entities: selection.iter().cloned().collect(),
                focus: selection,
            },
        )
        .map(Some)
    }

    pub fn edit(
        &mut self,
        graph: &Value,
        generation: u64,
        expected: u64,
        edit: CanvasEdit,
    ) -> Result<Kind> {
        ensure!(
            self.revision == expected,
            "Canvas revision conflict; current revision {}",
            self.revision
        );
        let revision = self
            .revision
            .checked_add(1)
            .context("Canvas revision exhausted")?;
        let event = match edit {
            CanvasEdit::Select { entities, focus } => {
                ensure!(entities.len() <= MAX_SELECTION, "Selection limit exceeded");
                for id in entities.iter().chain(focus.iter()) {
                    ensure!(
                        id.len() <= MAX_ID && exists(graph, id),
                        "Unknown or oversized selection ID"
                    );
                }
                self.selected = entities;
                self.focus = focus;
                Kind::CanvasSelectionChanged
            }
            CanvasEdit::Annotate {
                annotation,
                entity,
                author,
                kind,
                text,
            } => {
                ensure!(
                    !author.is_empty()
                        && author.len() <= 64
                        && !author.chars().any(char::is_control),
                    "Author must be 1–64 bytes"
                );
                ensure!(
                    !text.is_empty()
                        && text.len() <= MAX_TEXT
                        && !text
                            .chars()
                            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t')),
                    "Annotation text must be 1–512 bytes"
                );
                if let Some(entity) = &entity {
                    ensure!(
                        entity.len() <= MAX_ID && exists(graph, entity),
                        "Unknown or oversized annotation target"
                    );
                }
                let modified = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
                let (id, created, event) = if let Some(id) = annotation {
                    let existing = self.annotations.get(&id).context("Unknown annotation")?;
                    (id, existing.created, Kind::AnnotationUpdated)
                } else {
                    ensure!(
                        self.annotations.len() < MAX_ANNOTATIONS,
                        "Annotation capacity reached"
                    );
                    (revision, modified, Kind::AnnotationCreated)
                };
                self.annotations.insert(
                    id,
                    Annotation {
                        entity,
                        generation,
                        author,
                        kind: serde_json::to_value(kind)?,
                        text,
                        created,
                        modified,
                    },
                );
                event
            }
            CanvasEdit::RemoveAnnotation { annotation } => {
                self.annotations
                    .remove(&annotation)
                    .context("Unknown annotation")?;
                Kind::AnnotationRemoved
            }
        };
        self.revision = revision;
        Ok(event)
    }
}

fn exists(graph: &Value, id: &str) -> bool {
    ["entities", "relationships"].iter().any(|kind| {
        graph["extraction"][kind]
            .as_array()
            .into_iter()
            .flatten()
            .any(|value| value["id"] == id)
    })
}
