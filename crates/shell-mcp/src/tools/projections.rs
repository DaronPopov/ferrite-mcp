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
    ("projection_canvas_state", "Read the durable shared canvas for a projection."),
    ("projection_canvas_edit", "Make a revision-checked selection or annotation edit in shared canvas state."),
    ("projection_watch", "Set automatic dependency watching. Existing CLI extractor approval still applies."),
    ("projection_history", "List retained structural generations."),
    ("projection_generation", "Retrieve one retained structural generation."),
    ("projection_compare", "Compare two retained structural generations by entity and relationship ID."),
    ("projection_query", "Query a retained generation. Traversals are bounded."),
    ("projection_events", "Read a bounded page of runtime observation events. Refresh state if the result reports a gap."),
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
            "projection_canvas_edit" => (json!({"id":{"type":"string"}, "revision":{"type":"integer","minimum":0},
                "edit":{"type":"object","description":"Typed canvas edit with action select, annotate or remove_annotation",
                    "properties":{"action":{"enum":["select","annotate","remove_annotation"]},"entities":{"type":"array","items":{"type":"string"}},
                       "focus":{"type":"string"},"annotation":{"type":"integer"},"entity":{"type":"string"},"author":{"type":"string"},
                       "kind":{"enum":["note","question","proposed_optimization","warning","qualification_evidence"]},"text":{"type":"string"}},
                    "required":["action"],"additionalProperties":false}}), json!(["id","revision","edit"])),
            "projection_events" => (json!({"epoch": {"type":"string"}, "after": {"type":"integer","minimum":0}}), json!([])),
            "projection_watch" => (json!({"id": {"type":"string"}, "enabled": {"type":"boolean"}}), json!(["id", "enabled"])),
            "projection_refresh" => (json!({"id": {"type":"string"}, "wait": {"type":"boolean","default":true}}), json!(["id"])),
            "projection_generation" => (json!({"id": {"type":"string"}, "generation": {"type":"integer","minimum":1}}), json!(["id","generation"])),
            "projection_compare" => (json!({"id": {"type":"string"}, "from": {"type":"integer","minimum":1}, "to": {"type":"integer","minimum":1}}), json!(["id","from","to"])),
            "projection_query" => (json!({"id":{"type":"string"}, "generation":{"type":"integer","minimum":1},
                "query":{"type":"object","description":"action is entity, search, incoming, outgoing, neighborhood or path",
                    "properties":{"action":{"enum":["entity","search","incoming","outgoing","neighborhood","path"]},
                      "entity":{"type":"string"},"text":{"type":"string"},"from":{"type":"string"},"to":{"type":"string"},
                      "depth":{"type":"integer","minimum":0,"maximum":8}},
                    "required":["action"],"additionalProperties":false}}), json!(["id","query"])),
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
    let number = |field: &str| {
        args[field]
            .as_u64()
            .ok_or_else(|| format!("Missing or invalid {field}"))
    };
    let operation = match name {
        "projection_register" => Operation::Register {
            root: cwd.join(args["root"].as_str().ok_or("Missing projection root")?),
            manifest: args["manifest"].as_str().map(str::to_owned),
            authorize: false,
        },
        "projection_list" => Operation::List,
        "projection_get" => Operation::Get { id: id()? },
        "projection_refresh" if args["wait"] == false => Operation::RefreshAsync { id: id()? },
        "projection_refresh" => Operation::Refresh { id: id()? },
        "projection_watch" => Operation::Watch {
            id: id()?,
            enabled: args["enabled"]
                .as_bool()
                .ok_or("Missing watch enabled flag")?,
        },
        "projection_canvas_state" => Operation::CanvasState { id: id()? },
        "projection_canvas_edit" => Operation::CanvasEdit {
            id: id()?,
            revision: number("revision")?,
            edit: serde_json::from_value(args["edit"].clone())
                .map_err(|error| error.to_string())?,
        },
        "projection_history" => Operation::History { id: id()? },
        "projection_events" => Operation::Events {
            epoch: args["epoch"].as_str().map(str::to_owned),
            after: args["after"].as_u64(),
        },
        "projection_generation" => Operation::Generation {
            id: id()?,
            generation: number("generation")?,
        },
        "projection_compare" => Operation::Compare {
            id: id()?,
            from: number("from")?,
            to: number("to")?,
        },
        "projection_query" => Operation::Query {
            id: id()?,
            generation: args["generation"].as_u64(),
            query: serde_json::from_value(args["query"].clone())
                .map_err(|error| error.to_string())?,
        },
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
