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
    Show {
        id: Option<String>,
    },
    Remove {
        id: String,
    },
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{request, serve, worker};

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
