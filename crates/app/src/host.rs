//! The tools an agent has. The window answers them for agents that work with the person at it; with
//! `--headless` the MCP server answers them alone. Either way it is this code.

use glam::{Mat4, Vec2, Vec3};
use rooter_core::camera::{View, project};
use rooter_core::command::{Command, to_srgb};
use rooter_core::mesh::{self, Selection, ix};
use rooter_core::modifier::ModifierSpec;
use rooter_core::query::Query;
use rooter_core::scene::{LightKind, Mode, SelectMode};
use rooter_core::shrinkwrap::raycast_scene;
use rooter_core::topo::Topo;
use rooter_core::{Editor, MeshData, Object, ObjectKind, Scene, file, help, io, pick, polyhaven};
use rooter_render::{Frame, Renderer, Shading, Target, labels};
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How the person at the window looks at the scene.
#[derive(Clone, Debug)]
pub struct Eye {
    pub view: View,
    /// Looks through this camera instead.
    pub camera: Option<String>,
    pub shading: Shading,
    pub grid: bool,
    /// The signs of lights, cameras and empties.
    pub helpers: bool,
    pub wires: bool,
    /// Pixels.
    pub size: [u32; 2],
    /// Pixels per point.
    pub scale: f32,
    /// An agent wants the animation to play, or to stop.
    pub play: Option<bool>,
}

impl Default for Eye {
    fn default() -> Self {
        Self {
            view: View::default(),
            camera: None,
            shading: Shading::Solid,
            grid: true,
            helpers: true,
            wires: false,
            size: [1280, 800],
            scale: 1.0,
            play: None,
        }
    }
}

impl Eye {
    #[must_use]
    pub fn seen(&self, scene: &Scene) -> View {
        self.camera.as_deref().and_then(|n| View::camera(scene, Some(n))).unwrap_or(self.view)
    }
}

pub struct Host<'a> {
    pub editor: &'a mut Editor,
    pub renderer: &'a mut Renderer,
    /// Where pictures for agents are drawn, apart from what the window shows.
    pub target: &'a mut Target,
    pub eye: &'a mut Eye,
    /// The commands that were run.
    pub film: Vec<Command>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text(String),
    Png(Vec<u8>),
    /// A picture as it came from the window.
    Base64Png(String),
}

pub const INSTRUCTIONS: &str = "\
Rooter is a 3D modeller. You work in the same scene as the person at the window: they see every change at once and can \
undo it, and what they select or change is yours to see with `inspect`.

Work in a loop: `inspect` to know the scene, `run` a few commands, `look` at the result, correct it. Always look before \
saying that something is done.

Units are free (say 1 = 1 metre, or 1 = 1 cm for small things) and Z is up. The front of a model faces -Y, its right side \
is +X. Angles are degrees. Objects are called by name. `add` takes the full size of a shape, not its radius.

