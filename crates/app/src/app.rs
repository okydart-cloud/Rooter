//! The window: its state, the menus, the keys and the files.

use crate::actions::{self, ACTIONS, Do, Menu};
use crate::bridge::Bridge;
use crate::drag::{Drag, Lock, Op};
use crate::host::{self, Eye, Host};
use crate::show::{Glide, Show};
use crate::theme;
use crate::timeline::{self, KeyDrag, Play};
use crate::viewport::{HELPERS, SHAPES};
use egui::{Align2, Button, Context, Id, Key, Modifiers, Panel, RichText, Ui, ViewportCommand, vec2};
use glam::Vec2;
use rooter_core::command::{MeshOp, Pivot, SceneOp, Shape};
use rooter_core::query::{Action, Query};
use rooter_core::scene::{Mode, SelectMode};
use rooter_core::sculpt::SculptBrush;
use rooter_core::{Command, Editor, ObjectKind, Scene, file, help, io};
use rooter_render::{Frame, Renderer, Shading, Target};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const BACKUP_EVERY: Duration = Duration::from_secs(120);

/// What to do once unsaved changes are dealt with.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum After {
    New,
    Open(Option<PathBuf>),
    Quit,
}

pub(crate) struct Message {
    pub text: String,
    pub error: bool,
    pub since: Instant,
}

/// How many passes a picture gets: as many as fit between two pictures of the screen.
pub(crate) struct Pace {
    passes: u32,
    /// Pictures to wait before it tries more.
    wait: u32,
    last: Option<Instant>,
}

impl Default for Pace {
    fn default() -> Self {
        Self { passes: 1, wait: 6, last: None }
    }
}

impl Pace {
    /// For the picture that comes now, with `most` at most.
    pub fn next(&mut self, most: u32) -> u32 {
        let now = Instant::now();
        let took = self.last.replace(now).map_or(1.0, |t| (now - t).as_secs_f32());
        // A long time only says that nothing had to be drawn.
        if took < 0.2 {
            if took > 0.024 && self.passes > 1 {
                (self.passes, self.wait) = (self.passes - 1, 90);
            } else if took < 0.019 {
                self.wait = self.wait.saturating_sub(1);
                if self.wait == 0 && self.passes < 6 {
                    (self.passes, self.wait) = (self.passes + 1, 20);
                }
            }
        }
        self.passes.min(most)
    }
}

pub(crate) struct SculptStroke {
    pub object: String,
    pub brush: SculptBrush,
    pub strength: f32,
    pub grab_anchor: glam::Vec3,
    pub points: Vec<[f32; 3]>,
}

pub(crate) struct SculptState {
    pub brush: SculptBrush,
    pub radius: f32,
    pub strength: f32,
    pub invert: bool,
    pub symmetry_x: bool,
    pub front_faces_only: bool,
    pub detail_size: f32,
    pub stroke: Option<SculptStroke>,
}

impl Default for SculptState {
    fn default() -> Self {
        Self {
            brush: SculptBrush::Draw,
            radius: 0.25,
            strength: 0.45,
            invert: false,
            symmetry_x: true,
            front_faces_only: true,
            detail_size: 0.0,
            stroke: None,
        }
    }
}

pub struct App {
    pub editor: Editor,
    pub eye: Eye,
    /// The handles shown at the selection: move, rotate or scale. None: only selecting.
    pub tool: Option<Op>,
    /// A change that follows the mouse.
    pub drag: Option<Drag>,
    /// Choosing where a loop cut goes, with this many cuts.
    pub loop_cuts: Option<u32>,
    pub(crate) sculpt: SculptState,
    pub(crate) pivot: Pivot,
    pub(crate) renderer: Renderer,
    pub(crate) window: Target,
    agent: Target,
    pub(crate) gpu: egui_wgpu::RenderState,
    pub(crate) texture: Option<egui::TextureId>,
    /// What the texture shows: nothing is drawn again unless this changes.
    pub(crate) drawn: Option<(Frame, u64)>,
    /// How often the scene was drawn, for tests.
    pub renders: u64,
    pub(crate) pace: Pace,
    /// The view has no perspective because it looks along an axis; it comes back when turned.
    pub(crate) flat: bool,
    pub(crate) box_from: Option<Vec2>,
    /// A press ended a drag; the release that follows is not a click.
    pub(crate) deaf: bool,
    pub(crate) mouse: Option<Vec2>,
    pub(crate) view_size: Vec2,
    /// Where the view of the scene is in the window.
    pub view_rect: egui::Rect,
    pub(crate) message: Option<Message>,
    /// A setting being dragged: previewed, and made one step when the button is let go.
    pub(crate) live: Option<Vec<Command>>,
    pub(crate) menu: Option<(Menu, egui::Pos2)>,
    pub(crate) rename: Option<(u32, String)>,
    pub(crate) show_side: bool,
    pub(crate) show_tools: bool,
    pub(crate) show_time: bool,
    pub(crate) play: Option<Play>,
    /// It starts as soon as an agent's work has been shown.
    pub(crate) play_soon: bool,
    pub(crate) key_drag: Option<KeyDrag>,
    pub(crate) adjust_open: bool,
    show_keys: bool,
    show_agents: bool,
    search: Option<String>,
    ask: Option<After>,
    quitting: bool,
    pub(crate) stats: (u64, String),
    title: String,
    pub(crate) bridge: Option<Bridge>,
    /// The pointer of an agent and what it does.
    pub show: Show,
    /// The view on its way to where an agent wants it.
    pub(crate) glide: Option<Glide>,
    /// Whether an agent's commands are shown one after the other.
    pub(crate) watch: bool,
    focused: bool,
    /// Where settings and the backup go; `None` in tests.
    home: Option<PathBuf>,
    recent: Vec<PathBuf>,
    backup: (u64, Instant),
    /// A backup that a session left which didn't end well.
    lost: Option<PathBuf>,
}

