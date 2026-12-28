//! The MCP server: `rooter mcp`. An agent's program starts it and talks to it over its standard
//! input and output, one JSON-RPC message per line. It passes the tools on to the open window, or
//! does them itself with `--headless`.

use crate::bridge::Client;
use crate::host::{self, Content, Eye, Host, INSTRUCTIONS};
use rooter_core::{Editor, Scene};
use rooter_render::{Renderer, Target};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The versions of the protocol whose handshake this server speaks, the latest first.
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Who does the work.
pub trait Backend {
    fn call(&mut self, tool: &str, args: &Value) -> Result<Vec<Content>, String>;
    /// The agent's program said its name.
    fn hello(&mut self, _name: &str) {}
}

pub fn serve(input: impl BufRead, mut output: impl Write, backend: &mut dyn Backend) -> io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Err(e) => Some(error(&Value::Null, -32700, &format!("not JSON: {e}"))),
            // Several at once, which the version of March 2025 allows.
            Ok(Value::Array(list)) => {
                let all: Vec<Value> = list.iter().filter_map(|m| message(m, backend)).collect();
                (!all.is_empty()).then_some(Value::Array(all))
            }
            Ok(m) => message(&m, backend),
        };
        if let Some(a) = answer {
            writeln!(output, "{a}")?;
            output.flush()?;
        }
    }
    Ok(())
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// The answer to a message; notifications have none.
fn message(m: &Value, backend: &mut dyn Backend) -> Option<Value> {
    let id = m.get("id")?;
    let method = m["method"].as_str()?;
    let result = match method {
        "initialize" => {
            let asked = m["params"]["protocolVersion"].as_str().unwrap_or_default();
            let version = VERSIONS.iter().find(|v| **v == asked).unwrap_or(&VERSIONS[0]);
            backend.hello(m["params"]["clientInfo"]["name"].as_str().unwrap_or("agent"));
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "rooter", "title": "Rooter", "version": env!("CARGO_PKG_VERSION")},
                "instructions": INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": host::tools()}),
        "tools/call" => {
            let name = m["params"]["name"].as_str().unwrap_or_default();
            if !host::tools().as_array().into_iter().flatten().any(|t| t["name"] == name) {
                return Some(error(id, -32602, &format!("Unknown tool: {name}")));
            }
            match backend.call(name, &m["params"]["arguments"]) {
                Ok(list) => {
                    let content: Vec<Value> = list
                        .into_iter()
                        .map(|c| {
                            let data = match c {
                                Content::Text(t) => return json!({"type": "text", "text": t}),
                                Content::Png(b) => crate::bridge::base64(&b),
                                Content::Base64Png(s) => s,
                            };
                            json!({"type": "image", "data": data, "mimeType": "image/png"})
                        })
                        .collect();
                    json!({"content": content, "isError": false})
                }
                // The model reads this and can do better, so it isn't an error of the protocol.
                Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
            }
        }
        _ => return Some(error(id, -32601, &format!("Method not found: {method}"))),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// Passes everything to the window, and opens one if there is none.
pub struct Window {
    home: PathBuf,
    name: String,
    client: Option<Client>,
    /// Starts the window's process.
    open: fn() -> io::Result<()>,
}

impl Window {
    #[must_use]
    pub fn new(home: PathBuf, open: fn() -> io::Result<()>) -> Self {
        Self { home, name: "agent".into(), client: None, open }
    }

    fn connect(&mut self) -> Result<&mut Client, String> {
        if self.client.is_none() {
            self.client = Client::connect(&self.home, &self.name);
        }
        if self.client.is_none() {
            (self.open)().map_err(|e| format!("the Rooter window can't be opened: {e}"))?;
            let end = Instant::now() + Duration::from_secs(30);
            while self.client.is_none() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(100));
                self.client = Client::connect(&self.home, &self.name);
            }
        }
        self.client.as_mut().ok_or_else(|| "the Rooter window was started but doesn't answer".into())
    }
}

impl Backend for Window {
    fn call(&mut self, tool: &str, args: &Value) -> Result<Vec<Content>, String> {
        match self.connect()?.call(tool, args) {
            Some(r) => r,
            None => {
                self.client = None;
                Err("The Rooter window was closed. Its scene is gone unless it was saved. The next call opens a new window: \
                     ask the person first if they closed it."
                    .into())
            }
        }
    }

    fn hello(&mut self, name: &str) {
        self.name = name.to_owned();
    }
}

/// Works without a window.
pub struct Headless {
    editor: Editor,
    renderer: Renderer,
    target: Target,
    eye: Eye,
}

impl Headless {
    pub fn new(file: Option<&Path>) -> Result<Self, String> {
        let (device, queue, _) = rooter_render::headless()?;
        let mut editor = Editor::new(Scene::starter());
        if let Some(f) = file {
            host::open(&mut editor, f)?;
        }
        let renderer = Renderer::new(&device, &queue);
        Ok(Self { editor, renderer, target: Target::default(), eye: Eye::default() })
    }
}

impl Backend for Headless {
    fn call(&mut self, tool: &str, args: &Value) -> Result<Vec<Content>, String> {
        let Self { editor, renderer, target, eye } = self;
        Host { editor, renderer, target, eye, film: Vec::new() }.call(tool, args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Echo;
    impl Backend for Echo {
        fn call(&mut self, tool: &str, args: &Value) -> Result<Vec<Content>, String> {
            if args["fail"] == true { Err("it failed".into()) } else { Ok(vec![Content::Text(format!("{tool} {args}"))]) }
        }
    }

    fn talk(lines: &str) -> Vec<Value> {
        let mut out = Vec::new();
        serve(lines.as_bytes(), &mut out, &mut Echo).unwrap();
        String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    #[test]
    fn handshake() {
        let a = talk(concat!(
            r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"x","version":"1"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":"a","method":"tools/list"}"#,
            "\n",
        ));
        assert_eq!(a.len(), 2, "a notification gets no answer");
        assert_eq!(a[0]["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(a[1]["id"], "a");
        assert_eq!(a[1]["result"]["tools"].as_array().unwrap().len(), 7);
        let newer = talk(r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2030-01-01"}}"#);
        assert_eq!(newer[0]["result"]["protocolVersion"], VERSIONS[0]);
    }

    #[test]
    fn calls_and_errors() {
        let a = talk(concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"look","arguments":{"view":"top"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"look","arguments":{"fail":true}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"dance"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":4,"method":"server/discover"}"#,
            "\nnonsense\n",
        ));
        assert_eq!(a[0]["result"]["content"][0]["text"], r#"look {"view":"top"}"#);
        assert_eq!(a[1]["result"]["isError"], true);
        assert_eq!(a[2]["error"]["code"], -32602);
        assert_eq!(a[3]["error"]["code"], -32601);
        assert_eq!(a[4]["error"]["code"], -32700);
    }
}
