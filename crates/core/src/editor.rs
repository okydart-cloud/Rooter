//! The scene with its undo history. The only way in is a [`Command`].

use crate::anim;
use crate::command::Command;
use crate::exec;
use crate::guard::guarded;
use crate::modifier::{Evaluated, evaluate};
use crate::rig::ArmatureData;
use crate::scene::Scene;
use bmesh::MeshData;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

/// Undo keeps at most this many steps, and drops the oldest when their meshes take more than this.
const MAX_STEPS: usize = 128;
const MAX_BYTES: usize = 96 << 20;

#[derive(Clone, Debug)]
struct Step {
    label: String,
    /// The scene before it, and which contents that has.
    before: Scene,
    contents: u64,
    /// What to run again with other settings; only for a step of one command.
    command: Option<Command>,
    /// The version after it, when it was made by [`Editor::run_part`] and may be gone on with.
    open: Option<u64>,
}

/// An object's evaluated mesh and what it was made from.
#[derive(Clone, Debug)]
struct Cached {
    source: Vec<Source>,
    result: Evaluated,
}

#[derive(Clone, Debug)]
struct Source {
    mesh: Option<Arc<MeshData>>,
    armature: Option<Arc<ArmatureData>>,
    modifiers: Vec<crate::modifier::ModifierSpec>,
    shapes: BTreeMap<String, f32>,
    /// Only for stacks that look at other objects.
    world: Option<glam::Mat4>,
}

impl Source {
    fn same(&self, o: &Self) -> bool {
        let mesh = match (&self.mesh, &o.mesh) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        let arm = match (&self.armature, &o.armature) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        mesh && arm && self.modifiers == o.modifiers && self.shapes == o.shapes && self.world == o.world
    }
}

#[derive(Debug, Default)]
pub struct Editor {
    scene: Scene,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The scene when a drag began; its previews always start from here.
    live: Option<Scene>,
    cache: HashMap<u32, Cached>,
    pub path: Option<PathBuf>,
    /// Goes up with every change, so views know when to draw.
    pub version: u64,
    /// A number for what is worth saving in the scene. Selecting doesn't change it, and undoing brings
    /// the old one back.
    contents: u64,
    saved: u64,
}

impl Editor {
    #[must_use]
    pub fn new(scene: Scene) -> Self {
        Self { scene, version: 1, ..Default::default() }
    }

    #[must_use]
    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    #[must_use]
    pub fn is_modified(&self) -> bool {
        self.contents != self.saved
    }

    pub fn mark_saved(&mut self) {
        self.saved = self.contents;
    }

    /// Replaces everything, as opening a file does. There is no way back.
    pub fn reset(&mut self, scene: Scene, path: Option<PathBuf>) {
        let version = self.version + 1;
        *self = Self { scene, path, version, ..Default::default() };
    }

    /// Runs one command as one undo step.
    pub fn run(&mut self, command: &Command) -> Result<String, String> {
        if let Some(frame) = command.goes_to() {
            self.go_to(frame);
            return Ok(format!("at frame {frame}"));
        }
        self.end_live();
        let mut scene = self.scene.clone();
        let said = try_on(&mut scene, command)?;
        self.push(command.label(), scene, Some(command.clone()), !command.only_selects());
        Ok(said)
    }

    /// Runs several as one undo step: all of them, or, when one fails, none.
    pub fn run_all(&mut self, commands: &[Command]) -> Result<Vec<String>, (usize, String)> {
        self.end_live();
        let mut scene = self.scene.clone();
        let mut said = Vec::with_capacity(commands.len());
        for (i, c) in commands.iter().enumerate() {
            said.push(try_on(&mut scene, c).map_err(|e| (i, e))?);
        }
        match commands {
            [] => {}
            [one] => self.push(one.label(), scene, Some(one.clone()), !one.only_selects()),
            [first, ..] => {
                let changes = !commands.iter().all(Command::only_selects);
                self.push(format!("{} and {} more", first.label(), commands.len() - 1), scene, None, changes);
            }
        }
        Ok(said)
    }

    /// Like [`Self::run_all`], for a job in many parts: with `go_on` it becomes part of the last step, if
    /// that came from here too and nothing happened since. The whole job is then undone at once.
    pub fn run_part(&mut self, commands: &[Command], go_on: bool) -> Result<Vec<String>, (usize, String)> {
        let said = self.run_all(commands)?;
        let version = self.version;
        if let [.., old, new] = self.undo.as_mut_slice()
            && go_on
            && !commands.is_empty()
            && old.open == Some(version - 1)
        {
            new.before = old.before.clone();
            new.contents = old.contents;
            new.label.clone_from(&old.label);
            new.command = None;
            let at = self.undo.len() - 2;
            self.undo.remove(at);
        }
        if let (Some(step), false) = (self.undo.last_mut(), commands.is_empty()) {
            step.open = Some(version);
        }
        Ok(said)
    }

    /// Goes to another frame. That is no step to undo, just as looking from another side isn't.
    pub fn go_to(&mut self, frame: f32) {
        // A drag goes on while the time does.
        if let Some(base) = &mut self.live {
            anim::go(base, frame);
        }
        anim::go(&mut self.scene, frame);
        self.version += 1;
    }

    /// A copy of the scene at another frame, to look at while this one stays where it is.
    #[must_use]
    pub fn at_frame(&self, frame: f32) -> Self {
        let mut scene = self.scene.clone();
        anim::go(&mut scene, frame);
        Self { scene, version: self.version, cache: self.cache.clone(), ..Default::default() }
    }

    /// Takes another scene without a step, for one that is only shown.
    pub fn show(&mut self, scene: Scene) {
        self.scene = scene;
        self.version += 1;
    }

