//! The view of the scene: looking around, selecting, and changes that follow the mouse.

use crate::actions::{Do, Menu};
use crate::app::{App, SculptStroke};
use crate::drag::{Drag, Lock, Op};
use crate::{gizmo, host, icons, theme};
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, EventFilter, FontId, Id, Key, Modifiers, PointerButton, Pos2, Rect, Sense,
    Stroke, StrokeKind, Ui, pos2, vec2,
};
use glam::{Vec2, Vec3};
use rooter_core::camera::View;
use rooter_core::command::{MeshOp, SceneOp, Shape};
use rooter_core::edit::{Place, selection_center, selection_normal};
use rooter_core::mesh::{self, Selection, ix};
use rooter_core::pick::{ElementPicker, object_at, raycast};
use rooter_core::query::{Action, Query};
use rooter_core::scene::SelectMode;
use rooter_core::sculpt::SculptBrush;
use rooter_core::topo::Topo;
use rooter_core::{Command, ObjectKind};
use rooter_render::{Frame, Shading};

/// How near to a vertex or edge a click has to be, in points.
const REACH: f32 = 14.0;

fn action_of(m: Modifiers) -> Action {
    if m.shift || m.command { Action::Toggle } else { Action::Set }
}

fn indices(marks: &[bool]) -> Vec<u32> {
    marks.iter().enumerate().filter(|(_, m)| **m).map(|(i, _)| i as u32).collect()
}

fn local(rect: Rect, p: Pos2) -> Vec2 {
    Vec2::new(p.x - rect.left(), p.y - rect.top())
}

impl App {
    // ---- Looking

    /// From looking through a camera to looking freely from the same place.
    pub(crate) fn leave_camera(&mut self) {
        // Whoever turns the view by hand doesn't want it turned by others.
        self.glide = None;
        if self.eye.camera.is_none() {
            return;
        }
        let seen = self.eye.seen(self.editor.scene());
        self.eye.camera = None;
        let Some(world) = seen.through else { return };
        let (eye, back) = (world.w_axis.truncate(), seen.rotation() * Vec3::Z);
        let distance = eye.length().max(1.0);
        self.eye.view = View {
            target: eye - back * distance,
            distance,
            azimuth: back.x.atan2(-back.y).to_degrees(),
            elevation: back.z.clamp(-1.0, 1.0).asin().to_degrees(),
            ..View::default()
        };
        self.flat = false;
    }

    pub(crate) fn orbit(&mut self, azimuth: f32, elevation: f32) {
        self.leave_camera();
        if self.flat {
            self.eye.view.ortho = false;
            self.flat = false;
        }
        let v = &mut self.eye.view;
        v.azimuth = (v.azimuth + azimuth).rem_euclid(360.0);
        v.elevation = (v.elevation + elevation).clamp(-90.0, 90.0);
    }

    fn pan(&mut self, by: Vec2) {
        self.leave_camera();
        let v = &mut self.eye.view;
        let px = v.pixel_size(v.target, self.view_size.y);
        v.target += (v.up() * by.y - v.right() * by.x) * px;
    }

    fn zoom(&mut self, steps: f32) {
        self.leave_camera();
        let v = &mut self.eye.view;
        v.distance = (v.distance * 0.88f32.powf(steps)).clamp(0.01, 5000.0);
    }

    pub(crate) fn look_from(&mut self, name: &str) {
        let Some((azimuth, elevation)) = View::named(name) else { return };
        self.leave_camera();
        self.flat = self.flat || !self.eye.view.ortho;
        let v = &mut self.eye.view;
        (v.azimuth, v.elevation, v.ortho) = (azimuth, elevation, true);
    }

    /// Brings the selection, or everything, into view.
    pub(crate) fn frame(&mut self, selected: bool) {
        self.leave_camera();
        let scene = self.editor.scene().clone();
        let around = if let Some(o) = scene.editing().filter(|_| selected)
            && let Some(m) = o.mesh()
        {
            let sel = Selection::of(m);
            let world = scene.world(o);
            let points = m.positions.iter().zip(&sel.verts).filter(|(_, s)| **s || sel.is_empty());
            points.map(|(p, _)| world.transform_point3((*p).into())).fold(None, |a: Option<(Vec3, Vec3)>, p| {
                Some(a.map_or((p, p), |(lo, hi)| (lo.min(p), hi.max(p))))
            })
        } else {
            let mut ids: Vec<u32> = scene.objects.iter().filter(|o| o.selected && selected).map(|o| o.id).collect();
            if ids.is_empty() {
                ids = scene.objects.iter().filter(|o| scene.is_shown(o) && o.mesh().is_some()).map(|o| o.id).collect();
            }
            host::bounds(&mut self.editor, &ids)
        };
        let (lo, hi) = around.unwrap_or((Vec3::splat(-2.0), Vec3::splat(2.0)));
        // A single vertex has no size, but the view needs one.
        let least = Vec3::splat(((hi - lo).max_element() * 0.05).max(0.05));
        let (lo, hi) = (lo - least, hi + least);
        self.eye.view.frame(lo, hi, self.view_size.x / self.view_size.y);
        self.eye.view.distance *= 1.15;
    }

    // ---- What is selected

    /// Where handles sit and what turning and scaling goes around.
    pub(crate) fn selection_place(&self) -> Option<Vec3> {
        let scene = self.editor.scene();
        if let Some(o) = scene.editing() {
            let m = o.mesh()?;
            return selection_center(m, &Selection::of(m), scene.world(o));
        }
        // An object under another selected one moves along with it and doesn't count.
        let under = |o: &rooter_core::Object| {
            let mut at = o.parent.clone();
            for _ in 0..64 {
                let Some(p) = at.and_then(|n| scene.by_name(&n)) else { return false };
                if p.selected {
                    return true;
                }
                at = p.parent.clone();
            }
            false
        };
        let list: Vec<Vec3> =
            scene.objects.iter().filter(|o| o.selected && !under(o)).map(|o| scene.world(o).w_axis.truncate()).collect();
        (!list.is_empty()).then(|| list.iter().sum::<Vec3>() / list.len() as f32)
    }

    fn picker_solid(&self) -> bool {
        self.eye.shading != Shading::Wire
    }