- `run` takes a list of commands and does all of them or none; the list is one step of undo.
- Give things telling names, and build from several objects rather than one mesh where parts are separate in reality.
- Choose elements by what they are and not by their numbers: {\"op\":\"inset\",\"on\":{\"facing\":\"top\"},\"thickness\":0.1}. \
The numbers change with every edit. New geometry stays selected, so the next command can go without `on`.
- Prefer modifiers (bevel, subdivision, mirror, array, boolean) to heavy meshes: they can be changed later. A small bevel \
makes hard edges look real.
- `help` lists all commands; `help` with a command's name explains its parameters.
- `look` with view \"all\" shows front, right, top and a free view at once. Use shading \"rendered\" for fast real-time PBR lighting, \
or \"pathtraced\" for physically accurate multi-bounce GI, reflections, and glass refraction. Use `labels` to see element numbers.
- For photorealistic materials & textures: use `library` to search Poly Haven CC0 HDRIs, PBR textures, and models, then `fetch_asset` \
to apply them automatically; or `load_image`, `load_hdri`, `create_skin_pbr`, `uv_unwrap`, `project_decal`, and `paint_texture`. \
Materials support `clearcoat`, `transmission`/`ior` (glass), `alpha`, `subsurface`, `color_map`, `normal_map`, `roughness_map`, `metallic_map`, `ao_map`.
- For organic precision & rigging: `sculpt` (11 brushes: draw, clay, clay_strips, grab, inflate, crease, pinch, flatten, smooth, snake_hook, mask + symmetry + stencil + dyntopo), \
`add_curve`, `add_loft`, `shrinkwrap`, `add_armature`, `bind_armature`, `pose_bone`, `solve_ik`, and `inspect` with `raycast` or `measure`.
- For movement: `animate` gives keys to anything (location, rotation, a light's power, shape:Smile), `set_shape` or \
`begin_shape` make shapes such as a smile, `pose` turns them on, `aim_at` lets eyes or a camera follow an object. `look` \
with frame [0, 10, 20] shows several moments in one picture; with play true it plays in the person's window.";

/// The tools as MCP lists them.
#[must_use]
pub fn tools() -> Value {
    let view = json!({
        "description": "front, back, left, right, top, bottom, iso (default), all (four views in one picture), camera, \"camera:Name\", user (what the person sees), or an object: {azimuth, elevation} in degrees (azimuth 0 looks from the front, 90 from the right), or {from: [x,y,z], at: [x,y,z]}; also zoom (2 is twice as close), ortho, fov",
        "anyOf": [{"type": "string"}, {"type": "object"}]
    });
    let look = json!({
        "view": view,
        "focus": {"type": "array", "items": {"type": "string"}, "description": "Objects to fill the picture with. Default: everything."},
        "frame": {"anyOf": [{"type": "number"}, {"type": "array", "items": {"type": "number"}, "minItems": 1, "maxItems": 16}], "description": "Shows this frame of the animation, or several side by side in one picture: [0, 10, 20]. The scene stays at the frame where it is."},
        "shading": {"type": "string", "enum": ["solid", "rendered", "pathtraced", "wire"], "description": "solid (default) shows shape best; rendered shows real-time PBR materials and lights; pathtraced runs multi-bounce GPU path tracing (true GI, reflections, glass refraction)."},
        "labels": {"type": "string", "enum": ["objects", "vertices", "edges", "faces"], "description": "Writes names, or element numbers of the first object in focus (or the active one), into the picture."},
        "wires": {"type": "boolean", "description": "Shows the edges of the meshes over their surfaces."},
        "overlays": {"type": "boolean", "description": "Grid, selection outlines, lights and cameras. Default true."},
        "size": {"type": "array", "items": {"type": "integer"}, "minItems": 2, "maxItems": 2, "description": "Pixels, default [1000, 750]."},
        "save": {"type": "string", "description": "Also writes the picture to this .png file."},
        "show_user": {"type": "boolean", "description": "Also turns the window of the person to this view and frame."},
        "play": {"type": "boolean", "description": "Plays the animation in the window of the person from its start, over and over, or stops it."}
    });
    let object = |props: Value, required: Value| json!({"type": "object", "properties": props, "required": required});
    json!([
        {
            "name": "inspect",
            "title": "Inspect the scene",
            "description": "What there is, in text. Without arguments: all objects, materials, images, HDRI, selection and file. With `object`: its mesh/armature, problems, modifiers. With `elements`: numbered vertices, edges or faces. With `raycast`: shoots a 3D ray and returns exact surface hit point, normal, distance, and object. With `measure`: exact distance and delta between two 3D points or objects.",
            "inputSchema": object(json!({
                "object": {"type": "string"},
                "elements": {"type": "string", "enum": ["vertices", "edges", "faces"]},
                "on": {"type": "object", "description": "Only these elements: a selection as commands take it, such as {\"facing\": \"top\"}."},
                "limit": {"type": "integer", "description": "Most elements to list, default 60."},
                "raycast": {
                    "type": "object",
                    "description": "Shoot a ray into the scene: {from: [x,y,z], direction: [dx,dy,dz], ignore?: [names]}",
                    "properties": {
                        "from": {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3},
                        "direction": {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3},
                        "ignore": {"type": "array", "items": {"type": "string"}}
                    },
                    "required": ["from", "direction"]
                },
                "measure": {
                    "type": "object",
                    "description": "Measure distance between two 3D points or object names: {from: [x,y,z]|name, to: [x,y,z]|name}",
                    "properties": {
                        "from": {"anyOf": [{"type": "string"}, {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3}]},
                        "to": {"anyOf": [{"type": "string"}, {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3}]}
                    },
                    "required": ["from", "to"]
                }
            }), json!([])),
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "library",
            "title": "Search CC0 asset library",
            "description": "Searches Poly Haven's free CC0 library for HDRIs, PBR texture sets, or 3D models. Use a returned id with run: {\"op\":\"fetch_asset\", \"kind\":..., \"id\":...}.",
            "inputSchema": object(json!({
                "kind": {"type": "string", "enum": ["hdris", "textures", "models"], "description": "Asset category to search."},
                "query": {"type": "string", "description": "Search keywords (e.g. 'studio', 'brick', 'wood', 'chair'). Empty returns top popular assets."},
                "limit": {"type": "integer", "description": "Max results to return (default 12, max 30)."}
            }), json!(["kind"])),
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "run",
            "title": "Change the scene",
            "description": "Runs commands in order: all of them, or none if one fails. Example: [{\"op\":\"add\",\"shape\":\"cube\",\"name\":\"Seat\",\"dimensions\":[0.5,0.5,0.05],\"location\":[0,0,0.45]},{\"op\":\"add_modifier\",\"object\":\"Seat\",\"type\":\"bevel\",\"settings\":{\"width\":0.01,\"segments\":3}}]. The tool `help` lists the commands.",
            "inputSchema": object(json!({
                "commands": {"type": "array", "items": {"type": "object", "properties": {"op": {"type": "string"}}, "required": ["op"]}},
                "look": {"description": "Also gives a picture of the result: true, or the arguments of `look`.", "anyOf": [{"type": "boolean"}, {"type": "object"}]},
                "same_step": {"type": "boolean", "description": "Makes this part of your last step, for a long job sent in several calls: one undo then takes all of it back."}
            }), json!(["commands"])),
            "annotations": {"readOnlyHint": false, "destructiveHint": false}
        },
        {
            "name": "look",
            "title": "Look at the scene",
            "description": "A picture of the scene from any side.",
            "inputSchema": object(look, json!([])),
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "help",
            "title": "Help on commands",
            "description": "All commands in a line each, or one topic in full: a command's name, \"modifiers\" or \"selection\" (how `on` works).",
            "inputSchema": object(json!({"topic": {"type": "string"}}), json!([])),
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "history",
            "title": "Undo and redo",
            "description": "Undoes or redoes steps, or lists them. Steps may be the person's as well as yours, so list before undoing more than your own.",
            "inputSchema": object(json!({
                "action": {"type": "string", "enum": ["undo", "redo", "list"]},
                "steps": {"type": "integer", "description": "How many, default 1."}
            }), json!(["action"])),
            "annotations": {"readOnlyHint": false, "destructiveHint": false}
        },
        {
            "name": "file",
            "title": "Files",
            "description": "new, open (.rooter), save (.rooter; without a path over the open file), import (.obj .stl .glb .gltf .blend, added to the scene) and export (.glb .obj .stl, by the ending). Paths are absolute. new and open refuse while there are unsaved changes, unless `discard` is true: ask the person first.",
            "inputSchema": object(json!({
                "action": {"type": "string", "enum": ["new", "open", "save", "import", "export"]},
                "path": {"type": "string"},
                "selected_only": {"type": "boolean", "description": "Export only what is selected."},
                "discard": {"type": "boolean", "description": "Throw unsaved changes away."},
                "empty": {"type": "boolean", "description": "new: without the starting cube, light and camera."}
            }), json!(["action"])),
            "annotations": {"readOnlyHint": false, "destructiveHint": true}
        }
    ])
}

/// A number short enough to read: four decimals at most.
fn n(x: f32) -> String {
    let s = format!("{x:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// A number a person might have typed: two digits that count.
#[must_use]
pub fn round(x: f32) -> f64 {
    let x = f64::from(x);
    if x == 0.0 || !x.is_finite() {
        return 0.0;
    }
    let step = 10f64.powi(1 - x.abs().log10().floor() as i32);
    (x * step).round() / step
}

fn v3(v: Vec3) -> String {
    format!("[{}, {}, {}]", n(v.x), n(v.y), n(v.z))
}

fn hex(c: [f32; 3]) -> String {
    let [r, g, b] = c.map(|x| (to_srgb(x.clamp(0.0, 1.0)) * 255.0).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The settings of a modifier without the noise of 32-bit numbers written as 64-bit ones.
fn modifier_text(m: &ModifierSpec) -> String {
    let mut v = serde_json::to_value(&m.kind).unwrap_or_default();
    let mut parts = Vec::new();
    if let Some(o) = v.as_object_mut() {
        for (k, x) in o.iter().filter(|(k, x)| *k != "type" && !x.is_null()) {
            let x = match (x.as_f64(), x.is_f64()) {
                (Some(f), true) => n(f as f32),
                _ => x.to_string(),
            };
            parts.push(format!("{k} {x}"));
        }
    }
    let off = if m.enabled { "" } else { " (off)" };
    format!("{}{off} {{{}}}", m.kind.label().to_lowercase(), parts.join(", "))
}

fn text(args: &Value, key: &str) -> Option<String> {
    args[key].as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}

fn flag(args: &Value, key: &str) -> Option<bool> {
    args[key].as_bool()
}

fn known(args: &Value, tool: &str, keys: &[&str]) -> Result<(), String> {
    match args {
        Value::Null => Ok(()),
        Value::Object(m) => match m.keys().find(|k| !keys.contains(&k.as_str())) {
            Some(k) => Err(format!("{tool} has no argument \"{k}\"; it has: {}", keys.join(", "))),
            None => Ok(()),
        },
        _ => Err(format!("the arguments of {tool} are an object")),
    }
}

fn names(scene: &Scene) -> String {
    let list: Vec<&str> = scene.objects.iter().take(30).map(|o| o.name.as_str()).collect();
    if list.is_empty() { "none, the scene is empty".into() } else { list.join(", ") }
}

fn find<'s>(scene: &'s Scene, name: &str) -> Result<&'s Arc<Object>, String> {
    scene.by_name(name).ok_or_else(|| format!("there is no object \"{name}\". There are: {}", names(scene)))
}

impl Host<'_> {
    pub fn call(&mut self, tool: &str, args: &Value) -> Result<Vec<Content>, String> {
        // A drag the person is in the middle of is theirs; what an agent sees and changes is the scene
        // without it.
        self.editor.end_live();
        match tool {
            "inspect" => {
                known(args, tool, &["object", "elements", "on", "limit", "raycast", "measure"])?;
                self.inspect(args).map(|t| vec![Content::Text(t)])
            }
            "library" => {
                known(args, tool, &["kind", "query", "limit"])?;
                self.library(args).map(|t| vec![Content::Text(t)])
            }
            "run" => {
                known(args, tool, &["commands", "look", "same_step"])?;
                self.run(args)
            }
            "look" => self.look(args),
            "help" => {
                known(args, tool, &["topic"])?;
                let t = help::topic(text(args, "topic").as_deref())?;
                Ok(vec![Content::Text(t)])
            }
            "history" => {
                known(args, tool, &["action", "steps"])?;
                self.history(args).map(|t| vec![Content::Text(t)])
            }
            "file" => {
                known(args, tool, &["action", "path", "selected_only", "discard", "empty"])?;
                self.file(args).map(|t| vec![Content::Text(t)])
            }
            _ => Err(format!("there is no tool \"{tool}\"")),
        }
    }

    /// The box around objects with their modifiers.
    fn bounds(&mut self, ids: &[u32]) -> Option<(Vec3, Vec3)> {
        bounds(self.editor, ids)
    }

    fn run(&mut self, args: &Value) -> Result<Vec<Content>, String> {
        let list = args["commands"].as_array().ok_or("\"commands\" is a list such as [{\"op\": \"add\", \"shape\": \"cube\"}]")?;
        let total = list.len();
        let fail = |i: usize, e: String| {
            let which = if total > 1 { format!("command {} of {total}: ", i + 1) } else { String::new() };
            format!("{which}{e}\nNothing was changed.")
        };
        let commands = list
            .iter()
            .enumerate()
            .map(|(i, v)| Command::from_json(v).map_err(|e| fail(i, e)))
            .collect::<Result<Vec<_>, _>>()?;
        let done = self.editor.run_part(&commands, flag(args, "same_step") == Some(true));
        let said = done.map_err(|(i, e)| fail(i, e))?;
        self.film = commands;
        let mut out = String::new();
        for (i, s) in said.iter().enumerate() {
            let _ = if total > 1 { writeln!(out, "{}. {s}", i + 1) } else { writeln!(out, "{s}") };
        }
        for w in self.warnings() {
            let _ = writeln!(out, "Warning: {w}");
        }
        let mut content = vec![Content::Text(out.trim_end().to_owned())];
        match &args["look"] {
            Value::Bool(true) => content.extend(self.look(&Value::Null)?),
            Value::Object(o) => content.extend(self.look(&Value::Object(o.clone()))?),
            _ => {}
        }
        Ok(content)
    }

    /// What modifiers had to complain about.
    fn warnings(&mut self) -> Vec<String> {
        let scene = self.editor.scene().clone();
        let mut out = Vec::new();
        for o in scene.objects.iter().filter(|o| !o.modifiers.is_empty()) {
            let Some(e) = self.editor.evaluated(o.id) else { continue };
            for (m, err) in o.modifiers.iter().zip(&e.errors) {
                if let Some(err) = err {
                    out.push(format!("{} of \"{}\": {err}", m.kind.label(), o.name));
                }
            }
        }
        out
    }

    fn history(&mut self, args: &Value) -> Result<String, String> {
        let steps = args["steps"].as_u64().unwrap_or(1).max(1);
        let action = text(args, "action").unwrap_or_default();
        let mut done = Vec::new();
        match action.as_str() {
            "undo" | "redo" => {
                for _ in 0..steps {
                    let step = if action == "undo" { self.editor.undo() } else { self.editor.redo() };
                    match step {
                        Some(s) => done.push(s),
                        None => break,
                    }
                }
                if done.is_empty() {
                    return Err(format!("there is nothing to {action}"));
                }
                Ok(format!("{action}: {}", done.join(", ")))
            }
            "list" => {
                let all: Vec<&str> = self.editor.steps().collect();
                let last: Vec<String> = all.iter().rev().take(30).enumerate().map(|(i, s)| format!("{}. {s}", i + 1)).collect();
                Ok(if last.is_empty() { "nothing to undo".into() } else { format!("Latest first:\n{}", last.join("\n")) })
            }
            _ => Err("\"action\" is undo, redo or list".into()),
        }
    }

    fn file(&mut self, args: &Value) -> Result<String, String> {
        let action = text(args, "action").unwrap_or_default();
        let path = text(args, "path").map(PathBuf::from);
        if let Some(p) = &path
            && !p.is_absolute()
        {
            return Err(format!("give an absolute path, not \"{}\"", p.display()));
        }
        let need = || path.clone().ok_or_else(|| format!("{action} needs a \"path\""));
        if matches!(action.as_str(), "new" | "open") && self.editor.is_modified() && flag(args, "discard") != Some(true) {
            return Err("there are unsaved changes. Save them first, or, if the person agrees, pass \"discard\": true".into());
        }
        match action.as_str() {
            "new" => {
                let scene = if flag(args, "empty") == Some(true) { Scene::default() } else { Scene::starter() };
                self.editor.reset(scene, None);
                self.eye.camera = None;
                Ok(format!("new scene with: {}", names(self.editor.scene())))
            }
            "open" => {
                open(self.editor, &need()?)?;
                self.eye.camera = None;
                Ok(format!("opened; objects: {}", names(self.editor.scene())))
            }
            "save" => {
                let path = match path.or_else(|| self.editor.path.clone()) {
                    Some(p) => p,
                    None => return Err("the scene has no file yet: give a \"path\" ending in .rooter".into()),
                };
                save(self.editor, &path)
            }
            "import" => import(self.editor, &need()?),
            "export" => io::export(self.editor.scene(), &need()?, flag(args, "selected_only") == Some(true)),
            _ => Err("\"action\" is new, open, save, import or export".into()),
        }
    }

    fn library(&self, args: &Value) -> Result<String, String> {
        let kind_str = text(args, "kind").ok_or("\"kind\" is hdris, textures or models")?;
        let query = text(args, "query").unwrap_or_default();
        let limit = args["limit"].as_u64().unwrap_or(12).clamp(1, 30) as usize;
        let items = polyhaven::search(&kind_str, &query, limit)?;
        if items.is_empty() {
            return Ok(format!("No Poly Haven {kind_str} matched \"{query}\"."));
        }
        let mut out = format!("Poly Haven {kind_str} ({} results):\n", items.len());
        for it in &items {
            let tags = if it.tags.is_empty() {
                String::new()
            } else {
                format!(" [{}]", it.tags.iter().take(5).cloned().collect::<Vec<_>>().join(", "))
            };
            let cats = if it.categories.is_empty() {
                String::new()
            } else {
                format!(" ({})", it.categories.join(", "))
            };
            let _ = writeln!(out, "- id: \"{}\" — {}{cats}{tags}", it.id, it.name);
        }
        out.push_str("Use run with {\"op\": \"fetch_asset\", \"kind\": \"...\", \"id\": \"...\"} to download and apply.");
        Ok(out)
    }

    // ---- Inspecting

    fn inspect(&mut self, args: &Value) -> Result<String, String> {
        let scene = self.editor.scene().clone();
        if let Some(rc) = args["raycast"].as_object() {
            let from: [f32; 3] = serde_json::from_value(rc.get("from").cloned().unwrap_or(Value::Null))
                .map_err(|_| "raycast.from must be [x, y, z]")?;
            let dir: [f32; 3] = serde_json::from_value(rc.get("direction").cloned().unwrap_or(Value::Null))
                .map_err(|_| "raycast.direction must be [dx, dy, dz]")?;
            let ignore: Option<String> = rc
                .get("ignore")
                .and_then(|v| v.as_str().map(str::to_owned).or_else(|| v.as_array()?.first()?.as_str().map(str::to_owned)));
            return match raycast_scene(&scene, from.into(), dir.into(), ignore.as_deref()) {
                Some(h) => Ok(format!(
                    "Hit \"{}\" at {}, normal {}, distance {}, face {}.",
                    h.object,
                    v3(h.point),
                    v3(h.normal),
                    n(h.distance),
                    h.face
                )),
                None => Ok("Miss: ray hit nothing.".into()),
            };
        }
        if let Some(ms) = args["measure"].as_object() {
            let mut resolve = |k: &str| -> Result<(Vec3, String), String> {
                match ms.get(k) {
                    Some(Value::String(name)) => {
                        let o = find(&scene, name)?;
                        let pos = self
                            .bounds(&[o.id])
                            .map_or(scene.world(o).w_axis.truncate(), |(a, b)| (a + b) * 0.5);
                        Ok((pos, format!("\"{name}\" {}", v3(pos))))
                    }
                    Some(v) => {
                        let p: [f32; 3] = serde_json::from_value(v.clone())
                            .map_err(|_| format!("measure.{k} must be an object name or [x, y, z]"))?;
                        Ok((p.into(), v3(p.into())))
                    }
                    None => Err(format!("measure needs \"{k}\"")),
                }
            };
            let (a, la) = resolve("from")?;
            let (b, lb) = resolve("to")?;
            let d = b - a;
            let horiz = Vec2::new(d.x, d.y).length();
            return Ok(format!(
                "From {la} to {lb}: distance {}, delta {}, horizontal {}, vertical {}.",
                n(d.length()),
                v3(d),
                n(horiz),
                n(d.z)
            ));
        }
        let name = text(args, "object");
        if let Some(kind) = text(args, "elements") {
            let o = match &name {
                Some(n) => find(&scene, n)?,
                None => scene.active().ok_or("say which \"object\"")?,
            };
            let on = match &args["on"] {
                Value::Null => None,
                q => Some(serde_json::from_value::<Query>(q.clone()).map_err(|e| format!("\"on\": {e}"))?),
            };
            let limit = args["limit"].as_u64().unwrap_or(60).clamp(1, 2000) as usize;
            return elements(&scene, o, &kind, on.as_ref(), limit);
        }
        if let Some(n) = name {
            let o = Arc::clone(find(&scene, &n)?);
            return Ok(self.inspect_object(&scene, &o));
        }
        let mut out = String::new();
        let file = self.editor.path.as_ref().map_or_else(|| "not saved in a file yet".into(), |p| p.display().to_string());
        let changed = if self.editor.is_modified() { ", with unsaved changes" } else { "" };
        let mode = match scene.mode {
            Mode::Edit => "edit",
            Mode::Sculpt => "sculpt",
            Mode::Object => "object",
        };
        let last = self.editor.steps().next_back().map_or_else(String::new, |s| format!(", last step: {s}"));
        let _ = writeln!(out, "File: {file}{changed}. Mode: {mode}{last}.");
        let c = scene.clock;
        if c != Default::default() || scene.objects.iter().any(|o| !o.anim.is_empty()) {
            let (start, end, fps) = (n(c.start), n(c.end), n(c.fps));
            let long = n(c.seconds(c.end - c.start));
            let _ = writeln!(out, "Time: frame {}; it plays from {start} to {end} at {fps} frames a second, {long} s.", n(c.frame));
        }
        let _ = writeln!(out, "{} objects{}", scene.objects.len(), if scene.objects.is_empty() { "" } else { ":" });
        for o in scene.objects.iter().take(200) {
            let _ = writeln!(out, "- {}", self.line(&scene, o));
        }
        if scene.objects.len() > 200 {
            let _ = writeln!(out, "... and {} more", scene.objects.len() - 200);
        }
        if !scene.materials.is_empty() {
            let _ = writeln!(out, "Materials:");
            for m in &scene.materials {
                let glow = if m.emission_strength > 0.0 {
                    format!(", glows {} x{}", hex(m.emission), n(m.emission_strength))
                } else {
                    String::new()
                };
                let (metal, rough) = (n(m.metallic), n(m.roughness));
                let _ = write!(out, "- {}: {}, metallic {metal}, roughness {rough}{glow}", m.name, hex(m.color));
                if m.subsurface > 0.0 {
                    let _ = write!(out, ", subsurface {} with radius {}", n(m.subsurface), n(m.subsurface_radius));
                }
                if m.bump > 0.0 {
                    let _ = write!(out, ", bump {} of size {}", n(m.bump), v3(m.bump_size.into()));
                }
                if m.clearcoat > 0.0 {
                    let _ = write!(out, ", clearcoat {} (rough {})", n(m.clearcoat), n(m.clearcoat_roughness));
                }
                if m.transmission > 0.0 {
                    let _ = write!(out, ", glass transmission {} (ior {})", n(m.transmission), n(m.ior));
                }
                if m.alpha < 0.999 {
                    let _ = write!(out, ", alpha {}", n(m.alpha));
                }
                let maps: Vec<String> = [
                    ("color", &m.color_map),
                    ("normal", &m.normal_map),
                    ("roughness", &m.roughness_map),
                    ("metallic", &m.metallic_map),
                    ("ao", &m.ao_map),
                    ("alpha", &m.alpha_map),
                    ("emission", &m.emission_map),
                ]
                .into_iter()
                .filter_map(|(k, v)| v.as_ref().map(|img| format!("{k}:{img}")))
                .collect();
                if !maps.is_empty() {
                    let _ = write!(out, ", maps [{}]", maps.join(", "));
                }
                out.push_str(if m.hair { ", hair\n" } else { "\n" });
            }
        }
        if !scene.images.is_empty() {
            let list: Vec<String> = scene
                .images
                .iter()
                .map(|i| format!("{} ({}x{})", i.name, i.width, i.height))
                .collect();
            let _ = writeln!(out, "Images: {}", list.join(", "));
        }
        if scene.world != Default::default() {
            let _ = write!(
                out,
                "World: background {}, light {}, exposure {}",
                hex(scene.world.background),
                n(scene.world.light),
                n(scene.world.exposure)
            );
            if let Some(h) = &scene.world.hdri {
                let _ = write!(
                    out,
                    ", HDRI \"{h}\" (rot {} deg, visible {})",
                    n(scene.world.rotation),
                    scene.world.show_hdri
                );
            }
            out.push('\n');
        }
        for w in self.warnings() {
            let _ = writeln!(out, "Warning: {w}");
        }
        Ok(out)
    }

    /// An object in a line.
    fn line(&mut self, scene: &Scene, o: &Object) -> String {
        let mut s = format!("{} ({}", o.name, o.kind_name());
        match &o.kind {
            ObjectKind::Light(l) => {
                let kind = match l.kind {
                    LightKind::Sun => "sun",
                    LightKind::Point => "point",
                    LightKind::Area => "area",
                    LightKind::Spot => "spot",
                };
                let _ = write!(s, ", {kind}, power {}, {}, size {}", n(l.power), hex(l.color), n(l.size));
                if l.kind == LightKind::Spot {
                    let _ = write!(s, ", angle {} deg, blend {}", n(l.spot_angle), n(l.spot_blend));
                }
            }
            ObjectKind::Camera { fov } => {
                let _ = write!(s, ", fov {}", n(*fov));
            }
            ObjectKind::Armature(arm) => {
                let _ = write!(s, ", {} bones", arm.bones.len());
            }
            _ => {}
        }
        let world = scene.world(o);
        let _ = write!(s, ") at {}", v3(world.w_axis.truncate()));
        if o.rotation.length() > 1e-3 {
            let _ = write!(s, ", rotation {}", v3(o.rotation));
        }
        if let Some(m) = o.mesh() {
            if let Some((lo, hi)) = self.bounds(&[o.id]) {
                let _ = write!(s, ", size {}, from {} to {}", v3(hi - lo), v3(lo), v3(hi));
            }
            let _ = match m.faces_num() {
                0 => write!(s, ", {} points and {} edges without faces", m.verts_num(), m.edges.len()),
                f => write!(s, ", {f} faces"),
            };
            if !o.modifiers.is_empty() {
                let shown = self.editor.evaluated(o.id).map_or(0, |e| e.mesh.faces_num());
                let list: Vec<String> = o.modifiers.iter().map(|m| m.kind.label().to_lowercase()).collect();
                let _ = write!(s, " ({shown} with {})", list.join(", "));
            }
        }
        if !o.materials.is_empty() {
            let _ = write!(s, ", material {}", o.materials.join(" / "));
        }
        if let Some(p) = &o.parent {
            let _ = write!(s, ", child of {p}");
        }
        if let Some(a) = &o.aim {
            let _ = write!(s, ", stays turned to {}", a.at);
        }
        if !o.shapes.is_empty() {
            let list: Vec<String> = o.shapes.iter().map(|(k, v)| format!("{k} {}", n(*v))).collect();
            let _ = write!(s, ", shapes on: {}", list.join(", "));
        }
        if !o.anim.is_empty() {
            let list: Vec<String> = o.anim.iter().map(|c| c.what.to_string()).collect();
            let _ = write!(s, ", animated: {}", list.join(", "));
        }
        for (on, what) in
            [(!o.visible, "hidden"), (o.selected, "selected"), (scene.active == Some(o.id) && o.selected, "active")]
        {
            if on {
                let _ = write!(s, ", {what}");
            }
        }
        s
    }

    fn inspect_object(&mut self, scene: &Scene, o: &Object) -> String {
        let mut out = format!("{}\n", self.line(scene, o));
        if o.parent.is_some() || (o.scale - Vec3::ONE).length() > 1e-5 {
            let _ = writeln!(out, "Own transform: location {}, rotation {}, scale {}", v3(o.location), v3(o.rotation), v3(o.scale));
        }
        let children: Vec<&str> =
            scene.objects.iter().filter(|c| c.parent.as_deref() == Some(&o.name)).map(|c| c.name.as_str()).collect();
        if !children.is_empty() {
            let _ = writeln!(out, "Children: {}", children.join(", "));
        }
        for c in &*o.anim {
            let value = |v: [f32; 3]| if c.what.is_vector() { v3(v.into()) } else { n(v[0]) };
            let list: Vec<String> = c.keys.iter().take(24).map(|k| format!("{}: {}", n(k.frame), value(k.value))).collect();
            let more = if c.keys.len() > 24 { format!(" and {} more", c.keys.len() - 24) } else { String::new() };
            let _ = writeln!(out, "Keys of {} by frame: {}{more}", c.what, list.join(", "));
        }
        if let ObjectKind::Armature(arm) = &o.kind {
            let _ = writeln!(out, "Bones ({}):", arm.bones.len());
            for b in &arm.bones {
                let par = b.parent.as_deref().unwrap_or("root");
                let _ = writeln!(
                    out,
                    "- {}: head {} -> tail {}, parent {}, pose_rot {}",
                    b.name,
                    v3(b.head.into()),
                    v3(b.tail.into()),
                    par,
                    v3(b.pose_rotation.into())
                );
            }
            return out;
        }
        let Some(m) = o.mesh() else { return out };
        let shapes: Vec<&str> = rooter_core::shapes::names(m).collect();
        if !shapes.is_empty() {
            let _ = writeln!(out, "Shapes: {}", shapes.join(", "));
        }
        if let Some(s) = rooter_core::shapes::making(m) {
            let _ = writeln!(out, "The shape \"{s}\" is being made; end_shape ends that");
        }
        let world = scene.world(o);
        out.push_str(&report("Mesh", m, world));
        for (i, md) in o.modifiers.iter().enumerate() {
            let _ = writeln!(out, "Modifier {i}: {}", modifier_text(md));
        }
        if !o.modifiers.is_empty()
            && let Some(e) = self.editor.evaluated(o.id)
        {
            let (shown, errors) = (Arc::clone(&e.mesh), e.errors.clone());
            for (i, e) in errors.iter().enumerate().filter_map(|(i, e)| Some((i, e.as_ref()?))) {
                let _ = writeln!(out, "Modifier {i} failed: {e}");
            }
            out.push_str(&report("After modifiers", &shown, world));
        }
        if o.materials.len() > 1 {
            let mut count = vec![0; o.materials.len()];
            for i in mesh::material_indices(m) {
                if let Some(c) = count.get_mut(ix(i)) {
                    *c += 1;
                }
            }
            let list: Vec<String> = o.materials.iter().zip(count).map(|(m, c)| format!("{m} on {c} faces")).collect();
            let _ = writeln!(out, "Materials: {}", list.join(", "));
        }
        let [v, e, f] = Selection::of(m).counts();
        if v > 0 {
            let _ = writeln!(out, "Selected elements: {v} vertices, {e} edges, {f} faces");
        }
        out
    }

    // ---- Looking

    /// Does something with the scene as it is at another frame.
    fn at<R>(&mut self, frame: f32, work: impl FnOnce(&mut Self) -> R) -> R {
        let mut there = self.editor.at_frame(frame);
        std::mem::swap(self.editor, &mut there);
        let r = work(self);
        std::mem::swap(self.editor, &mut there);
        r
    }

    fn look(&mut self, args: &Value) -> Result<Vec<Content>, String> {
        let keys = ["view", "focus", "frame", "shading", "labels", "wires", "overlays", "size", "save", "show_user", "play"];
        known(args, "look", &keys)?;
        let list = match &args["frame"] {
            Value::Null => Vec::new(),
            Value::Array(a) => a.iter().collect(),
            one => vec![one],
        };
        let frames: Option<Vec<f32>> = list.iter().map(|v| v.as_f64().map(|x| x as f32).filter(|x| x.is_finite())).collect();
        let frames = frames.filter(|f| f.len() <= 16).ok_or("\"frame\" is a number, or up to 16 of them: [0, 10, 20]")?;
        let show = flag(args, "show_user") == Some(true);
        let content = match frames[..] {
            [f] => {
                let content = self.at(f, |h| h.look_at(args, &[]))?;
                if show {
                    self.editor.go_to(f);
                }
                content
            }
            _ => self.look_at(args, &frames)?,
        };
        if let Some(on) = flag(args, "play") {
            self.eye.play = Some(on);
        }
        Ok(content)
    }

    /// A picture of now, or of several frames.
    #[allow(clippy::too_many_lines)]
    fn look_at(&mut self, args: &Value, frames: &[f32]) -> Result<Vec<Content>, String> {
        let scene = self.editor.scene().clone();
        let mut focus = Vec::new();
        for f in args["focus"].as_array().into_iter().flatten() {
            focus.push(find(&scene, f.as_str().unwrap_or_default())?.id);
        }
        let frame_on = if focus.is_empty() {
            scene.objects.iter().filter(|o| o.mesh().is_some() && scene.is_shown(o)).map(|o| o.id).collect()
        } else {
            focus.clone()
        };
        let around = self.bounds(&frame_on).unwrap_or((Vec3::splat(-1.0), Vec3::splat(1.0)));
        let shading = match args["shading"].as_str() {
            None => None,
            Some("solid") => Some(Shading::Solid),
            Some("rendered") => Some(Shading::Rendered),
            Some("pathtraced") => Some(Shading::PathTraced),
            Some("wire") => Some(Shading::Wire),
            Some(s) => return Err(format!("there is no shading \"{s}\": solid, rendered, pathtraced or wire")),
        };
        let side = |i: usize, default: u32| {
            args["size"][i].as_u64().map_or(default, |x| x.clamp(64, 2048) as u32)
        };
        let user = args["view"] == "user";
        let size = if user {
            let k = (1400.0 / self.eye.size[0].max(self.eye.size[1]) as f32).min(1.0);
            [0, 1].map(|i| side(i, (self.eye.size[i] as f32 * k).max(64.0) as u32))
        } else {
            [side(0, 1000), side(1, 750)]
        };
        let overlays = flag(args, "overlays").unwrap_or(true);
        let base = Frame {
            size,
            shading: shading.unwrap_or(if user { self.eye.shading } else { Shading::Solid }),
            grid: overlays && (!user || self.eye.grid),
            overlays,
            helpers: overlays && (!user || self.eye.helpers),
            wires: flag(args, "wires").unwrap_or(user && self.eye.wires),
            ..Default::default()
        };

        let mut said = String::new();
        let pixels = if !frames.is_empty() {
            if args["view"] == "all" {
                return Err("view \"all\" shows one frame; choose one view for several frames".into());
            }
            let across = (frames.len() as f32).sqrt().ceil() as u32;
            let part = [size[0] / across, size[1] / (frames.len() as u32).div_ceil(across)];
            let mut whole = vec![0u8; (size[0] * size[1] * 4) as usize];
            for (i, f) in (0u32..).zip(frames) {
                let mut p = self.at(*f, |h| {
                    let scene = h.editor.scene().clone();
                    let (view, ..) = h.view(&args["view"], &scene, around, part)?;
                    let mut p = h.picture(&Frame { view, size: part, ..base.clone() })?;
                    h.label(args, &scene, &focus, &view, part, &mut p)?;
                    Ok::<_, String>(p)
                })?;
                labels::draw(&mut p, part, 40.0, 14.0, &n(*f), [255, 255, 255], 2);
                paste(&mut whole, size, &p, part, [i % across * part[0], i / across * part[1]]);
            }
            let list: Vec<String> = frames.iter().map(|f| n(*f)).collect();
            let _ = write!(said, "Frames {}, from left to right and down.", list.join(", "));
            whole
        } else if args["view"] == "all" {
            let half = [size[0] / 2, size[1] / 2];
            let mut whole = vec![0u8; (size[0] * size[1] * 4) as usize];
            let places = [("front", [0, 0]), ("right", [half[0], 0]), ("top", [0, half[1]]), ("iso", [half[0], half[1]])];
            for (name, at) in places {
                let view = named(name, around, half)?;
                let mut part = self.picture(&Frame { view, size: half, ..base.clone() })?;
                self.label(args, &scene, &focus, &view, half, &mut part)?;
                labels::draw(&mut part, half, 40.0, 14.0, name, [255, 255, 255], 2);
                paste(&mut whole, size, &part, half, at);
            }
            said.push_str("Front (top left), right (top right), top (bottom left) and a free view.");
            whole
        } else {
            let (view, camera, what) = self.view(&args["view"], &scene, around, size)?;
            if flag(args, "show_user") == Some(true) {
                self.eye.camera = camera;
                if view.through.is_none() {
                    self.eye.view = view;
                }
                self.eye.shading = base.shading;
                // What was said about them holds for the window too.
                self.eye.grid = flag(args, "overlays").unwrap_or(self.eye.grid);
                self.eye.helpers = flag(args, "overlays").unwrap_or(self.eye.helpers);
            }
            let _ = write!(said, "{what}");
            let mut p = self.picture(&Frame { view, ..base.clone() })?;
            self.label(args, &scene, &focus, &view, size, &mut p)?;
            p
        };
        let png = rooter_render::png(&pixels, size)?;
        if let Some(path) = text(args, "save") {
            let path = PathBuf::from(path);
            if !path.is_absolute() || path.extension().is_none_or(|e| !e.eq_ignore_ascii_case("png")) {
                return Err("\"save\" is an absolute path ending in .png".into());
            }
            file::write_whole(&path, &png, false)?;
            let _ = write!(said, " Saved to {}.", path.display());
        }
        Ok(vec![Content::Text(said), Content::Png(png)])
    }

    fn picture(&mut self, frame: &Frame) -> Result<Vec<u8>, String> {
        let passes = if frame.shading == Shading::PathTraced {
            rooter_render::PT_PASSES
        } else {
            rooter_render::PASSES
        };
        self.renderer.still(self.editor, frame, self.target, passes);
        self.renderer.read(self.target)
    }

    /// The view asked for, the camera it is through, and what to say about it.
    fn view(
        &self,
        v: &Value,
        scene: &Scene,
        around: (Vec3, Vec3),
        size: [u32; 2],
    ) -> Result<(View, Option<String>, String), String> {
        let aspect = size[0] as f32 / size[1] as f32;
        match v {
            Value::Null => {
                let view = named("iso", around, size)?;
                Ok((view, None, describe("iso", &view)))
            }
            Value::String(s) if s == "user" => {
                let view = self.eye.seen(scene);
                Ok((view, self.eye.camera.clone(), describe("What the person sees", &view)))
            }
            Value::String(s) if s == "camera" || s.starts_with("camera:") => {
                let name = s.strip_prefix("camera:").map(str::trim);
                let view = View::camera(scene, name).ok_or("there is no such camera; add one with add_camera")?;
                let first = |o: &&Arc<Object>| matches!(o.kind, ObjectKind::Camera { .. });
                let name = name.map(str::to_owned).or_else(|| {
                    scene.active().filter(first).or_else(|| scene.objects.iter().find(first)).map(|o| o.name.clone())
                });
                Ok((view, name.clone(), format!("Through the camera \"{}\".", name.unwrap_or_default())))
            }
            Value::String(s) => {
                let view = named(s, around, size)?;
                Ok((view, None, describe(s, &view)))
            }
            Value::Object(o) => {
                known(v, "view", &["azimuth", "elevation", "from", "at", "zoom", "ortho", "fov"])?;
                let num = |k: &str| o.get(k).and_then(Value::as_f64).map(|x| x as f32).filter(|x| x.is_finite());
                let point = |k: &str| -> Result<Option<Vec3>, String> {
                    match o.get(k) {
                        None => Ok(None),
                        Some(p) => serde_json::from_value::<[f32; 3]>(p.clone())
                            .map(|p| Some(p.into()))
                            .map_err(|_| format!("\"{k}\" is a point [x, y, z]")),
                    }
                };
                let mut view = View { ortho: flag(v, "ortho") == Some(true), ..Default::default() };
                if let Some(f) = num("fov") {
                    view.fov = f.clamp(1.0, 150.0);
                }
                let (from, at) = (point("from")?, point("at")?);
                if let Some(from) = from {
                    let at = at.unwrap_or((around.0 + around.1) / 2.0);
                    let d = from - at;
                    if d.length() < 1e-4 {
                        return Err("\"from\" and \"at\" are the same point".into());
                    }
                    view.target = at;
                    view.distance = d.length();
                    view.azimuth = d.x.atan2(-d.y).to_degrees();
                    view.elevation = (d.z / d.length()).clamp(-1.0, 1.0).asin().to_degrees();
                } else {
                    view.azimuth = num("azimuth").unwrap_or(view.azimuth);
                    view.elevation = num("elevation").unwrap_or(view.elevation).clamp(-90.0, 90.0);
                    view.frame(around.0, around.1, aspect);
                    if let Some(at) = at {
                        view.target = at;
                    }
                }
                view.distance /= num("zoom").unwrap_or(1.0).clamp(0.01, 1000.0);
                Ok((view, None, describe("Free view", &view)))
            }
            _ => Err("\"view\" is a name or an object".into()),
        }
    }

    /// Writes names or numbers into a picture.
    fn label(
        &mut self,
        args: &Value,
        scene: &Scene,
        focus: &[u32],
        view: &View,
        size: [u32; 2],
        pixels: &mut [u8],
    ) -> Result<(), String> {
        let Some(kind) = args["labels"].as_str() else { return Ok(()) };
        let zoom = if size[0].max(size[1]) > 1100 { 2 } else { 1 };
        let s = Vec2::new(size[0] as f32, size[1] as f32);
        let matrix = view.matrix(s.x / s.y);
        if kind == "objects" {
            for o in scene.objects.iter().filter(|o| scene.is_shown(o)) {
                let middle = self.bounds(&[o.id]).map_or(scene.world(o).w_axis.truncate(), |(a, b)| (a + b) / 2.0);
                if let Some(p) = project(matrix, middle, s) {
                    labels::draw(pixels, size, p.x, p.y, &o.name, [255, 255, 255], zoom + 1);
                }
            }
            return Ok(());
        }
        let id = focus.first().copied().or(scene.active).ok_or("labels need an object in \"focus\"")?;
        let o = scene.by_id(id).ok_or("the object is gone")?;
        let m = o.mesh().ok_or_else(|| format!("\"{}\" has no mesh", o.name))?;
        let world = scene.world(o);
        let co = |v: i32| world.transform_point3(m.positions[ix(v)].into());
        let points: Vec<Vec3> = match kind {
            "vertices" => (0..m.verts_num()).map(|v| co(v as i32)).collect(),
            "edges" => m.edges.iter().map(|&[a, b]| (co(a) + co(b)) / 2.0).collect(),
            "faces" => (0..m.faces_num()).map(|f| world.transform_point3(mesh::face_center(m, f))).collect(),
            _ => return Err("\"labels\" is objects, vertices, edges or faces".into()),
        };
        // Those hidden behind the mesh would only confuse.
        let mut left = 400;
        for (i, p) in points.iter().enumerate() {
            let Some(at) = project(matrix, *p, s) else { continue };
            if at.x < 0.0 || at.y < 0.0 || at.x > s.x || at.y > s.y {
                continue;
            }
            let ray = view.ray(at, s);
            let depth = (*p - ray.from).dot(ray.dir);
            if pick::raycast(m, world, ray).is_some_and(|h| h.distance < depth - depth.abs() * 2e-3 - 1e-4) {
                continue;
            }
            labels::draw(pixels, size, at.x, at.y, &i.to_string(), [255, 226, 120], zoom);
            left -= 1;
            if left == 0 {
                break;
            }
        }
        Ok(())
    }
}

/// Puts a picture into a larger one.
fn paste(whole: &mut [u8], size: [u32; 2], part: &[u8], its: [u32; 2], at: [u32; 2]) {
    let row = (its[0] * 4) as usize;
    for (y, line) in (0u32..).zip(part.chunks_exact(row)) {
        let to = (((y + at[1]) * size[0] + at[0]) * 4) as usize;
        whole[to..to + row].copy_from_slice(line);
    }
}

/// The box around objects with their modifiers, in the world.
pub fn bounds(editor: &mut Editor, ids: &[u32]) -> Option<(Vec3, Vec3)> {
    let mut out: Option<(Vec3, Vec3)> = None;
    for &id in ids {
        let Some(o) = editor.scene().by_id(id).cloned() else { continue };
        let world = editor.scene().world(&o);
        let place = world.w_axis.truncate();
        let b = match editor.evaluated(id) {
            Some(e) => mesh::bounds(&e.mesh, world),
            None => Some((place, place)),
        };
        if let Some((lo, hi)) = b {
            out = Some(out.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
        }
    }
    out
}

fn named(name: &str, around: (Vec3, Vec3), size: [u32; 2]) -> Result<View, String> {
    let (azimuth, elevation) = View::named(name).ok_or_else(|| {
        format!("there is no view \"{name}\": front, back, left, right, top, bottom, iso, all, camera or user")
    })?;
    let ortho = !matches!(name, "iso" | "perspective");
    let mut v = View { azimuth, elevation, ortho, ..Default::default() };
    v.frame(around.0, around.1, size[0] as f32 / size[1] as f32);
    Ok(v)
}

fn describe(name: &str, v: &View) -> String {
    let axis = |d: Vec3| {
        let a = d.abs();
        let (i, c) = if a.x >= a.y && a.x >= a.z { (d.x, 'X') } else if a.y >= a.z { (d.y, 'Y') } else { (d.z, 'Z') };
        (a.max_element() > 0.99).then(|| format!("{}{c}", if i < 0.0 { "-" } else { "+" }))
    };
    let height = 2.0 * v.distance * (v.fov.to_radians() / 2.0).tan();
    let sides = match (axis(v.right()), axis(v.up())) {
        (Some(r), Some(u)) => format!(" {r} is to the right and {u} is up."),
        _ => format!(" From azimuth {}, elevation {}.", n(v.azimuth), n(v.elevation)),
    };
    let what = if v.ortho { "orthographic" } else { "perspective" };
    let mut c = name.chars();
    let title: String = c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
    format!("{title}, {what}.{sides} The picture is about {} units high.", n(height))
}

fn report(what: &str, m: &MeshData, world: Mat4) -> String {
    let r = mesh::report(m, world);
    let mut s = format!(
        "{what}: {} vertices, {} edges, {} faces ({} triangles, {} quads, {} larger), area {}",
        r.vertices, r.edges, r.faces, r.triangles, r.quads, r.ngons, n(r.area)
    );
    match r.volume {
        Some(v) => {
            let _ = write!(s, ", closed, volume {}", n(v));
            if v < 0.0 {
                s.push_str(" (negative: the faces point inwards, use recalc_normals)");
            }
        }
        None => s.push_str(", not closed"),
    }
    for (count, problem) in [
        (r.boundary_edges, "open border edges"),
        (r.non_manifold_edges, "edges with more than two faces or none"),
        (r.flipped_edges, "edges between faces that point opposite ways"),
        (r.loose_vertices, "loose vertices"),
        (r.zero_area_faces, "faces without area"),
    ] {
        if count > 0 {
            let _ = write!(s, "; {count} {problem}");
        }
    }
    s.push('\n');
    s
}

/// Elements with their numbers and places.
fn elements(scene: &Scene, o: &Object, kind: &str, on: Option<&Query>, limit: usize) -> Result<String, String> {
    let m = o.mesh().ok_or_else(|| format!("\"{}\" has no mesh", o.name))?;
    let world = scene.world(o);
    let mode = match kind {
        "vertices" => SelectMode::Vertex,
        "edges" => SelectMode::Edge,
        "faces" => SelectMode::Face,
        _ => return Err("\"elements\" is vertices, edges or faces".into()),
    };
    let found = on.map(|q| q.find(m, world, mode)).transpose()?;
    let co = |v: i32| world.transform_point3(m.positions[ix(v)].into());
    let picked = |marks: Option<&Vec<bool>>, len: usize| -> Vec<usize> {
        (0..len).filter(|&i| marks.is_none_or(|m| m[i])).collect()
    };
    let mut out = String::new();
    let (total, shown) = match mode {
        SelectMode::Vertex => {
            let list = picked(found.as_ref().map(|s| &s.verts), m.verts_num());
            for &v in list.iter().take(limit) {
                let _ = writeln!(out, "vertex {v}: {}", v3(co(v as i32)));
            }
            (list.len(), list.len().min(limit))
        }
        SelectMode::Edge => {
            let topo = Topo::new(m);
            let list = picked(found.as_ref().map(|s| &s.edges), m.edges.len());
            for &e in list.iter().take(limit) {
                let [a, b] = m.edges[e];
                let (p, q) = (co(a), co(b));
                let faces = topo.edge_faces(e);
                let _ = writeln!(
                    out,
                    "edge {e}: vertices {a}, {b}; from {} to {}; length {}; faces {faces:?}",
                    v3(p), v3(q), n(p.distance(q))
                );
            }
            (list.len(), list.len().min(limit))
        }
        SelectMode::Face => {
            let turn = glam::Mat3::from_mat4(world).inverse().transpose();
            let normals = mesh::face_normals(m);
            let slots = mesh::material_indices(m);
            let list = picked(found.as_ref().map(|s| &s.faces), m.faces_num());
            for &f in list.iter().take(limit) {
                let corners: Vec<i32> = m.face(f).map(|c| m.corner_verts[c]).collect();
                let _ = write!(
                    out,
                    "face {f}: center {}, normal {}, vertices {corners:?}",
                    v3(world.transform_point3(mesh::face_center(m, f))),
                    v3((turn * normals[f]).normalize_or_zero())
                );
                if o.materials.len() > 1 {
                    let _ = write!(out, ", {}", o.materials.get(ix(slots[f])).map_or("no material", String::as_str));
                }
                out.push('\n');
            }
            (list.len(), list.len().min(limit))
        }
    };
    let more = if total > shown { format!(" The first {shown}; narrow it with \"on\" or raise \"limit\".") } else { String::new() };
    Ok(format!("{total} {kind} of \"{}\", places in the world.{more}\n{out}", o.name))
}

// ---- Files, for the window as well

pub fn open(editor: &mut Editor, path: &Path) -> Result<(), String> {
    let scene = file::open(path)?;
    editor.reset(scene, Some(path.to_owned()));
    Ok(())
}

pub fn save(editor: &mut Editor, path: &Path) -> Result<String, String> {
    if path.extension().is_none_or(|e| !e.eq_ignore_ascii_case(file::EXTENSION)) {
        return Err(format!("scenes are saved as .{}; to write other formats, export", file::EXTENSION));
    }
    file::save(editor.scene(), path)?;
    editor.path = Some(path.to_owned());
    editor.mark_saved();
    Ok(format!("saved {}", path.display()))
}

pub fn import(editor: &mut Editor, path: &Path) -> Result<String, String> {
    let mut scene = editor.scene().clone();
    let said = io::import(&mut scene, path)?;
    editor.replace("Import", scene);
    Ok(said)
}