impl App {
    /// # Panics
    /// Without wgpu, which `main` asks for.
    #[must_use]
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        let gpu = cc.wgpu_render_state.clone().expect("eframe runs on wgpu");
        Self {
            editor: Editor::new(Scene::starter()),
            eye: Eye::default(),
            tool: Some(Op::Move),
            drag: None,
            loop_cuts: None,
            sculpt: SculptState::default(),
            pivot: Pivot::Center,
            renderer: Renderer::new(&gpu.device, &gpu.queue),
            window: Target::default(),
            agent: Target::default(),
            gpu,
            texture: None,
            drawn: None,
            renders: 0,
            pace: Pace::default(),
            flat: false,
            box_from: None,
            deaf: false,
            mouse: None,
            view_size: Vec2::new(1000.0, 700.0),
            view_rect: egui::Rect::ZERO,
            message: None,
            live: None,
            menu: None,
            rename: None,
            show_side: true,
            show_tools: true,
            show_time: true,
            play: None,
            play_soon: false,
            key_drag: None,
            adjust_open: true,
            show_keys: false,
            show_agents: false,
            search: None,
            ask: None,
            quitting: false,
            stats: (0, String::new()),
            title: String::new(),
            bridge: None,
            show: Show::default(),
            glide: None,
            watch: true,
            focused: false,
            home: None,
            recent: Vec::new(),
            backup: (1, Instant::now()),
            lost: None,
        }
    }

    /// Makes it a real session: settings are kept, backups made, and agents let in.
    pub fn settle(&mut self, ctx: &Context, home: PathBuf) {
        let _ = std::fs::create_dir_all(&home);
        if let Ok(text) = std::fs::read_to_string(home.join("settings.json"))
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
        {
            self.recent = v["recent"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(PathBuf::from)).collect();
            self.watch = v["watch_agents"].as_bool().unwrap_or(true);
        }
        // The backup belongs to the first window; agents reach the one last worked in.
        let first = !crate::bridge::is_running(&home);
        let wake = ctx.clone();
        match Bridge::start(move || wake.request_repaint(), &home) {
            Ok(b) => self.bridge = Some(b),
            Err(e) => self.fail(format!("agents can't connect: {e}")),
        }
        if first {
            let backup = home.join("backup.rooter");
            self.lost = backup.exists().then_some(backup);
            self.home = Some(home);
        }
    }

    pub fn open_path(&mut self, path: &Path) {
        self.play = None;
        match host::open(&mut self.editor, path) {
            Ok(()) => {
                self.eye.camera = None;
                self.remember(path);
                self.frame(false);
            }
            Err(e) => self.fail(e),
        }
    }

    fn remember(&mut self, path: &Path) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_owned());
        self.recent.truncate(8);
        self.keep_settings();
    }

    fn keep_settings(&self) {
        if let Some(home) = &self.home {
            let v = serde_json::json!({
                "recent": self.recent.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
                "watch_agents": self.watch,
            });
            let _ = file::write_whole(&home.join("settings.json"), v.to_string().as_bytes(), false);
        }
    }

    /// Whether the picture of the scene is as good as it gets, so that nothing has to be drawn.
    #[must_use]
    pub fn is_calm(&self) -> bool {
        !self.window.can_refine() && self.glide.is_none() && !self.show.playing() && self.play.is_none()
    }

    /// How many agents are connected.
    #[must_use]
    pub fn bridge_agents(&self) -> usize {
        self.bridge.as_ref().map_or(0, Bridge::agents)
    }

    // ---- Saying things

    pub(crate) fn say(&mut self, text: impl Into<String>) {
        self.message = Some(Message { text: text.into(), error: false, since: Instant::now() });
    }

    pub(crate) fn fail(&mut self, text: impl Into<String>) {
        self.message = Some(Message { text: text.into(), error: true, since: Instant::now() });
    }

    /// The last thing said, if it went wrong.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.message.as_ref().filter(|m| m.error).map(|m| m.text.as_str())
    }

    // ---- Changing the scene

    pub fn run(&mut self, c: impl Into<Command>) {
        self.run_all(&[c.into()]);
    }

    pub(crate) fn run_all(&mut self, list: &[Command]) {
        self.live = None;
        match self.editor.run_all(list) {
            Ok(said) => {
                let mut said = said;
                // The counts that agents get are in the corner of the window all the time.
                said.retain(|_| list.iter().all(|c| matches!(c, Command::Scene(_))));
                match list.iter().rfind(|c| !c.only_selects()) {
                    None => self.message = None,
                    Some(c) if said.is_empty() => self.say(c.label()),
                    Some(_) => self.say(capital(&said.join("; "))),
                }
            }
            Err((_, e)) => self.fail(e),
        }
    }

    /// A setting changed by a widget. While the mouse is down it is only shown; the step is made when
    /// it is let go, so that dragging a number is one step to undo and not a hundred.
    pub(crate) fn change(&mut self, ui: &Ui, c: impl Into<Command>) {
        let list = vec![c.into()];
        if ui.input(|i| i.pointer.any_down()) {
            match self.editor.preview(&list) {
                Ok(()) => self.live = Some(list),
                Err(e) => self.fail(e),
            }
        } else {
            self.run_all(&list);
        }
    }

    pub(crate) fn editing(&self) -> bool {
        self.editor.scene().mode == Mode::Edit
    }

    pub(crate) fn sculpting(&self) -> bool {
        self.editor.scene().mode == Mode::Sculpt
    }

    fn has_selection(&self) -> bool {
        let scene = self.editor.scene();
        match scene.editing() {
            Some(o) => o.mesh().is_some_and(|m| !rooter_core::mesh::Selection::of(m).is_empty()),
            None => scene.objects.iter().any(|o| o.selected),
        }
    }

    // ---- Actions

    pub fn perform(&mut self, ctx: &Context, what: Do) {
        if self.drag.is_some() {
            return;
        }
        let edit = self.editing();
        self.loop_cuts = None;
        match what {
            Do::Run(json) => match serde_json::from_str(json).map_err(|e| e.to_string()).and_then(|v| Command::from_json(&v)) {
                Ok(c) => self.run(c),
                Err(e) => self.fail(e),
            },
            Do::New => self.guard(ctx, After::New),
            Do::Open => self.guard(ctx, After::Open(None)),
            Do::Save => {
                self.save(false);
            }
            Do::SaveAs => {
                self.save(true);
            }
            Do::Import => {
                let dialog = rfd::FileDialog::new().add_filter("3D models", &io::IMPORTS);
                if let Some(p) = dialog.pick_file() {
                    self.import(&p);
                }
            }
            Do::Export | Do::ExportSelected => self.export(what == Do::ExportSelected),
            Do::Undo => match self.editor.undo() {
                Some(s) => self.say(format!("Undone: {s}")),
                None => self.say("Nothing to undo"),
            },
            Do::Redo => match self.editor.redo() {
                Some(s) => self.say(format!("Done again: {s}")),
                None => self.say("Nothing to redo"),
            },
            Do::Start(op) => self.start(op),
            Do::LoopCut => {
                if edit {
                    self.loop_cuts = Some(1);
                } else {
                    self.fail("Loop cuts are made in edit mode: press Tab first");
                }
            }
            Do::ToggleEdit => {
                let mode = if edit { Mode::Object } else { Mode::Edit };
                self.run(SceneOp::SetMode { mode, object: None });
            }
            Do::ToggleSculpt => {
                let mode = if self.sculpting() { Mode::Object } else { Mode::Sculpt };
                self.run(SceneOp::SetMode { mode, object: None });
            }
            Do::Menu(m) => {
                let at = ctx.input(|i| i.pointer.latest_pos()).unwrap_or_else(|| ctx.content_rect().center());
                self.menu = Some((m, at));
            }
            Do::Rename => {
                if let Some(o) = self.editor.scene().active() {
                    self.rename = Some((o.id, o.name.clone()));
                    self.show_side = true;
                }
            }
            Do::Parent => self.with_active(|parent, others| SceneOp::SetParent { objects: Some(others), parent: Some(parent) }),
            Do::Boolean(kind) => self.boolean(kind),
            Do::Linked => self.run(Command::Mesh {
                object: None,
                on: Some(Query { linked: true, ..Default::default() }),
                op: MeshOp::SelectElements { action: Action::Add },
            }),
            Do::LinkedAtMouse => self.select_linked(),
            Do::View(name) => self.look_from(name),
            Do::ToggleOrtho => {
                self.leave_camera();
                self.eye.view.ortho = !self.eye.view.ortho;
                self.flat = false;
            }
            Do::Camera => {
                let scene = self.editor.scene();
                let camera = |o: &&std::sync::Arc<rooter_core::Object>| matches!(o.kind, ObjectKind::Camera { .. });
                let name = scene.active().filter(camera).or_else(|| scene.objects.iter().find(camera)).map(|o| o.name.clone());
                match (&self.eye.camera, name) {
                    (Some(_), _) => self.eye.camera = None,
                    (None, Some(n)) => self.eye.camera = Some(n),
                    (None, None) => self.fail("There is no camera; add one from the Add menu"),
                }
            }
            Do::CameraHere => self.camera_here(),
            Do::FrameSelected => self.frame(true),
            Do::FrameAll => self.frame(false),
            Do::NextShading => {
                self.eye.shading = match self.eye.shading {
                    Shading::Solid => Shading::Rendered,
                    Shading::Rendered => Shading::PathTraced,
                    Shading::PathTraced => Shading::Wire,
                    Shading::Wire => Shading::Solid,
                }
            }
            Do::ToggleWires => self.eye.wires = !self.eye.wires,
            Do::ToggleGrid => self.eye.grid = !self.eye.grid,
            Do::ToggleHelpers => self.eye.helpers = !self.eye.helpers,
            Do::ToggleSide => self.show_side = !self.show_side,
            Do::ToggleTools => self.show_tools = !self.show_tools,
            Do::ToggleTime => self.show_time = !self.show_time,
            Do::Play => self.toggle_play(ctx.input(|i| i.time)),
            Do::ToStart => self.go_to_frame(self.editor.scene().clock.start),
            Do::Step(n) => self.go_to_frame(self.editor.scene().clock.frame + n as f32),
            Do::KeyBefore => self.go_to_key(false),
            Do::KeyAfter => self.go_to_key(true),
            Do::InsertKey => self.insert_key(),
            Do::DeleteKey => self.delete_key(),
            Do::Keys => self.show_keys = !self.show_keys,
            Do::Search => self.search = Some(String::new()),
            Do::Agents => self.show_agents = !self.show_agents,
        }
    }

    fn with_active(&mut self, make: impl FnOnce(String, Vec<String>) -> SceneOp) {
        let scene = self.editor.scene();
        let active = scene.active().filter(|o| o.selected).cloned();
        let others: Vec<String> =
            scene.objects.iter().filter(|o| o.selected && Some(o.id) != scene.active).map(|o| o.name.clone()).collect();
        match active {
            Some(a) if !others.is_empty() => self.run(make(a.name.clone(), others)),
            _ => self.fail("Select two or more objects; the one selected last is the active one"),
        }
    }

    fn boolean(&mut self, kind: &str) {
        let scene = self.editor.scene();
        let active = scene.active().filter(|o| o.selected && o.mesh().is_some()).map(|o| o.name.clone());
        let tools: Vec<String> = scene
            .objects
            .iter()
            .filter(|o| o.selected && Some(o.id) != scene.active && o.mesh().is_some())
            .map(|o| o.name.clone())
            .collect();
        let (Some(object), false) = (active, tools.is_empty()) else {
            self.fail("Select the tool objects first and then, with Shift, the object they work on");
            return;
        };
        let operation = match kind {
            "union" => rooter_core::modifier::BoolOp::Union,
            "intersect" => rooter_core::modifier::BoolOp::Intersect,
            _ => rooter_core::modifier::BoolOp::Difference,
        };
        let list: Vec<Command> = tools
            .into_iter()
            .map(|tool| SceneOp::Boolean { object: object.clone(), tool, operation, keep_tool: false }.into())
            .collect();
        self.run_all(&list);
    }

    fn start(&mut self, op: Op) {
        if !self.editing() && matches!(op, Op::Extrude | Op::Inset | Op::Bevel) {
            self.fail("This works on the faces and edges of a mesh: press Tab to edit it first");
        } else if !self.has_selection() {
            self.fail("Nothing is selected");
        } else {
            let at = self.mouse.unwrap_or(self.view_size / 2.0);
            self.begin(op, at, Lock::Free, false);
        }
    }

    fn camera_here(&mut self) {
        let view = self.eye.view;
        let scene = self.editor.scene();
        let camera = scene.objects.iter().find(|o| matches!(o.kind, ObjectKind::Camera { .. })).map(|o| o.name.clone());
        let location = view.eye().to_array();
        let rotation = rooter_core::scene::quat_euler(view.rotation()).to_array();
        match camera {
            Some(object) => {
                self.run_all(&[
                    SceneOp::SetTransform {
                        object: object.clone(),
                        location: Some(location),
                        rotation: Some(rotation),
                        scale: None,
                        dimensions: None,
                    }
                    .into(),
                    SceneOp::SetCamera { object: object.clone(), fov: Some(view.fov), look_at: None }.into(),
                ]);
                self.eye.camera = Some(object);
            }
            None => {
                let name = Some("Camera".to_owned());
                self.run(SceneOp::AddCamera { name, location, rotation, look_at: None, fov: Some(view.fov) });
                self.eye.camera = self.editor.scene().active().map(|o| o.name.clone());
            }
        }
    }

    // ---- Files

    fn guard(&mut self, ctx: &Context, after: After) {
        if self.editor.is_modified() { self.ask = Some(after) } else { self.go_on(ctx, after) }
    }

    fn go_on(&mut self, ctx: &Context, after: After) {
        match after {
            After::New => {
                self.play = None;
                self.editor.reset(Scene::starter(), None);
                self.eye = Eye { size: self.eye.size, scale: self.eye.scale, ..Default::default() };
                self.message = None;
            }
            After::Open(path) => {
                let path = path.or_else(|| rfd::FileDialog::new().add_filter("Rooter", &[file::EXTENSION]).pick_file());
                if let Some(p) = path {
                    self.open_path(&p);
                }
            }
            After::Quit => {
                self.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    /// Whether the scene is saved now.
    fn save(&mut self, elsewhere: bool) -> bool {
        let known = self.editor.path.clone().filter(|_| !elsewhere);
        let path = known.or_else(|| {
            let name = self.editor.path.as_deref().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
            rfd::FileDialog::new()
                .add_filter("Rooter", &[file::EXTENSION])
                .set_file_name(name.unwrap_or_else(|| format!("untitled.{}", file::EXTENSION)))
                .save_file()
        });
        let Some(path) = path else { return false };
        match host::save(&mut self.editor, &path) {
            Ok(said) => {
                self.remember(&path);
                self.say(said);
                true
            }
            Err(e) => {
                self.fail(e);
                false
            }
        }
    }

    pub fn import(&mut self, path: &Path) {
        match host::import(&mut self.editor, path) {
            Ok(said) => {
                self.say(said);
                self.frame(true);
            }
            Err(e) => self.fail(e),
        }
    }

    fn export(&mut self, only_selected: bool) {
        let mut dialog = rfd::FileDialog::new();
        for (name, ext) in [("glTF binary", "glb"), ("Wavefront OBJ", "obj"), ("STL for 3D printing", "stl")] {
            dialog = dialog.add_filter(name, &[ext]);
        }
        let name = self.editor.path.as_deref().and_then(Path::file_stem).map_or("model".into(), |n| n.to_string_lossy());
        if let Some(p) = dialog.set_file_name(format!("{name}.glb")).save_file() {
            match io::export(self.editor.scene(), &p, only_selected) {
                Ok(said) => self.say(said),
                Err(e) => self.fail(e),
            }
        }
    }

    fn dropped_files(&mut self, ctx: &Context) {
        let files: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_owned()).collect());
        for f in files {
            if f.extension().is_some_and(|e| e.eq_ignore_ascii_case(file::EXTENSION)) {
                self.guard(ctx, After::Open(Some(f)));
            } else {
                self.import(&f);
            }
        }
    }

    /// Writes a copy now and then, on another thread, so that a power cut costs two minutes at most.
    fn keep_backup(&mut self, ctx: &Context) {
        let Some(home) = &self.home else { return };
        let (version, last) = self.backup;
        if self.editor.version == version || !self.editor.is_modified() {
            return;
        }
        if let Some(rest) = BACKUP_EVERY.checked_sub(last.elapsed()) {
            ctx.request_repaint_after(rest);
        } else if self.drag.is_none() {
            let (scene, path) = (self.editor.scene().clone(), home.join("backup.rooter"));
            std::thread::spawn(move || {
                if let Ok(bytes) = file::to_bytes(&scene) {
                    let _ = file::write_whole(&path, &bytes, false);
                }
            });
            self.backup = (self.editor.version, Instant::now());
        }
    }

    // ---- Agents

    /// Answers what agents asked for since the last time.
    fn answer_agents(&mut self, ctx: &Context) {
        let focused = ctx.input(|i| i.viewport().focused == Some(true));
        if focused && !self.focused && let Some(b) = &self.bridge {
            let _ = b.claim();
        }
        self.focused = focused;
        while let Some(call) = self.bridge.as_ref().and_then(Bridge::next) {
            // A drag that is under way isn't part of the scene yet.
            let dragged = self.drag.is_some() || self.live.is_some();
            self.editor.end_live();
            let was = self.editor.version;
            let before = self.editor.scene().clone();
            // An agent reckons with the view as it will be.
            let (shown, camera) = (self.eye.view, self.eye.camera.clone());
            let glide = self.glide.take();
            if let Some(g) = &glide {
                self.eye.view = g.to;
            }
            let mut host = Host {
                editor: &mut self.editor,
                renderer: &mut self.renderer,
                target: &mut self.agent,
                eye: &mut self.eye,
                film: Vec::new(),
            };
            let result = host.call(&call.tool, &call.args);
            let film = std::mem::take(&mut host.film);
            let changed = self.editor.version != was;
            let now = ctx.input(|i| i.time);
            if self.watch && self.eye.view != shown && camera.is_none() && self.eye.camera.is_none() {
                let same = glide.filter(|g| g.to == self.eye.view);
                self.glide = same.or_else(|| Some(Glide::new(shown, self.eye.view, now)));
                self.eye.view = shown;
            }
            if let Some(on) = self.eye.play.take() {
                self.play = None;
                self.play_soon = on;
                ctx.request_repaint();
            }
            let action = call.args["action"].as_str().unwrap_or_default();
            let caption = match (call.tool.as_str(), action) {
                ("look", _) => "Looking",
                ("inspect", _) => "Reading the scene",
                ("library", _) => "Searching asset library",
                ("help", _) => "Reading the help",
                ("history", "undo") => "Undo",
                ("history", "redo") => "Redo",
                ("file", "save" | "export") => "Saving",
                ("file", _) => "Opening",
                _ => "Thinking",
            };
            if self.watch && !film.is_empty() {
                self.show.play(&call.who, before, film, now);
            } else {
                if changed {
                    self.show.stop();
                }
                self.show.note(&call.who, caption, now);
            }
            if !changed && dragged {
                // It only looked, so the drag goes on.
                self.show_drag();
                if let Some(list) = &self.live {
                    let _ = self.editor.preview(list);
                }
            }
            if changed {
                // What was being dragged belonged to the scene as it was.
                self.drag = None;
                self.live = None;
                let last = self.editor.steps().next_back().unwrap_or("a change").to_owned();
                self.say(format!("Agent: {last}"));
            }
            call.answer(result);
        }
    }

    // ---- Keys

    fn keys(&mut self, ctx: &Context) {
        let events = ctx.input(|i| i.events.clone());
        for e in events {
            match e {
                egui::Event::Key { key, pressed: true, modifiers, repeat, .. } => self.key(ctx, key, modifiers, repeat),
                egui::Event::Text(t) => {
                    if let Some(d) = &mut self.drag {
                        t.chars().for_each(|c| d.type_char(c));
                    }
                }
                _ => {}
            }
        }
    }

    fn key(&mut self, ctx: &Context, key: Key, m: Modifiers, repeat: bool) {
        if self.drag.is_some() {
            self.drag_key(key, m);
            return;
        }
        if key == Key::Escape {
            self.loop_cuts = None;
            self.box_from = None;
            if self.sculpt.stroke.take().is_some() {
                self.editor.end_live();
            }
            return;
        }
        if self.sculpting() {
            match key {
                Key::OpenBracket => {
                    self.sculpt.radius = (self.sculpt.radius * 0.85).clamp(0.01, 5.0);
                    self.say(format!("Brush radius: {:.3}", self.sculpt.radius));
                    return;
                }
                Key::CloseBracket => {
                    self.sculpt.radius = (self.sculpt.radius * 1.18).clamp(0.01, 5.0);
                    self.say(format!("Brush radius: {:.3}", self.sculpt.radius));
                    return;
                }
                Key::X if !m.any() => {
                    self.sculpt.symmetry_x = !self.sculpt.symmetry_x;
                    self.say(if self.sculpt.symmetry_x { "Sculpt symmetry X: ON" } else { "Sculpt symmetry X: OFF" });
                    return;
                }
                Key::M if m.alt => {
                    self.run(MeshOp::ClearSculptMask {});
                    return;
                }
                _ => {}
            }
        }
        let edit = self.editing();
        let digit = [Key::Num1, Key::Num2, Key::Num3].iter().position(|&k| k == key);
        if let Some(i) = digit
            && edit
            && !m.any()
            && !crate::numpad::last()
        {
            let mode = [SelectMode::Vertex, SelectMode::Edge, SelectMode::Face][i];
            self.run(SceneOp::SetSelectMode { mode });
            return;
        }
        let turn = match key {
            Key::Num4 => Some((-15.0, 0.0)),
            Key::Num6 => Some((15.0, 0.0)),
            Key::Num8 => Some((0.0, 15.0)),
            Key::Num2 => Some((0.0, -15.0)),
            _ => None,
        };
        if let Some((a, b)) = turn.filter(|_| !m.any()) {
            self.orbit(a, b);
            return;
        }
        if let Some(what) = actions::by_key(m, key, edit)
            && (!repeat || matches!(what, Do::Undo | Do::Redo | Do::Step(_)))
        {
            self.perform(ctx, what);
        }
    }

    // ---- Menus

    /// A menu entry for an action.
    pub(crate) fn item(&mut self, ui: &mut Ui, what: Do) {
        let Some(a) = actions::entry(what, self.editing()) else { return };
        if ui.add(Button::new(a.label).shortcut_text(actions::key_text(a.keys))).on_hover_text(a.hint).clicked() {
            ui.close();
            self.perform(&ui.ctx().clone(), what);
        }
    }

    pub(crate) fn items(&mut self, ui: &mut Ui, list: &[Option<Do>]) {
        ui.set_min_width(190.0);
        for what in list {
            match what {
                Some(w) => self.item(ui, *w),
                None => {
                    ui.separator();
                }
            }
        }
    }

    fn menu_bar(&mut self, ui: &mut Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                self.items(ui, &[Some(Do::New), Some(Do::Open)]);
                let recent = self.recent.clone();
                ui.add_enabled_ui(!recent.is_empty(), |ui| {
                    ui.menu_button("Open recent", |ui| {
                        for p in recent {
                            let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                            if ui.button(name).on_hover_text(p.display().to_string()).clicked() {
                                ui.close();
                                self.guard(&ui.ctx().clone(), After::Open(Some(p)));
                            }
                        }
                    });
                });
                self.items(
                    ui,
                    &[
                        Some(Do::Save),
                        Some(Do::SaveAs),
                        None,
                        Some(Do::Import),
                        Some(Do::Export),
                        Some(Do::ExportSelected),
                    ],
                );
            });
            ui.menu_button("Edit", |ui| {
                self.items(ui, &[Some(Do::Undo), Some(Do::Redo), None, Some(Do::Search)]);
            });
            ui.menu_button("Add", |ui| self.add_menu(ui));
            if self.editing() {
                ui.menu_button("Select", |ui| self.actions_from(ui, "Select all", "Select sharp edges"));
                ui.menu_button("Mesh", |ui| {
                    ui.set_min_width(210.0);
                    egui::ScrollArea::vertical().max_height(620.0).show(ui, |ui| {
                        self.items(ui, &[Some(Do::Start(Op::Move)), Some(Do::Start(Op::Rotate)), Some(Do::Start(Op::Scale)), None]);
                        self.actions_from(ui, "Extrude", "Shade faces flat");
                    });
                });
            } else {
                ui.menu_button("Object", |ui| self.object_menu(ui));
            }
            ui.menu_button("Animation", |ui| self.actions_from(ui, "Play", "Key before"));
            ui.menu_button("View", |ui| self.actions_from(ui, "Front", "Toolbar"));
            ui.menu_button("Help", |ui| self.items(ui, &[Some(Do::Keys), Some(Do::Search), Some(Do::Agents)]));
            // In the same row: the bar takes all of its width.
            self.mode_buttons(ui);
        });
    }

    /// The entries of the table from one label to another.
    fn actions_from(&mut self, ui: &mut Ui, first: &str, last: &str) {
        ui.set_min_width(210.0);
        let edit = self.editing();
        let list: Vec<&actions::Action> = ACTIONS.iter().filter(|a| actions::fits(a, edit)).collect();
        let at = |label: &str| list.iter().position(|a| a.label == label);
        if let (Some(a), Some(b)) = (at(first), at(last)) {
            for x in &list[a..=b] {
                self.item(ui, x.what);
            }
        }
    }

    pub(crate) fn object_menu(&mut self, ui: &mut Ui) {
        const LIST: &[Option<Do>] = &[
            Some(Do::Start(Op::Move)),
            Some(Do::Start(Op::Rotate)),
            Some(Do::Start(Op::Scale)),
            Some(Do::Start(Op::Duplicate)),
            Some(Do::Rename),
            Some(Do::Run(r#"{"op":"delete"}"#)),
            None,
            Some(Do::Run(r#"{"op":"join"}"#)),
            Some(Do::Boolean("difference")),
            Some(Do::Boolean("union")),
            Some(Do::Boolean("intersect")),
            None,
            Some(Do::Run(r#"{"op":"drop_to"}"#)),
            Some(Do::Run(r#"{"op":"apply_transform","location":false}"#)),
            Some(Do::Run(r#"{"op":"set_origin","to":"center"}"#)),
            Some(Do::Run(r#"{"op":"set_origin","to":"bottom"}"#)),
            None,
            Some(Do::Run(r#"{"op":"shade","smooth":true}"#)),
            Some(Do::Run(r#"{"op":"shade","smooth":false}"#)),
            None,
            Some(Do::Parent),
            Some(Do::Run(r#"{"op":"set_parent"}"#)),
            Some(Do::Run(r#"{"op":"set_visible","visible":false}"#)),
        ];
        self.items(ui, LIST);
    }

    // ---- Windows over the rest

    fn dialogs(&mut self, ctx: &Context) {
        if let Some(after) = self.ask.clone() {
            let modal = egui::Modal::new(Id::unique("ask")).show(ctx, |ui| {
                ui.set_width(330.0);
                ui.heading("Save the changes?");
                ui.label("The scene has changes that are not in a file yet.");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(Button::new("Save").fill(theme::ACCENT.gamma_multiply(0.7))).clicked() {
                        self.ask = None;
                        if self.save(false) {
                            self.go_on(ctx, after.clone());
                        }
                    }
                    if ui.button("Don't save").clicked() {
                        self.ask = None;
                        self.go_on(ctx, after.clone());
                    }
                    if ui.button("Cancel").clicked() {
                        self.ask = None;
                    }
                });
            });
            if modal.should_close() {
                self.ask = None;
            }
        }
        if let Some(path) = self.lost.clone() {
            egui::Window::new("The last session ended without saving")
                .anchor(Align2::CENTER_TOP, vec2(0.0, 60.0))
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label("There is an automatic copy of the scene.");
                    ui.horizontal(|ui| {
                        if ui.button("Bring it back").clicked() {
                            match file::open(&path) {
                                Ok(scene) => {
                                    self.editor.replace("Recover", scene);
                                    self.frame(false);
                                }
                                Err(e) => self.fail(e),
                            }
                            self.lost = None;
                        }
                        if ui.button("Forget it").clicked() {
                            let _ = std::fs::remove_file(&path);
                            self.lost = None;
                        }
                    });
                });
        }
        if self.show_keys {
            let mut open = true;
            egui::Window::new("Keys and mouse").open(&mut open).default_size(vec2(560.0, 520.0)).show(ctx, keys_page);
            self.show_keys = open;
        }
        if self.show_agents {
            let mut open = true;
            egui::Window::new("Connect an AI agent").open(&mut open).resizable(false).show(ctx, |ui| {
                Self::agents_page(ui);
                ui.add_space(8.0);
                if ui.checkbox(&mut self.watch, "Show what an agent does step by step").changed() {
                    self.keep_settings();
                }
            });
            self.show_agents = open;
        }
        if self.search.is_some() {
            self.search_box(ctx);
        }
    }

    fn search_box(&mut self, ctx: &Context) {
        let edit = self.editing();
        let mut text = self.search.clone().unwrap_or_default();
        let mut chosen: Option<Found> = None;
        let modal = egui::Modal::new(Id::unique("search")).show(ctx, |ui| {
            ui.set_width(380.0);
            let field = ui.add(egui::TextEdit::singleline(&mut text).hint_text("What do you want to do?").desired_width(f32::INFINITY));
            field.request_focus();
            let found = search(&text, edit);
            let enter = ui.input(|i| i.key_pressed(Key::Enter));
            egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                for (i, (label, keys, hint, what)) in found.iter().enumerate() {
                    let b = Button::new(label).shortcut_text(keys).selected(i == 0).min_size(vec2(360.0, 0.0));
                    if ui.add(b).on_hover_text(hint).clicked() || (enter && i == 0) {
                        chosen = Some(*what);
                    }
                }
                if found.is_empty() {
                    ui.label(RichText::new("Nothing by that name").color(theme::WEAK));
                }
            });
        });
        self.search = (chosen.is_none() && !modal.should_close()).then_some(text);
        match chosen {
            Some(Found::Do(what)) => self.perform(ctx, what),
            Some(Found::Shape(s)) => self.add_shape(s),
            Some(Found::Modifier(m)) => self.add_modifier(m),
            None => {}
        }
    }

    fn set_title(&mut self, ctx: &Context) {
        let name = self.editor.path.as_deref().and_then(Path::file_stem).map_or("Untitled".into(), |n| n.to_string_lossy());
        let title = format!("{name}{} - Rooter", if self.editor.is_modified() { "*" } else { "" });
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }
}

/// Something the search can find.
#[derive(Clone, Copy)]
enum Found {
    Do(Do),
    Shape(Shape),
    Modifier(&'static str),
}

/// What fits all the words, with its keys and what it does. Names that begin with the text come first.
fn search(text: &str, edit: bool) -> Vec<(String, String, String, Found)> {
    let actions = ACTIONS.iter().filter(|a| actions::fits(a, edit) && a.what != Do::Search);
    let mut all: Vec<_> = actions
        .map(|a| (a.label.to_owned(), actions::key_text(a.keys), a.hint.to_owned(), Found::Do(a.what)))
        .collect();
    for (_, label, shape) in SHAPES {
        all.push((format!("Add {}", label.to_lowercase()), String::new(), "Adds a shape to the scene".into(), Found::Shape(shape)));
    }
    for (_, label, json) in HELPERS {
        all.push((format!("Add {}", label.to_lowercase()), String::new(), String::new(), Found::Do(Do::Run(json))));
    }
    for m in help::MODIFIERS.iter() {
        all.push((format!("{} modifier", help::title(&m.name)), String::new(), m.doc.clone(), Found::Modifier(&m.name)));
    }
    let text = text.to_lowercase();
    let words: Vec<&str> = text.split_whitespace().collect();
    all.retain(|(label, _, hint, _)| {
        let all = format!("{label} {hint}").to_lowercase();
        words.iter().all(|w| all.contains(w))
    });
    let begins = |label: &str| words.first().is_some_and(|w| label.to_lowercase().split(' ').any(|l| l.starts_with(w)));
    all.sort_by_key(|(label, ..)| !begins(label));
    all
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

fn keys_page(ui: &mut Ui) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.set_min_width(520.0);
        ui.label(RichText::new("Mouse").strong());
        egui::Grid::new("mouse").num_columns(2).spacing(vec2(24.0, 4.0)).show(ui, |ui| {
            for (k, v) in [
                ("Click", "Select. With Shift: more, or not this one"),
                ("Drag", "Select with a box. With Shift: more, with Ctrl: less"),
                ("Drag a handle", "Move, rotate or scale"),
                ("Middle or right drag, Alt + drag", "Turn around"),
                ("Shift + middle or right drag", "Move the view"),
                ("Wheel, or Ctrl + middle drag", "Closer and further"),
                ("Right click", "Menu"),
                ("Alt + click", "In edit mode: the whole edge loop"),
                ("Double click on a name", "Rename the object"),
            ] {
                ui.label(RichText::new(k).color(theme::ACCENT));
                ui.label(v);
                ui.end_row();
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new("While something follows the mouse").strong());
        egui::Grid::new("drag").num_columns(2).spacing(vec2(24.0, 4.0)).show(ui, |ui| {
            for (k, v) in [
                ("X, Y, Z", "Only along that axis. With Shift: all but that axis"),
                ("Numbers", "Exactly that much"),
                ("Ctrl", "In steps"),
                ("Shift", "Slower, for fine work"),
                ("Click or Enter", "Done"),
                ("Right click or Esc", "Back to how it was"),
            ] {
                ui.label(RichText::new(k).color(theme::ACCENT));
                ui.label(v);
                ui.end_row();
            }
        });
        for (title, on) in [
            ("Everywhere", actions::On::Any),
            ("Objects", actions::On::Object),
            ("Edit mode (1, 2, 3: vertices, edges, faces)", actions::On::Edit),
        ] {
            ui.add_space(8.0);
            ui.label(RichText::new(title).strong());
            egui::Grid::new(title).num_columns(3).spacing(vec2(24.0, 4.0)).show(ui, |ui| {
                for a in ACTIONS.iter().filter(|a| a.on == on && a.keys.is_some()) {
                    ui.label(RichText::new(actions::key_text(a.keys)).color(theme::ACCENT));
                    ui.label(a.label);
                    ui.label(RichText::new(a.hint).color(theme::WEAK));
                    ui.end_row();
                }
            });
        }
    });
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.answer_agents(ctx);
        self.keep_backup(ctx);
        self.set_title(ctx);
        if ctx.input(|i| i.viewport().close_requested()) && self.editor.is_modified() && !self.quitting {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.ask = Some(After::Quit);
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.dropped_files(&ctx);
        let free = self.ask.is_none() && self.search.is_none() && !ctx.text_edit_focused();
        if free && self.menu.is_none() && !egui::Popup::is_any_open(&ctx) {
            self.keys(&ctx);
        }
        // While something follows the mouse a click ends that and does nothing else.
        let busy = self.drag.is_some() || self.loop_cuts.is_some() || self.sculpt.stroke.is_some();
        let calm = |ui: &mut Ui| {
            if busy {
                ui.visuals_mut().disabled_alpha = 1.0;
                ui.disable();
            }
        };
        Panel::top("top").exact_size(34.0).show(ui, |ui| {
            calm(ui);
            ui.horizontal_centered(|ui| {
                self.menu_bar(ui);
            });
        });
        Panel::bottom("status").exact_size(25.0).show(ui, |ui| self.status(ui));
        if self.show_tools {
            Panel::left("tools").exact_size(64.0).resizable(false).show(ui, |ui| {
                calm(ui);
                self.tools(ui);
            });
        }
        if self.show_side {
            Panel::right("side").default_size(278.0).size_range(230.0..=460.0).show(ui, |ui| {
                calm(ui);
                self.side(ui);
            });
        }
        if self.show_time {
            Panel::bottom("time").exact_size(timeline::HEIGHT).show(ui, |ui| {
                calm(ui);
                self.timeline(ui);
            });
        }
        egui::CentralPanel::no_frame().show(ui, |ui| self.viewport(ui));
        self.dialogs(&ctx);
        if self.live.is_some() && !ctx.input(|i| i.pointer.any_down()) {
            let list = self.live.take().unwrap_or_default();
            self.editor.end_live();
            self.run_all(&list);
        }
        if let Some(m) = &self.message {
            let life = Duration::from_secs(if m.error { 9 } else { 6 });
            match life.checked_sub(m.since.elapsed()) {
                Some(left) => ctx.request_repaint_after(left),
                None => self.message = None,
            }
        }
    }

    fn on_exit(&mut self) {
        // It ended well, so there is nothing to bring back.
        if let Some(home) = &self.home
            && self.lost.is_none()
        {
            let _ = std::fs::remove_file(home.join("backup.rooter"));
        }
        self.bridge = None;
    }
}

impl Drop for App {
    /// A fault in the program must not cost the work done with it.
    fn drop(&mut self) {
        if std::thread::panicking()
            && let Some(home) = &self.home
            && self.editor.is_modified()
            && let Ok(bytes) = file::to_bytes(self.editor.scene())
        {
            let _ = file::write_whole(&home.join("backup.rooter"), &bytes, false);
        }
    }
}
