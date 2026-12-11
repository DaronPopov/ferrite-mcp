use std::path::Path;

use ferrite_projections::{request, Operation};
use serde_json::{json, Value};

use crate::protocol::{ToolDef, ToolResult};

const TOOLS: &[(&str, &str)] = &[
    ("projection_register", "Discover and register graph manifests in a project directory. Registration does not authorize extractor execution."),
    ("projection_list", "List Ferrite projections with their current generations and execution status."),
    ("projection_get", "Read the latest successful upstream extraction document and current projection status."),
    ("projection_refresh", "Extract a new generation from a projection authorized through the Ferrite CLI."),
    ("projection_show", "Return the persistent named viewer URL for a published graph."),
    ("projection_status", "Read projection metadata, execution status and the last extraction diagnostic."),
    ("projection_remove", "Unregister a projection and remove its published graph."),
];

pub fn owns(name: &str) -> bool {
    TOOLS.iter().any(|(tool, _)| *tool == name)
}

pub fn definitions() -> impl Iterator<Item = ToolDef> {
    TOOLS.iter().map(|&(name, description)| {
        let (properties, required) = match name {
            "projection_register" => (json!({"root": {"type":"string"}, "manifest": {"type":"string"}}), json!(["root"])),
            "projection_list" => (json!({}), json!([])),
            _ => (json!({"id": {"type":"string"}}), json!(["id"])),
        };
        ToolDef {
            name,
            description,
            input_schema: json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false}),
        }
    })
}

pub fn call(name: &str, args: &Value, cwd: &Path) -> Result<ToolResult, String> {
    let id = || {
        args["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or("Missing projection id")
    };
    let operation = match name {
        "projection_register" => Operation::Register {
            root: cwd.join(args["root"].as_str().ok_or("Missing projection root")?),
            manifest: args["manifest"].as_str().map(str::to_owned),
            authorize: false,
        },
        "projection_list" => Operation::List,
        "projection_get" => Operation::Get { id: id()? },
        "projection_refresh" => Operation::Refresh { id: id()? },
        "projection_show" => Operation::Show { id: Some(id()?) },
        "projection_status" => Operation::Status { id: Some(id()?) },
        "projection_remove" => Operation::Remove { id: id()? },
        _ => return Err("Unknown projection tool".to_owned()),
    };
    match request(operation, true) {
        Ok(value) => Ok(ToolResult::text(json!({"projection": value}).to_string())),
        Err(error) => Ok(ToolResult::error(format!("{error:#}"))),
    }
}