    fn click(&mut self, at: Vec2, m: Modifiers) {
        let scene = self.editor.scene().clone();
        let view = self.eye.seen(&scene);
        let size = self.view_size;
        if let Some(o) = scene.editing() {
            let Some(mesh) = o.mesh() else { return };
            let picker = ElementPicker::new(mesh, scene.world(o), view, size, self.picker_solid());
            let on = if m.alt {
                picker.at(at, SelectMode::Edge, REACH).map(|e| loop_query(mesh, e, scene.select_mode))
            } else {
                picker.at(at, scene.select_mode, REACH).map(|i| match scene.select_mode {
                    SelectMode::Vertex => Query { vertices: vec![i as u32], ..Default::default() },
                    SelectMode::Edge => Query { edges: vec![i as u32], ..Default::default() },
                    SelectMode::Face => Query { faces: vec![i as u32], ..Default::default() },
                })
            };
            match on {
                Some(on) => {
                    let action = if m.alt && action_of(m) == Action::Toggle { Action::Add } else { action_of(m) };
                    self.run(Command::Mesh { object: None, on: Some(on), op: MeshOp::SelectElements { action } });
                }
                None if action_of(m) == Action::Set && !Selection::of(mesh).is_empty() => {
                    self.run(MeshOp::DeselectElements {});
                }
                None => {}
            }
            return;
        }
        let hit = object_at(&scene, &view, at, size, |o| self.editor.evaluated(o.id).map(|e| e.mesh.clone()));
        match hit.and_then(|id| scene.by_id(id)) {
            Some(o) => {
                // Clicking the only selected object again changes nothing.
                let alone = o.selected && scene.active == Some(o.id) && scene.selected().len() == 1;
                if !(alone && action_of(m) == Action::Set) {
                    self.run(SceneOp::Select { objects: Some(vec![o.name.clone()]), action: action_of(m) });
                }
            }
            None if action_of(m) == Action::Set && !scene.selected().is_empty() => self.run(SceneOp::SelectNone {}),
            None => {}
        }
    }

    fn box_select(&mut self, a: Vec2, b: Vec2, m: Modifiers) {
        let (lo, hi) = (a.min(b), a.max(b));
        let action = if m.command {
            Action::Remove
        } else if m.shift {
            Action::Add
        } else {
            Action::Set
        };
        let scene = self.editor.scene().clone();
        let view = self.eye.seen(&scene);
        let size = self.view_size;
        if let Some(o) = scene.editing() {
            let Some(mesh) = o.mesh() else { return };
            let found = ElementPicker::new(mesh, scene.world(o), view, size, self.picker_solid()).in_box(lo, hi, scene.select_mode);
            let on = match scene.select_mode {
                SelectMode::Vertex => Query { vertices: indices(&found.verts), ..Default::default() },
                SelectMode::Edge => Query { edges: indices(&found.edges), ..Default::default() },
                SelectMode::Face => Query { faces: indices(&found.faces), ..Default::default() },
            };
            if on != Query::default() {
                self.run(Command::Mesh { object: None, on: Some(on), op: MeshOp::SelectElements { action } });
            } else if action == Action::Set {
                self.run(MeshOp::DeselectElements {});
            }
            return;
        }
        let matrix = view.matrix(size.x / size.y);
        let mut names = Vec::new();
        for o in scene.objects.iter().filter(|o| scene.is_shown(o)) {
            let world = scene.world(o);
            let inside = |p: Vec3| {
                rooter_core::camera::project(matrix, p, size).is_some_and(|s| s.cmpge(lo).all() && s.cmple(hi).all())
            };
            // Touching an object is enough; of a large mesh some thousand vertices tell.
            let touched = match self.editor.evaluated(o.id) {
                Some(e) => {
                    let step = e.mesh.positions.len() / 4000 + 1;
                    e.mesh.positions.iter().step_by(step).any(|p| inside(world.transform_point3((*p).into())))
                }
                None => inside(world.w_axis.truncate()),
            };
            if touched {
                names.push(o.name.clone());
            }
        }
        if !names.is_empty() {
            self.run(SceneOp::Select { objects: Some(names), action });
        } else if action == Action::Set && !scene.selected().is_empty() {
            self.run(SceneOp::SelectNone {});
        }
    }

    pub(crate) fn select_linked(&mut self) {
        let scene = self.editor.scene().clone();
        let (Some(o), Some(at)) = (scene.editing(), self.mouse) else { return };
        let Some(mesh) = o.mesh() else { return };
        let picker = ElementPicker::new(mesh, scene.world(o), self.eye.seen(&scene), self.view_size, self.picker_solid());
        // The face under the mouse, or else the nearest vertex.
        let vertex = picker
            .at(at, SelectMode::Face, REACH)
            .and_then(|f| mesh.face(f).next())
            .map(|c| ix(mesh.corner_verts[c]))
            .or_else(|| picker.at(at, SelectMode::Vertex, 40.0));
        match vertex {
            Some(v) => {
                let on = Query { vertices: vec![v as u32], linked: true, ..Default::default() };
                self.run_all(&[
                    Command::Mesh { object: None, on: Some(on), op: MeshOp::SelectElements { action: Action::Add } },
                    SceneOp::SetSelectMode { mode: scene.select_mode }.into(),
                ]);
            }
            None => self.fail("There is nothing under the mouse"),
        }
    }

    // ---- Changes that follow the mouse

    pub(crate) fn begin(&mut self, op: Op, at: Vec2, lock: Lock, held: bool) {
        let Some(pivot) = self.selection_place() else { return };
        let scene = self.editor.scene();
        let mut d = Drag::new(op, scene.editing().is_some(), at, pivot);
        d.lock = lock;
        d.held = held;
        d.around = self.pivot;
        if op == Op::Bevel {
            d.steps = 3;
        }
        if let Some(o) = scene.editing()
            && let Some(m) = o.mesh()
        {
            let sel = Selection::of(m);
            if op == Op::Extrude && sel.faces.contains(&true) {
                d.normal = selection_normal(m, &sel, &Place { world: scene.world(o), mode: scene.select_mode });
            }
            if (op == Op::Inset && !sel.faces.contains(&true)) || (op == Op::Bevel && !sel.edges.contains(&true)) {
                let what = if op == Op::Inset { "faces" } else { "edges" };
                self.fail(format!("Select {what} first"));
                return;
            }
        }
        self.message = None;
        self.drag = Some(d);
    }

