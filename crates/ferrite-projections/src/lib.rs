//! Local projection protocol shared by the CLI and MCP adapter.

use serde::{Deserialize, Serialize};
#[cfg(not(target_os = "linux"))]
use serde_json::Value;
use std::path::PathBuf;

#[derive(Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    Status {
        id: Option<String>,
    },
    Stop,
    List,
    Register {
        root: PathBuf,
        manifest: Option<String>,
        authorize: bool,
    },
    Get {
        id: String,
    },
    Refresh {
        id: String,
    },
    RefreshAsync {
        id: String,
    },
    Show {
        id: Option<String>,
    },
    Activity {
        activity: Activity,
    },
    Events {
        epoch: Option<String>,
        after: Option<u64>,
    },
    CanvasState {
        id: String,
    },
    CanvasEdit {
        id: String,
        revision: u64,
        edit: CanvasEdit,
    },
    Watch {
        id: String,
        enabled: bool,
    },
    History {
        id: String,
    },
    Pin {
        id: String,
        generation: Option<u64>,
    },
    Generation {
        id: String,
        generation: u64,
    },
    Compare {
        id: String,
        from: u64,
        to: u64,
    },
    Query {
        id: String,
        generation: Option<u64>,
        query: GraphQuery,
    },
    Remove {
        id: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum GraphQuery {
    Entity { entity: String },
    Search { text: String },
    Incoming { entity: String },
    Outgoing { entity: String },
    Neighborhood { entity: String, depth: u8 },
    Path { from: String, to: String, depth: u8 },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum CanvasEdit {
    Select {
        entities: Vec<String>,
        focus: Option<String>,
    },
    Annotate {
        annotation: Option<u64>,
        entity: Option<String>,
        author: String,
        kind: AnnotationKind,
        text: String,
    },
    RemoveAnnotation {
        annotation: u64,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationKind {
    Note,
    Question,
    ProposedOptimization,
    Warning,
    QualificationEvidence,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Activity {
    pub tool: String,
    pub operation_id: String,
    pub projection: Option<String>,
    pub outcome: Option<bool>,
    pub duration_micros: Option<u64>,
    #[serde(default)]
    pub dropped: u64,
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{observe, request, serve, worker};

#[cfg(not(target_os = "linux"))]
pub fn observe(_: Activity) {}

#[cfg(not(target_os = "linux"))]
pub fn request(_: Operation, _: bool) -> anyhow::Result<Value> {
    anyhow::bail!("Ferrite projection runtime currently requires Linux")
}

#[cfg(not(target_os = "linux"))]
pub fn serve() -> anyhow::Result<()> {
    anyhow::bail!("Ferrite projection runtime currently requires Linux")
}

#[cfg(not(target_os = "linux"))]
pub fn worker(_: &[String]) -> anyhow::Result<()> {
    anyhow::bail!("Ferrite projection runtime currently requires Linux")
}
