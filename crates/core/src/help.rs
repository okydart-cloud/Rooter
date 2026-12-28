//! What commands there are, told from their types and doc comments, so the help can't go stale.

use crate::command::{MeshOp, SceneOp};
use crate::modifier::ModifierKind;
use crate::query::Query;
use schemars::JsonSchema;
use serde_json::Value;
use std::fmt::Write;
use std::sync::LazyLock;

/// One command or modifier.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub doc: String,
    /// The names of its parameters with their type, `?` when they may be left out, and doc.
    pub params: Vec<Param>,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub ty: String,
    pub required: bool,
    pub default: Option<Value>,
    pub doc: String,
}

/// A schema's type in a few characters.
fn type_name(s: &Value, defs: &Value) -> String {
    if let Some(r) = s["$ref"].as_str() {
        let name = r.rsplit('/').next().unwrap_or(r);
        return match name {
            "Query" => "selection".into(),
            "Color" => "color".into(),
            _ => type_name(&defs[name], defs),
        };
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(list) = s[key].as_array() {
            let parts: Vec<String> =
                list.iter().filter(|x| x["type"] != "null").map(|x| type_name(x, defs)).filter(|x| x != "null").collect();
            return parts.join("|");
        }
    }
    if let Some(c) = s["const"].as_str() {
        return c.into();
    }
    if let Some(list) = s["enum"].as_array() {
        return list.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("|");
    }
    let ty = match &s["type"] {
        Value::String(t) => t.as_str(),
        Value::Array(t) => t.iter().filter_map(Value::as_str).find(|t| *t != "null").unwrap_or("any"),
        _ => "any",
    };
    match ty {
        "array" => {
            let item = type_name(&s["items"], defs);
            match s["maxItems"].as_u64() {
                Some(n) if s["minItems"].as_u64() == Some(n) => format!("[{}]", vec![item; n as usize].join(",")),
                _ => format!("[{item}...]"),
            }
        }
        "number" => "num".into(),
        "integer" => "int".into(),
        "boolean" => "bool".into(),
        t => t.into(),
    }
}

fn params(s: &Value, defs: &Value, tag: &str) -> Vec<Param> {
    let required: Vec<&str> = s["required"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let props = s["properties"].as_object();
    props
        .into_iter()
        .flatten()
        .filter(|(k, _)| *k != tag)
        .map(|(k, p)| Param {
            name: k.clone(),
            ty: type_name(p, defs),
            required: required.contains(&k.as_str()),
            default: p.get("default").filter(|d| !d.is_null()).cloned(),
            doc: p["description"].as_str().unwrap_or_default().replace('\n', " "),
        })
        .collect()
}

fn entries<T: JsonSchema>(tag: &str) -> Vec<Entry> {
    let root = schemars::schema_for!(T).to_value();
    let defs = &root["$defs"];
    let list = root["oneOf"].as_array().cloned().unwrap_or_default();
    list.iter()
        .map(|s| Entry {
            name: s["properties"][tag]["const"].as_str().unwrap_or_default().into(),
            doc: s["description"].as_str().unwrap_or_default().replace('\n', " "),
            params: params(s, defs, tag),
        })
        .collect()
}

pub static SCENE_OPS: LazyLock<Vec<Entry>> = LazyLock::new(|| entries::<SceneOp>("op"));
pub static MESH_OPS: LazyLock<Vec<Entry>> = LazyLock::new(|| entries::<MeshOp>("op"));
pub static MODIFIERS: LazyLock<Vec<Entry>> = LazyLock::new(|| entries::<ModifierKind>("type"));

#[must_use]
pub fn is_mesh_op(name: &str) -> bool {
    MESH_OPS.iter().any(|e| e.name == name)
}

#[must_use]
pub fn is_scene_op(name: &str) -> bool {
    SCENE_OPS.iter().any(|e| e.name == name)
}

/// "loop_cut" as "Loop cut".
#[must_use]
pub fn title(name: &str) -> String {
    let s = name.replace('_', " ");
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diag = std::mem::replace(&mut row[0], i + 1);
        for (j, &y) in b.iter().enumerate() {
            let cost = diag + usize::from(x != y);
            diag = row[j + 1];
            row[j + 1] = cost.min(diag + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// The three commands with the most similar names.
#[must_use]
pub fn nearest(name: &str) -> String {
    let mut all: Vec<&str> = SCENE_OPS.iter().chain(MESH_OPS.iter()).map(|e| e.name.as_str()).collect();
    all.sort_by_key(|n| (!(n.contains(name) || name.contains(n)), distance(n, name)));
    all.into_iter().take(3).collect::<Vec<_>>().join(", ")
}

fn signature(e: &Entry) -> String {
    let list: Vec<String> =
        e.params.iter().map(|p| format!("{}{}: {}", p.name, if p.required { "" } else { "?" }, p.ty)).collect();
    format!("{}({})", e.name, list.join(", "))
}

/// Every command in a line each.
#[must_use]
pub fn overview() -> String {
    let mut out = String::from("SCENE COMMANDS (objects by name; without `objects` the selected ones)\n");
    for e in SCENE_OPS.iter() {
        let _ = writeln!(out, "{}", signature(e));
    }
    out.push_str("\nMESH COMMANDS (all also take object?: string and on?: selection)\n");
    for e in MESH_OPS.iter() {
        let _ = writeln!(out, "{}", signature(e));
    }
    out
}

fn full(e: &Entry) -> String {
    let mut out = format!("{}\n  {}\n", signature(e), e.doc);
    for p in &e.params {
        let default = p.default.as_ref().map_or_else(String::new, |d| format!(" (default {d})"));
        if !p.doc.is_empty() || !default.is_empty() {
            let _ = writeln!(out, "  - {}{default}: {}", p.name, p.doc);
        }
    }
    out
}

/// Help on one topic: a command, "modifiers", "selection", or everything in brief.
pub fn topic(name: Option<&str>) -> Result<String, String> {
    match name {
        None | Some("" | "all" | "overview") => Ok(overview()),
        Some("modifiers" | "modifier") => Ok(MODIFIERS.iter().map(full).collect()),
        Some("selection" | "on" | "query") => {
            let root = schemars::schema_for!(Query).to_value();
            let e = Entry {
                name: "selection".into(),
                doc: root["description"].as_str().unwrap_or_default().replace('\n', " "),
                params: params(&root, &root["$defs"], ""),
            };
            Ok(full(&e))
        }
        Some(n) => {
            let all = SCENE_OPS.iter().chain(MESH_OPS.iter()).chain(MODIFIERS.iter());
            let found: String = all.filter(|e| e.name == n).map(full).collect();
            if found.is_empty() {
                return Err(format!(
                    "no help on \"{n}\". Closest commands: {}. Other topics: modifiers, selection",
                    nearest(n)
                ));
            }
            Ok(found)
        }
    }
}