    pub(crate) fn drag_key(&mut self, key: Key, m: Modifiers) {
        let Some(d) = &mut self.drag else { return };
        match key {
            Key::Escape => self.end_drag(false),
            Key::Enter | Key::Space => self.end_drag(true),
            Key::X | Key::Y | Key::Z => {
                let axis = [Key::X, Key::Y, Key::Z].iter().position(|&k| k == key).unwrap_or(0);
                d.toggle(axis, m.shift);
            }
            Key::Backspace => {
                d.typed.pop();
            }
            Key::Plus | Key::Equals => d.steps = (d.steps + 1).min(64),
            // The same key again changes the kind: G, R, S are at hand.
            Key::G if d.op != Op::Move && matches!(d.op, Op::Rotate | Op::Scale) => self.switch(Op::Move),
            Key::R if matches!(d.op, Op::Move | Op::Scale) => self.switch(Op::Rotate),
            Key::S if matches!(d.op, Op::Move | Op::Rotate) => self.switch(Op::Scale),
            _ => {}
        }
    }

    fn switch(&mut self, op: Op) {
        let at = self.drag.as_ref().map_or(Vec2::ZERO, |d| d.at);
        self.editor.end_live();
        self.drag = None;
        self.begin(op, at, Lock::Free, false);
    }

    pub(crate) fn end_drag(&mut self, keep: bool) {
        let Some(d) = self.drag.take() else { return };
        let view = self.eye.seen(self.editor.scene());
        let c = d.command(&view, self.view_size).filter(|_| keep);
        self.editor.end_live();
        if let Some(c) = c {
            self.run(c);
        }
    }

    /// Shows what the drag would do now.
    pub(crate) fn show_drag(&mut self) {
        let Some(d) = &self.drag else { return };
        let view = self.eye.seen(self.editor.scene());
        match d.command(&view, self.view_size) {
            Some(c) => {
                if let Err(e) = self.editor.preview(&[c]) {
                    self.fail(e);
                }
            }
            None => self.editor.end_live(),
        }
    }

    /// The loops a cut would make here, as lines, and the edge it goes across.
    fn loop_at(&self, at: Vec2, cuts: u32) -> Option<(u32, [Vec3; 2], Vec<[Vec3; 2]>)> {
        let scene = self.editor.scene();
        let o = scene.editing()?;
        let m = o.mesh()?;
        let world = scene.world(o);
        let picker = ElementPicker::new(m, world, self.eye.seen(scene), self.view_size, self.picker_solid());
        let edge = picker.at(at, SelectMode::Edge, 60.0)?;
        let (ring, closed) = Topo::new(m).edge_ring(edge);
        if ring.len() < 2 {
            return None;
        }
        let co = |v: usize| world.transform_point3(m.positions[v].into());
        let mut lines = Vec::new();
        for c in 1..=cuts {
            let t = c as f32 / (cuts + 1) as f32;
            let points: Vec<Vec3> = ring.iter().map(|(_, [a, b])| co(*a).lerp(co(*b), t)).collect();
            lines.extend(points.windows(2).map(|w| [w[0], w[1]]));
            if closed {
                lines.push([points[points.len() - 1], points[0]]);
            }
        }
        Some((edge as u32, m.edges[edge].map(|v| co(ix(v))), lines))
    }

    // ---- The widget

    pub(crate) fn viewport(&mut self, ui: &mut Ui) {
        let (rect, resp) = ui.allocate_exact_size(ui.available_size().max(vec2(64.0, 64.0)), Sense::click_and_drag());
        // Keys belong to the view unless a text field has them.
        ui.memory_mut(|m| {
            if m.focused().is_none() {
                m.request_focus(resp.id);
            }
            if m.has_focus(resp.id) {
                let all = EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true };
                m.set_focus_lock_filter(resp.id, all);
            }
        });
        if resp.is_pointer_button_down_on() && !resp.has_focus() {
            resp.request_focus();
        }
        self.view_size = Vec2::new(rect.width(), rect.height());
        self.view_rect = rect;
        if let Some(g) = &self.glide {
            let (view, there) = g.at(ui.input(|i| i.time));
            self.eye.view = view;
            if there {
                self.glide = None;
            } else {
                ui.ctx().request_repaint();
            }
        }
        let scale = ui.pixels_per_point();
        self.eye.size = [rect.width(), rect.height()].map(|x| (x * scale).round().max(1.0) as u32);
        self.eye.scale = scale;
        let before = self.mouse;
        self.mouse = ui.input(|i| i.pointer.latest_pos()).map(|p| local(rect, p));
        let mods = ui.input(|i| i.modifiers);

        let ball = self.compass_place(rect);
        let on_ball = self.mouse.is_some_and(|m| m.distance(local(rect, ball)) < 48.0) && self.drag.is_none();
        let mut lines = Vec::new();
        let mut handles = Vec::new();
        let mut hot = None;
        self.navigate(ui, &resp, mods);
        if self.drag.is_some() {
            self.follow(ui, before, mods);
        } else if let Some(cuts) = self.loop_cuts {
            lines = self.choose_loop(ui, &resp, cuts);
        } else if self.sculpting() {
            self.sculpt_interact(ui, &resp, mods, on_ball);
        } else {
            let view = self.eye.seen(self.editor.scene());
            if let (Some(op), Some(p), false) = (self.tool, self.selection_place(), mods.alt) {
                handles = gizmo::handles(op, &view, self.view_size, p);
            }
            if resp.contains_pointer() && self.box_from.is_none() && !on_ball {
                hot = self.mouse.and_then(|m| gizmo::hit(&handles, m));
            }
            self.press(ui, &resp, rect, mods, &handles, on_ball);
        }
        if !ui.input(|i| i.pointer.any_down()) {
            self.deaf = false;
        }

