use std::collections::{BTreeMap, BTreeSet, VecDeque};

use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};

use crate::GraphQuery;

const LIMIT: usize = 64;
const VISITS: usize = 512;
const ITEM_BYTES: usize = 1024;

type Index<'a> = BTreeMap<&'a str, &'a Value>;

fn index<'a>(graph: &'a Value, key: &str) -> Index<'a> {
    graph["extraction"][key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| Some((value["id"].as_str()?, value)))
        .collect()
}

fn delta(old: Index<'_>, new: Index<'_>) -> Value {
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut modified = Vec::new();
    let mut truncated = false;
    for id in old
        .keys()
        .chain(new.keys().filter(|id| !old.contains_key(*id)))
    {
        let output = match (old.get(id), new.get(id)) {
            (None, Some(_)) => &mut added,
            (Some(_), None) => &mut removed,
            (Some(left), Some(right)) if left != right => &mut modified,
            _ => continue,
        };
        if output.len() == LIMIT || id.len() > ITEM_BYTES {
            truncated = true;
        } else {
            output.push(*id);
        }
    }
    json!({"added": added, "removed": removed, "modified": modified, "truncated": truncated})
}

pub fn compare(left: &Value, right: &Value) -> Result<Value> {
    Ok(
        json!({"entities": delta(index(left, "entities"), index(right, "entities")),
        "relationships": delta(index(left, "relationships"), index(right, "relationships"))}),
    )
}

fn bounded<'a>(items: impl Iterator<Item = &'a Value>) -> Result<Value> {
    let mut output = Vec::new();
    let mut truncated = false;
    for item in items {
        if output.len() == LIMIT {
            truncated = true;
            break;
        }
        if serde_json::to_vec(item)?.len() > ITEM_BYTES {
            truncated = true;
            output.push(json!({"id": item["id"], "truncated": true}));
        } else {
            output.push(item.clone());
        }
    }
    Ok(json!({"items": output, "truncated": truncated}))
}

pub fn query(graph: &Value, query: GraphQuery) -> Result<Value> {
    let entities = index(graph, "entities");
    let edges = &graph["extraction"]["relationships"];
    let relationships = || edges.as_array().into_iter().flatten();
    match query {
        GraphQuery::Entity { entity } => bounded(std::iter::once(
            *entities.get(entity.as_str()).context("Unknown entity")?,
        )),
        GraphQuery::Search { text } => {
            ensure!(
                !text.is_empty() && text.len() <= 256,
                "Search text must be 1–256 bytes"
            );
            let text = text.to_lowercase();
            bounded(entities.values().copied().filter(|value| {
                ["label", "kind"].iter().any(|key| {
                    value[*key]
                        .as_str()
                        .is_some_and(|part| part.to_lowercase().contains(&text))
                })
            }))
        }
        GraphQuery::Incoming { entity } => {
            bounded(relationships().filter(|edge| edge["to"] == entity))
        }
        GraphQuery::Outgoing { entity } => {
            bounded(relationships().filter(|edge| edge["from"] == entity))
        }
        GraphQuery::Neighborhood { entity, depth } => {
            walk(entities, relationships(), &entity, None, depth)
        }
        GraphQuery::Path { from, to, depth } => {
            walk(entities, relationships(), &from, Some(&to), depth)
        }
    }
}

fn walk<'a>(
    entities: Index<'a>,
    edges: impl Iterator<Item = &'a Value>,
    start: &str,
    target: Option<&str>,
    depth: u8,
) -> Result<Value> {
    ensure!(depth <= 8, "Traversal depth limit is eight");
    let start = *entities
        .get_key_value(start)
        .context("Unknown start entity")?
        .0;
    if let Some(target) = target {
        ensure!(entities.contains_key(target), "Unknown target entity");
    }
    let mut adjacency = BTreeMap::<&str, BTreeSet<&str>>::new();
    for edge in edges {
        if let (Some(from), Some(to)) = (edge["from"].as_str(), edge["to"].as_str()) {
            if from.len() > ITEM_BYTES || to.len() > ITEM_BYTES {
                continue;
            }
            adjacency.entry(from).or_default().insert(to);
            if target.is_none() {
                adjacency.entry(to).or_default().insert(from);
            }
        }
    }
    let mut remaining = VecDeque::from([(start, 0)]);
    let mut visited = BTreeMap::from([(start, start)]);
    let mut truncated = false;
    while let Some((id, distance)) = remaining.pop_front() {
        if target == Some(id) {
            let mut path = vec![id];
            let mut next = id;
            while next != start {
                next = visited[next];
                path.push(next);
            }
            path.reverse();
            return Ok(json!({"path": path, "truncated": false}));
        }
        for neighbor in adjacency.get(id).into_iter().flatten() {
            if visited.contains_key(neighbor) {
                continue;
            }
            if distance == depth || visited.len() == VISITS {
                truncated = true;
                continue;
            }
            visited.insert(neighbor, id);
            remaining.push_back((neighbor, distance + 1));
        }
    }
    if target.is_some() {
        return Ok(json!({"path": null, "truncated": truncated}));
    }
    let mut result = bounded(visited.keys().filter_map(|id| entities.get(id).copied()))?;
    result["truncated"] = json!(truncated || result["truncated"] == true);
    Ok(result)
}