    /// Takes a scene made elsewhere (an import) as one undo step.
    pub fn replace(&mut self, label: &str, scene: Scene) {
        self.end_live();
        self.push(label.into(), scene, None, true);
    }

    fn push(&mut self, label: String, scene: Scene, command: Option<Command>, changes: bool) {
        let before = std::mem::replace(&mut self.scene, scene);
        self.undo.push(Step { label, before, contents: self.contents, command, open: None });
        self.redo.clear();
        self.trim();
        self.clean_cache();
        self.version += 1;
        if changes {
            // The version is never used twice, so neither is this.
            self.contents = self.version;
        }
    }

    fn trim(&mut self) {
        if self.undo.len() > MAX_STEPS {
            self.undo.remove(0);
        }
        let mut seen = std::collections::HashSet::new();
        let mut bytes = 0;
        let mut keep = 0;
        for step in self.undo.iter().rev() {
            for m in step.before.objects.iter().filter_map(|o| o.mesh()) {
                if seen.insert(Arc::as_ptr(m)) {
                    bytes += crate::mesh::bytes(m);
                }
            }
            if bytes > MAX_BYTES && keep > 0 {
                break;
            }
            keep += 1;
        }
        self.undo.drain(..self.undo.len() - keep);
    }

    /// Shows what commands would do without making a step. Each preview replaces the one before.
    pub fn preview(&mut self, commands: &[Command]) -> Result<(), String> {
        let base = self.live.get_or_insert_with(|| self.scene.clone());
        let mut scene = base.clone();
        for c in commands {
            try_on(&mut scene, c)?;
        }
        self.scene = scene;
        self.version += 1;
        Ok(())
    }

    /// Drops a preview.
    pub fn end_live(&mut self) {
        if let Some(scene) = self.live.take() {
            self.scene = scene;
            self.version += 1;
        }
    }

    pub fn undo(&mut self) -> Option<String> {
        self.end_live();
        let step = self.undo.pop()?;
        let after = std::mem::replace(&mut self.scene, step.before);
        let contents = std::mem::replace(&mut self.contents, step.contents);
        self.redo.push(Step { label: step.label.clone(), before: after, contents, command: step.command, open: None });
        self.version += 1;
        Some(step.label)
    }

    pub fn redo(&mut self) -> Option<String> {
        self.end_live();
        let step = self.redo.pop()?;
        let before = std::mem::replace(&mut self.scene, step.before);
        let contents = std::mem::replace(&mut self.contents, step.contents);
        self.undo.push(Step { label: step.label.clone(), before, contents, command: step.command, open: None });
        self.version += 1;
        Some(step.label)
    }

    /// The names of the steps that can be undone, the last one last.
    pub fn steps(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.undo.iter().map(|s| s.label.as_str())
    }

    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The last command, to be changed by [`Self::adjust_last`].
    #[must_use]
    pub fn last_command(&self) -> Option<&Command> {
        if self.live.is_some() {
            return None;
        }
        self.undo.last()?.command.as_ref()
    }

    /// Runs the last command again with other settings, in place of what it did.
    pub fn adjust_last(&mut self, command: &Command) -> Result<String, String> {
        let step = self.undo.last().ok_or("there is nothing to adjust")?;
        let mut scene = step.before.clone();
        let said = try_on(&mut scene, command)?;
        self.scene = scene;
        if let Some(step) = self.undo.last_mut() {
            step.command = Some(command.clone());
        }
        self.redo.clear();
        self.version += 1;
        self.contents = self.version;
        Ok(said)
    }

    /// An object's mesh after its modifiers. Kept until something it depends on changes.
    pub fn evaluated(&mut self, id: u32) -> Option<&Evaluated> {
        let source = sources(&self.scene, id)?;
        let fresh = self.cache.get(&id).is_some_and(|c| {
            c.source.len() == source.len() && c.source.iter().zip(&source).all(|(a, b)| a.same(b))
        });
        if !fresh {
            let result = evaluate(&self.scene, id, usize::MAX)?;
            self.cache.insert(id, Cached { source, result });
        }
        self.cache.get(&id).map(|c| &c.result)
    }

    /// Forgets meshes of objects that are gone.
    pub fn clean_cache(&mut self) {
        let scene = &self.scene;
        self.cache.retain(|id, _| scene.by_id(*id).is_some());
    }
}

/// Runs a command on a scene of one's own. After an error the scene has to be thrown away.
pub fn try_on(scene: &mut Scene, command: &Command) -> Result<String, String> {
    guarded(|| exec::run(scene, command))
}

/// Everything an object's evaluated mesh depends on.
fn sources(scene: &Scene, id: u32) -> Option<Vec<Source>> {
    let mut out = Vec::new();
    let mut queue = vec![id];
    let mut seen = vec![id];
    scene.by_id(id)?.mesh()?;
    while let Some(id) = queue.pop() {
        let Some(o) = scene.by_id(id) else { continue };
        let targets: Vec<u32> =
            o.modifiers.iter().filter_map(|m| m.kind.target()).filter_map(|n| scene.by_name(n)).map(|o| o.id).collect();
        let linked = !targets.is_empty() || seen.len() > 1;
        out.push(Source {
            mesh: o.mesh().cloned(),
            armature: o.armature().cloned(),
            modifiers: o.modifiers.clone(),
            shapes: o.shapes.clone(),
            world: linked.then(|| scene.world(o)),
        });
        for t in targets {
            if !seen.contains(&t) {
                seen.push(t);
                queue.push(t);
            }
        }
    }
    Some(out)
}