        if let Some(d) = &self.drag {
            lines.extend(d.guides());
        }
        self.go_on_playing(ui);
        self.watch_agent(ui, rect);
        self.draw(ui, rect, scale, lines);
        if self.drag.is_none() && !self.show.playing() {
            gizmo::draw(&ui.painter_at(rect), rect.min, &handles, hot);
        }
        if hot.is_some() {
            ui.set_cursor_icon(CursorIcon::Grab);
        }
        self.overlays(ui, rect, ball);
        self.show.draw(&ui.painter_at(rect));
        self.pop_up_menu(ui, &resp);
    }

    /// Goes on with what an agent did, unless the person wants to do something.
    fn watch_agent(&mut self, ui: &Ui, rect: Rect) {
        let theirs = ui.input(|i| {
            i.pointer.primary_pressed() || i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))
        });
        if theirs {
            self.show.stop();
        }
        let view = self.eye.seen(self.editor.scene());
        let size = self.view_size;
        let now = ui.input(|i| i.time);
        match self.show.go(now, rect, |p| view.project(p, size).map(|v| rect.min + vec2(v.x, v.y))) {
            Some(0.0) => ui.ctx().request_repaint(),
            Some(wait) => ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(wait)),
            None => {}
        }
    }

    fn navigate(&mut self, ui: &Ui, resp: &egui::Response, m: Modifiers) {
        let by = resp.drag_delta();
        let by = Vec2::new(by.x, by.y);
        let middle = resp.dragged_by(PointerButton::Middle);
        let right = resp.dragged_by(PointerButton::Secondary) && self.drag.is_none();
        let alt = resp.dragged_by(PointerButton::Primary) && m.alt && self.drag.is_none() && self.box_from.is_none();
        if (middle || right || alt) && by != Vec2::ZERO {
            if m.shift {
                self.pan(by);
            } else if m.command {
                self.zoom(-by.y * 0.04);
            } else {
                self.orbit(-by.x * 0.4, by.y * 0.4);
            }
        }
        if !resp.contains_pointer() {
            return;
        }
        let mut steps = 0.0;
        ui.input(|i| {
            for e in &i.events {
                match e {
                    egui::Event::MouseWheel { unit, delta, .. } => {
                        steps += match unit {
                            egui::MouseWheelUnit::Point => delta.y / 50.0,
                            egui::MouseWheelUnit::Line => delta.y,
                            egui::MouseWheelUnit::Page => delta.y * 4.0,
                        };
                    }
                    egui::Event::Zoom(f) => steps += (f.ln() / 0.128) * 1.0,
                    _ => {}
                }
            }
        });
        if steps == 0.0 {
            return;
        }
        // During a bevel or a loop cut the wheel sets how many.
        let count = |n: u32| (n as f32 + steps.signum()).clamp(1.0, 64.0) as u32;
        if let Some(n) = &mut self.loop_cuts {
            *n = count(*n);
        } else if let Some(d) = self.drag.as_mut().filter(|d| matches!(d.op, Op::Bevel | Op::LoopCut)) {
            d.steps = count(d.steps);
        } else {
            self.zoom(steps);
        }
    }

    /// Moves the current drag with the mouse, and ends it.
    fn follow(&mut self, ui: &Ui, before: Option<Vec2>, m: Modifiers) {
        let view = self.eye.seen(self.editor.scene());
        let size = self.view_size;
        let Some(d) = &mut self.drag else { return };
        if let (Some(a), Some(b)) = (before, self.mouse)
            && a != b
        {
            d.go(d.at + (b - a) * if m.shift { 0.1 } else { 1.0 }, &view, size);
        }
        d.snap = m.command;
        let held = d.held;
        let (press, cancel, up) = ui.input(|i| {
            (i.pointer.primary_pressed(), i.pointer.secondary_pressed(), i.pointer.primary_released())
        });
        if cancel || ((press && !held) || (up && held)) {
            self.end_drag(!cancel);
            self.deaf = true;
        } else {
            self.show_drag();
        }
    }

    fn choose_loop(&mut self, ui: &Ui, resp: &egui::Response, cuts: u32) -> Vec<([f32; 3], [f32; 3], u32)> {
        if ui.input(|i| i.pointer.secondary_pressed()) {
            self.loop_cuts = None;
            self.deaf = true;
            return Vec::new();
        }
        let Some((edge, ends, lines)) = self.mouse.filter(|_| resp.contains_pointer()).and_then(|at| self.loop_at(at, cuts))
        else {
            return Vec::new();
        };
        if ui.input(|i| i.pointer.primary_pressed()) {
            self.loop_cuts = None;
            self.deaf = true;
            let at = self.mouse.unwrap_or_default();
            let mut d = Drag::new(Op::LoopCut, true, at, (ends[0] + ends[1]) / 2.0);
            d.steps = cuts;
            d.edge = (edge, ends);
            self.drag = Some(d);
            if cuts > 1 {
                // Several cuts are spread evenly; there is nothing to slide.
                self.end_drag(true);
            } else {
                self.show_drag();
            }
            return Vec::new();
        }
        lines.into_iter().map(|[a, b]| (a.to_array(), b.to_array(), 6)).collect()
    }

    /// Clicks, boxes and handles.
    fn press(&mut self, ui: &Ui, resp: &egui::Response, rect: Rect, m: Modifiers, handles: &[gizmo::Handle], on_ball: bool) {
        if self.deaf {
            return;
        }
        let origin = ui.input(|i| i.pointer.press_origin()).map(|p| local(rect, p));
        if resp.drag_started_by(PointerButton::Primary)
            && !m.alt
            && !on_ball
            && let Some(at) = origin
        {
            match gizmo::hit(handles, at) {
                Some(i) => {
                    let (op, lock) = (handles[i].op, handles[i].lock);
                    self.begin(op, at, lock, true);
                    // The mouse has gone some way already before it counted as a drag.
                    let view = self.eye.seen(self.editor.scene());
                    if let (Some(d), Some(to)) = (&mut self.drag, self.mouse) {
                        d.go(to, &view, self.view_size);
                    }
                    self.show_drag();
                    return;
                }
                None => self.box_from = Some(at),
            }
        }
        if let (Some(a), Some(b)) = (self.box_from, self.mouse) {
            if resp.drag_stopped_by(PointerButton::Primary) {
                self.box_from = None;
                self.box_select(a, b, m);
            }
        } else if resp.clicked_by(PointerButton::Primary)
            // Not `clicked`: that is also true for Enter, which ends a movement.
            && !on_ball
            && let Some(at) = self.mouse
        {
            self.click(at, m);
        }
    }

    /// Raycasts the active mesh under the mouse for interactive 3D sculpting.
    fn sculpt_hit(&self, at: Vec2) -> Option<(String, Vec3, glam::Mat4)> {
        let scene = self.editor.scene();
        let o = scene.active()?;
        let m = o.mesh()?;
        let world = scene.world(o);
        let view = self.eye.seen(scene);
        let ray = view.ray(at, self.view_size);
        let h = raycast(m, world, ray)?;
        Some((o.name.clone(), ray.from + ray.dir * h.distance, world))
    }

    fn sculpt_command(&self, s: &SculptStroke) -> Command {
        Command::Mesh {
            object: Some(s.object.clone()),
            on: None,
            op: MeshOp::Sculpt {
                brush: s.brush,
                points: s.points.clone(),
                radius: self.sculpt.radius,
                strength: s.strength,
                symmetry_x: self.sculpt.symmetry_x,
                front_faces_only: self.sculpt.front_faces_only,
                stencil: None,
                detail_size: (self.sculpt.detail_size > 1e-4).then_some(self.sculpt.detail_size),
            },
        }
    }

    /// Live interactive mouse sculpting strokes: previews every move, commits one undo step on release.
    fn sculpt_interact(&mut self, ui: &Ui, resp: &egui::Response, m: Modifiers, on_ball: bool) {
        let (pressed, down, released) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.primary_released(),
            )
        });
        if pressed && resp.hovered() && !m.alt && !on_ball
            && let Some(at) = self.mouse
            && let Some((object, p, _)) = self.sculpt_hit(at)
        {
            let brush = if m.shift { SculptBrush::Smooth } else { self.sculpt.brush };
            let invert = self.sculpt.invert ^ m.command;
            let strength = if invert { -self.sculpt.strength } else { self.sculpt.strength };
            let stroke = SculptStroke {
                object,
                brush,
                strength,
                grab_anchor: p,
                points: vec![p.to_array()],
            };
            let cmd = self.sculpt_command(&stroke);
            if let Err(e) = self.editor.preview(&[cmd]) {
                self.fail(e);
            }
            self.sculpt.stroke = Some(stroke);
            return;
        }
        if down && self.sculpt.stroke.is_some()
            && let Some(at) = self.mouse
        {
            let is_grab = self
                .sculpt
                .stroke
                .as_ref()
                .is_some_and(|s| matches!(s.brush, SculptBrush::Grab | SculptBrush::SnakeHook));
            let next_p = if is_grab {
                let anchor = self.sculpt.stroke.as_ref().unwrap().grab_anchor;
                let view = self.eye.seen(self.editor.scene());
                let ray = view.ray(at, self.view_size);
                let n = view.forward();
                let d = ray.dir.dot(n);
                (d.abs() > 1e-4).then(|| {
                    let t = (anchor - ray.from).dot(n) / d;
                    ray.from + ray.dir * t.max(0.0)
                })
            } else {
                self.sculpt_hit(at).map(|(_, p, _)| p)
            };
            if let Some(p) = next_p {
                let min_step = (self.sculpt.radius * 0.12).max(1e-4);
                let mut changed = false;
                if let Some(s) = &mut self.sculpt.stroke {
                    if is_grab {
                        if s.points.len() == 1 {
                            s.points.push(p.to_array());
                            changed = true;
                        } else if Vec3::from(*s.points.last().unwrap()).distance(p) > min_step * 0.25 {
                            if s.brush == SculptBrush::Grab {
                                s.points[1] = p.to_array();
                            } else {
                                s.points.push(p.to_array());
                            }
                            changed = true;
                        }
                    } else if Vec3::from(*s.points.last().unwrap()).distance(p) >= min_step {
                        s.points.push(p.to_array());
                        changed = true;
                    }
                }
                if changed && let Some(s) = &self.sculpt.stroke {
                    let cmd = self.sculpt_command(s);
                    let _ = self.editor.preview(&[cmd]);
                }
            }
        }
        if (released || !down) && let Some(s) = self.sculpt.stroke.take() {
            self.editor.end_live();
            let cmd = self.sculpt_command(&s);
            self.run(cmd);
        }
    }

    /// Draws the scene again if anything about it or the view is new.
    fn draw(&mut self, ui: &Ui, rect: Rect, scale: f32, lines: Vec<([f32; 3], [f32; 3], u32)>) {
        let frame = Frame {
            view: self.eye.seen(self.editor.scene()),
            size: self.eye.size,
            scale,
            shading: self.eye.shading,
            grid: self.eye.grid,
            overlays: true,
            helpers: self.eye.helpers,
            wires: self.eye.wires,
            lines,
        };
        // While an agent's work is shown step by step, the scene is as far as that has come.
        let (editor, version) = match self.show.stage() {
            Some(s) => s,
            None => {
                let v = self.editor.version;
                (&mut self.editor, v)
            }
        };
        if self.drawn.as_ref().is_none_or(|(f, v)| *v != version || *f != frame) {
            let resized = self.drawn.as_ref().is_none_or(|(f, _)| f.size != frame.size);
            self.window.at_once = self.pace.next(3);
            self.renderer.render(editor, &frame, &mut self.window);
            self.renders += 1;
            if let (Some(view), true) = (self.window.view(), resized) {
                let mut egui = self.gpu.renderer.write();
                let filter = wgpu::FilterMode::Nearest;
                match self.texture {
                    Some(id) => egui.update_egui_texture_from_wgpu_texture(&self.gpu.device, view, filter, id),
                    None => self.texture = Some(egui.register_native_texture(&self.gpu.device, view, filter)),
                }
            }
            self.drawn = Some((frame, version));
        } else if self.window.can_refine() {
            // No more than fits between two pictures of the screen, so that everything stays quick.
            let passes = self.pace.next(6);
            self.renderer.refine(&mut self.window, passes);
        }
        if self.window.can_refine() {
            ui.ctx().request_repaint();
        }
        if let Some(id) = self.texture {
            ui.painter().image(id, rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
    }

    // ---- Over the picture

    fn compass_place(&self, rect: Rect) -> Pos2 {
        rect.right_top() + vec2(-58.0, 58.0)
    }

    fn overlays(&mut self, ui: &mut Ui, rect: Rect, ball: Pos2) {
        let p = ui.painter_at(rect);
        if let (Some(a), Some(b)) = (self.box_from, self.mouse) {
            let at = |v: Vec2| rect.min + vec2(v.x, v.y);
            let r = Rect::from_two_pos(at(a), at(b));
            p.rect(r, 0.0, Color32::from_white_alpha(10), Stroke::new(1.0, Color32::from_white_alpha(150)), StrokeKind::Inside);
        }
        if self.eye.camera.is_some() {
            camera_border(&p, rect);
        }
        if self.sculpting() && let Some(at) = self.mouse {
            if let Some((_, hit_p, world)) = self.sculpt_hit(at) {
                let view = self.eye.seen(self.editor.scene());
                let px = view.pixel_size(hit_p, self.view_size.y).max(1e-6);
                let r_px = (self.sculpt.radius / px).clamp(6.0, 400.0);
                let mods = ui.input(|i| i.modifiers);
                let color = if mods.shift || self.sculpt.brush == SculptBrush::Smooth {
                    Color32::from_rgb(120, 210, 255)
                } else if self.sculpt.brush == SculptBrush::Mask {
                    Color32::from_gray(200)
                } else if self.sculpt.invert ^ mods.command {
                    Color32::from_rgb(100, 155, 255)
                } else {
                    Color32::from_rgb(255, 145, 55)
                };
                if let Some(sp) = view.project(hit_p, self.view_size) {
                    p.circle_stroke(rect.min + vec2(sp.x, sp.y), r_px, Stroke::new(1.6, color));
                }
                if self.sculpt.symmetry_x {
                    let local_p = world.inverse().transform_point3(hit_p);
                    let mir_w = world.transform_point3(Vec3::new(-local_p.x, local_p.y, local_p.z));
                    if let Some(sp) = view.project(mir_w, self.view_size) {
                        p.circle_stroke(rect.min + vec2(sp.x, sp.y), r_px, Stroke::new(1.1, color.gamma_multiply(0.55)));
                    }
                }
            }
        }
        self.compass(ui, rect, ball);
        let view = self.eye.seen(self.editor.scene());
        // What is going on, in the middle above.
        let text = if let Some(d) = &self.drag {
            Some(d.readout(&view, self.view_size))
        } else {
            self.loop_cuts.map(|n| format!("Loop cut: click where it goes, {n} {}", if n == 1 { "cut" } else { "cuts" }))
        };
        if let Some(t) = text {
            pill(&p, rect.center_top() + vec2(0.0, 24.0), &t, Color32::WHITE);
        } else if let Some(m) = self.message.as_ref().filter(|m| m.error) {
            pill(&p, rect.center_top() + vec2(0.0, 24.0), &m.text, theme::ERROR);
        }
        // Where one looks from, small in the corner.
        let name = match (&self.eye.camera, view.ortho) {
            (Some(c), _) => format!("Camera: {c}"),
            (None, ortho) => {
                let side = ["front", "back", "right", "left", "top", "bottom"].into_iter().find(|n| {
                    let turned = |a: f32, b: f32| (a - b).rem_euclid(360.0).min((b - a).rem_euclid(360.0));
                    View::named(n).is_some_and(|(a, e)| {
                        (view.elevation - e).abs() < 0.01 && (e.abs() > 89.0 || turned(view.azimuth, a) < 0.01)
                    })
                });
                let side = side.map_or_else(|| "Free view".into(), |s| format!("{}{}", s[..1].to_uppercase(), &s[1..]));
                format!("{side}{}", if ortho { ", no perspective" } else { "" })
            }
        };
        p.text(rect.min + vec2(12.0, 10.0), Align2::LEFT_TOP, name, FontId::proportional(12.0), Color32::from_white_alpha(150));
        self.adjust(ui, rect);
    }

    /// The ball with the axes: click one to look along it, drag to turn.
    fn compass(&mut self, ui: &mut Ui, rect: Rect, ball: Pos2) {
        const R: f32 = 36.0;
        let resp = ui.interact(Rect::from_center_size(ball, vec2(96.0, 96.0)), Id::unique("compass"), Sense::click_and_drag());
        if resp.dragged() && self.drag.is_none() {
            let by = resp.drag_delta();
            if by != egui::Vec2::ZERO {
                self.orbit(-by.x * 0.9, by.y * 0.9);
            }
        }
        let view = self.eye.seen(self.editor.scene());
        let p = ui.painter_at(rect);
        let mouse = resp.hover_pos();
        if mouse.is_some() || resp.dragged() {
            p.circle_filled(ball, 48.0, Color32::from_white_alpha(14));
        }
        let mut ends: Vec<(f32, Pos2, usize, bool)> = Vec::new();
        for (i, axis) in [Vec3::X, Vec3::Y, Vec3::Z].into_iter().enumerate() {
            for up in [true, false] {
                let d = if up { axis } else { -axis };
                let at = ball + vec2(d.dot(view.right()), -d.dot(view.up())) * R;
                ends.push((-d.dot(view.forward()), at, i, up));
            }
        }
        ends.sort_by(|a, b| a.0.total_cmp(&b.0));
        let under = mouse.and_then(|m| ends.iter().rev().find(|e| e.1.distance(m) < 10.0)).copied();
        for &(depth, at, i, up) in &ends {
            let color = theme::AXES[i].gamma_multiply(if depth < -0.1 { 0.6 } else { 1.0 });
            let hot = under.is_some_and(|u| u.2 == i && u.3 == up);
            if up {
                p.line_segment([ball, at], Stroke::new(2.0, color));
                p.circle_filled(at, 9.0, if hot { Color32::WHITE } else { color });
                p.text(at, Align2::CENTER_CENTER, ["X", "Y", "Z"][i], FontId::proportional(11.5), Color32::from_gray(20));
            } else {
                p.circle(at, 7.0, if hot { Color32::WHITE } else { color.gamma_multiply(0.3) }, Stroke::new(1.3, color));
            }
        }
        if resp.clicked()
            && let Some((.., i, up)) = under
        {
            self.look_from(match (i, up) {
                (0, true) => "right",
                (0, false) => "left",
                (1, true) => "back",
                (1, false) => "front",
                (_, true) => "top",
                (_, false) => "bottom",
            });
        }
        for (n, (icon, what, hint, on)) in [
            (icons::CAMERA, Do::Camera, "Look through the camera (0)", self.eye.camera.is_some()),
            (icons::PLANE, Do::ToggleOrtho, "Perspective on or off (5)", self.eye.view.ortho && self.eye.camera.is_none()),
            (icons::SCALE, Do::FrameAll, "Show everything (Home)", false),
        ]
        .into_iter()
        .enumerate()
        {
            let r = Rect::from_center_size(ball + vec2(28.0 - n as f32 * 28.0, 66.0), vec2(24.0, 24.0));
            let resp = ui.interact(r, Id::unique(("view button", n)), Sense::click()).on_hover_text(hint);
            let fill = if on {
                theme::ACCENT.gamma_multiply(0.55)
            } else {
                Color32::from_black_alpha(if resp.hovered() { 130 } else { 70 })
            };
            p.rect_filled(r, CornerRadius::same(5), fill);
            icons::paint(&p, r.shrink(5.0), icon, Color32::from_white_alpha(210));
            if resp.clicked() {
                self.perform(&ui.ctx().clone(), what);
            }
        }
    }

    // ---- Menus at the mouse

    fn pop_up_menu(&mut self, ui: &mut Ui, resp: &egui::Response) {
        if resp.secondary_clicked() && !self.deaf && self.drag.is_none() {
            let at = resp.interact_pointer_pos().unwrap_or(resp.rect.center());
            self.menu = Some((Menu::Context, at));
            // What is clicked is what the menu is about.
            if let Some(m) = self.mouse.filter(|_| !self.editing()) {
                let scene = self.editor.scene().clone();
                let view = self.eye.seen(&scene);
                let hit = object_at(&scene, &view, m, self.view_size, |o| self.editor.evaluated(o.id).map(|e| e.mesh.clone()));
                if let Some(o) = hit.and_then(|id| scene.by_id(id)).filter(|o| !o.selected) {
                    self.run(SceneOp::Select { objects: Some(vec![o.name.clone()]), action: Action::Set });
                }
            }
        }
        let Some((menu, at)) = self.menu else { return };
        let mut open = true;
        let id = Id::unique(("menu", menu as u8));
        egui::Popup::new(id, ui.ctx().clone(), at, ui.layer_id())
            .kind(egui::PopupKind::Menu)
            .layout(egui::Layout::top_down_justified(egui::Align::Min))
            .style(egui::containers::menu::menu_style)
            .gap(0.0)
            .open_bool(&mut open)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
            .show(|ui| {
                ui.set_min_width(190.0);
                match menu {
                    Menu::Add => self.add_menu(ui),
                    Menu::Delete => {
                        for (label, json) in [
                            ("Vertices", r#"{"op":"delete_elements","what":"vertices"}"#),
                            ("Edges", r#"{"op":"delete_elements","what":"edges"}"#),
                            ("Faces", r#"{"op":"delete_elements","what":"faces"}"#),
                            ("Only the faces", r#"{"op":"delete_elements","what":"only_faces"}"#),
                            ("Dissolve (leaves no hole)", r#"{"op":"dissolve"}"#),
                        ] {
                            if ui.button(label).clicked() {
                                self.perform(&ui.ctx().clone(), Do::Run(json));
                            }
                        }
                    }
                    Menu::Merge => {
                        for (label, json) in [
                            ("At the middle", r#"{"op":"merge"}"#),
                            ("Those close together", r#"{"op":"merge","distance":0.001}"#),
                        ] {
                            if ui.button(label).clicked() {
                                self.perform(&ui.ctx().clone(), Do::Run(json));
                            }
                        }
                    }
                    Menu::Context if self.editing() => self.items(
                        ui,
                        &[
                            Some(Do::Start(Op::Extrude)),
                            Some(Do::Start(Op::Inset)),
                            Some(Do::Start(Op::Bevel)),
                            Some(Do::LoopCut),
                            Some(Do::Run(r#"{"op":"subdivide"}"#)),
                            Some(Do::Run(r#"{"op":"fill"}"#)),
                            Some(Do::Run(r#"{"op":"bridge"}"#)),
                            None,
                            Some(Do::Start(Op::Duplicate)),
                            Some(Do::Run(r#"{"op":"separate"}"#)),
                            Some(Do::Run(r#"{"op":"merge","distance":0.001}"#)),
                            Some(Do::Run(r#"{"op":"dissolve"}"#)),
                            None,
                            Some(Do::Run(r#"{"op":"recalc_normals"}"#)),
                            Some(Do::Run(r#"{"op":"shade_elements","smooth":true}"#)),
                            Some(Do::Run(r#"{"op":"shade_elements","smooth":false}"#)),
                        ],
                    ),
                    Menu::Context => self.object_menu(ui),
                }
            });
        // An action from the menu may have opened another.
        if !open && self.menu.is_some_and(|(m, _)| m == menu) {
            self.menu = None;
        }
    }

    pub(crate) fn add_menu(&mut self, ui: &mut Ui) {
        ui.set_min_width(170.0);
        for (icon, label, shape) in SHAPES {
            if menu_row(ui, icon, label) {
                ui.close();
                self.add_shape(shape);
            }
        }
        ui.separator();
        for (icon, label, json) in HELPERS {
            if menu_row(ui, icon, label) {
                ui.close();
                self.perform(&ui.ctx().clone(), Do::Run(json));
            }
        }
    }

    /// Where something of this size can be seen and isn't inside of something else: as near as can be to
    /// the middle of the world, or to what one looks at when that is out of sight.
    fn free_place(&mut self, size: f32) -> Vec3 {
        let view = self.eye.seen(self.editor.scene());
        let edge = self.view_size * 0.08;
        let seen = |p: Vec3| {
            view.project(p, self.view_size).is_some_and(|s| s.cmpgt(edge).all() && s.cmplt(self.view_size - edge).all())
        };
        let middle = if seen(Vec3::ZERO) { Vec3::ZERO } else { (view.target / size).round() * size };
        let ids: Vec<u32> = self.editor.scene().objects.iter().filter(|o| o.mesh().is_some()).map(|o| o.id).collect();
        let boxes: Vec<(Vec3, Vec3)> = ids.iter().filter_map(|&id| host::bounds(&mut self.editor, &[id])).collect();
        let half = Vec3::splat(size * 0.5);
        let free = |p: Vec3| !boxes.iter().any(|(lo, hi)| (p - half).cmplt(*hi).all() && (p + half).cmpgt(*lo).all());
        let mut places: Vec<(i32, i32)> = (-8..=8).flat_map(|x| (-8..=8).map(move |y| (x, y))).collect();
        // To the right before to the left, and to the front before to the back.
        places.sort_by_key(|&(x, y)| (x * x + y * y, -x, y));
        let places: Vec<Vec3> =
            places.into_iter().map(|(x, y)| middle + Vec3::new(x as f32, y as f32, 0.0) * size * 1.5).filter(|p| free(*p)).collect();
        places.iter().copied().find(|p| seen(*p)).or(places.first().copied()).unwrap_or(middle)
    }

    pub(crate) fn add_shape(&mut self, shape: Shape) {
        if self.editing() {
            self.run(SceneOp::SetMode { mode: rooter_core::scene::Mode::Object, object: None });
        }
        let round = matches!(shape, Shape::UvSphere | Shape::IcoSphere | Shape::Torus);
        let size = nice(self.eye.view.distance / 4.5);
        let location = self.free_place(size).to_array();
        self.run(SceneOp::Add {
            shape,
            name: None,
            location,
            rotation: [0.0; 3],
            size,
            dimensions: None,
            height: None,
            segments: None,
            rings: None,
            size2: None,
            smooth: round,
            material: None,
        });
    }
}

/// The shapes and other things there are to add.
pub(crate) const SHAPES: [(&str, &str, Shape); 10] = [
    (icons::CUBE, "Cube", Shape::Cube),
    (icons::PLANE, "Plane", Shape::Plane),
    (icons::SPHERE, "Sphere", Shape::UvSphere),
    (icons::SPHERE, "Icosphere", Shape::IcoSphere),
    (icons::CYLINDER, "Cylinder", Shape::Cylinder),
    (icons::CONE, "Cone", Shape::Cone),
    (icons::TORUS, "Torus", Shape::Torus),
    (icons::PLANE, "Grid", Shape::Grid),
    (icons::TORUS, "Circle", Shape::Circle),
    (icons::SPHERE, "Monkey head", Shape::Monkey),
];
pub(crate) const HELPERS: [(&str, &str, &str); 8] = [
    (icons::LIGHT, "Lamp", r#"{"op":"add_light","kind":"point","location":[3,-3,5]}"#),
    (icons::LIGHT, "Softbox", r#"{"op":"add_light","kind":"area","location":[-3,-4,4],"look_at":[0,0,0],"size":2}"#),
    (icons::LIGHT, "Spot light", r#"{"op":"add_light","kind":"spot","location":[0,-4,4],"look_at":[0,0,0],"spot_angle":45}"#),
    (icons::RENDERED, "Sun", r#"{"op":"add_light","kind":"sun","location":[0,0,6],"rotation":[35,20,0]}"#),
    (icons::CAMERA, "Camera", r#"{"op":"add_camera","location":[7,-7,5],"look_at":[0,0,0]}"#),
    (icons::CURVE, "Curve tube", r#"{"op":"add_curve","points":[[-1,0,0],[-0.3,0.4,0.8],[0.4,-0.3,1.2],[1,0,0.4]],"radius":0.06}"#),
    (icons::BONE, "Humanoid armature", r#"{"op":"add_armature","preset":"humanoid"}"#),
    (icons::EMPTY, "Empty point", r#"{"op":"add_empty"}"#),
];

/// The nearest of 1, 2, 5, 10, 20 and so on.
fn nice(x: f32) -> f32 {
    let ten = 10f32.powf(x.max(1e-4).log10().floor());
    let near = [1.0, 2.0, 5.0, 10.0].into_iter().min_by(|a, b| (a * ten - x).abs().total_cmp(&(b * ten - x).abs()));
    near.unwrap_or(1.0) * ten
}

/// What Alt and a click select: the edge loop, or in face mode the band of faces across the edge.
fn loop_query(m: &rooter_core::MeshData, edge: usize, mode: SelectMode) -> Query {
    let topo = Topo::new(m);
    if mode != SelectMode::Face {
        return Query { edge_loop: Some(edge as u32), ..Default::default() };
    }
    let mut on_ring = vec![false; m.edges.len()];
    topo.edge_ring(edge).0.iter().for_each(|(e, _)| on_ring[*e as usize] = true);
    let twice = |f: &usize| m.face(*f).filter(|&c| on_ring[ix(m.corner_edges[c])]).count() == 2;
    let faces: Vec<u32> = (0..m.faces_num()).filter(twice).map(|f| f as u32).collect();
    if faces.is_empty() { Query { edges: vec![edge as u32], ..Default::default() } } else { Query { faces, ..Default::default() } }
}

pub(crate) fn menu_row(ui: &mut Ui, icon: &str, label: &str) -> bool {
    let b = ui.add(egui::Button::new(format!("          {label}")));
    let r = Rect::from_center_size(b.rect.left_center() + vec2(16.0, 0.0), vec2(16.0, 16.0));
    icons::paint(ui.painter(), r, icon, ui.style().interact(&b).fg_stroke.color);
    b.clicked()
}

fn pill(p: &egui::Painter, at: Pos2, text: &str, color: Color32) {
    let wide = (p.clip_rect().width() - 260.0).max(200.0);
    let g = p.layout(text.to_owned(), FontId::proportional(14.0), color, wide);
    let r = Rect::from_center_size(at, g.size() + vec2(24.0, 12.0)).translate(vec2(0.0, (g.size().y - 17.0).max(0.0) / 2.0));
    p.rect_filled(r, CornerRadius::same(8), Color32::from_black_alpha(185));
    p.galley(r.min + vec2(12.0, 6.0), g, color);
}

/// Darkens what a wide picture through the camera would leave out.
fn camera_border(p: &egui::Painter, rect: Rect) {
    let wide = (rect.height() * 16.0 / 9.0).min(rect.width());
    let r = Rect::from_center_size(rect.center(), vec2(wide, rect.height()));
    let dark = Color32::from_black_alpha(110);
    p.rect_filled(Rect::from_min_max(rect.min, pos2(r.left(), rect.bottom())), 0.0, dark);
    p.rect_filled(Rect::from_min_max(pos2(r.right(), rect.top()), rect.max), 0.0, dark);
    p.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::from_white_alpha(90)), StrokeKind::Inside);
}

/// "8 vertices, 6 faces" and what of it is selected.
pub(crate) fn stats(app: &mut App) -> String {
    let version = app.editor.version;
    if app.stats.0 == version {
        return app.stats.1.clone();
    }
    let scene = app.editor.scene().clone();
    let text = if let Some(o) = scene.editing()
        && let Some(m) = o.mesh()
    {
        let [v, e, f] = Selection::of(m).counts();
        format!("{}: {v}/{} vertices, {e}/{} edges, {f}/{} faces", o.name, m.verts_num(), m.edges.len(), m.faces_num())
    } else {
        let mut faces = 0;
        for o in scene.objects.iter().filter(|o| scene.is_shown(o)) {
            faces += app.editor.evaluated(o.id).map_or(0, |e| e.mesh.faces_num());
        }
        let chosen = scene.selected().len();
        let active = scene.active().filter(|o| o.selected).map_or_else(String::new, |o| {
            let size = host::bounds(&mut app.editor, &[o.id])
                .filter(|_| matches!(o.kind, ObjectKind::Mesh(_)))
                .map_or_else(String::new, |(a, b)| format!(" {:.2} x {:.2} x {:.2}", b.x - a.x, b.y - a.y, b.z - a.z));
            format!("{}{size}   ", o.name)
        });
        format!("{active}{chosen}/{} objects, {faces} faces", scene.objects.len())
    };
    app.stats = (version, text.clone());
    text
}

/// The size of an object in its own axes, scale included.
pub(crate) fn own_size(app: &mut App, id: u32) -> Option<Vec3> {
    let scale = app.editor.scene().by_id(id)?.scale;
    let e = app.editor.evaluated(id)?;
    let (lo, hi) = mesh::bounds(&e.mesh, glam::Mat4::IDENTITY)?;
    Some((hi - lo) * scale.abs())
}
