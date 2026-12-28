//! What an agent does, for the person to watch: a pointer that goes to where it works, the commands of
//! one call one after the other, strokes and strands as if drawn by hand, things that move and change
//! colour instead of jumping, and a view that turns. The work itself is done at once in the real scene.
//! This only shows it, and a click or a key of the person ends the show.

use egui::{Color32, CornerRadius, FontId, Painter, Pos2, Rect, Stroke, pos2, vec2};
use glam::Vec3;
use rooter_core::camera::View;
use rooter_core::command::{MeshOp, SceneOp};
use rooter_core::editor::try_on;
use rooter_core::scene::{Light, euler_quat, quat_euler};
use rooter_core::{Command, Editor, MeshData, ObjectKind, Scene, mesh};
use std::collections::VecDeque;
use std::sync::Arc;

/// The agent's colour: no axis, no handle and no selection has it.
const COLOR: Color32 = Color32::from_rgb(142, 92, 255);
/// The commands of one call take at most this long to show, and each at most `STEP`, in seconds.
const WHOLE: f64 = 3.0;
const STEP: f64 = 0.4;
/// What is drawn by hand takes so many times longer, and is shown in so many parts.
const DRAWN: f64 = 3.0;
const PARTS: f32 = 24.0;
/// So does shaping and colouring a surface, and that in as many parts as the screen can show.
const SHAPED: f64 = 2.5;
/// How long the pointer stays after the last thing it did.
const STAY: f64 = 6.0;
const FADE: f32 = 0.5;

struct Beat {
    /// The scene that a call began with, at its first command.
    before: Option<Scene>,
    command: Command,
}

/// The command that is being shown.
struct Doing {
    command: Command,
    label: String,
    from: Scene,
    to: Scene,
    /// How many parts of it can be seen, for what is drawn by hand.
    parts: u32,
}

#[derive(Default)]
pub struct Show {
    who: String,
    caption: String,
    beats: VecDeque<Beat>,
    doing: Option<Doing>,
    /// The scene as far as it has been shown. `None` when that is all of it.
    stage: Option<Editor>,
    /// Goes up with every scene shown.
    shown: u64,
    step: f64,
    began: f64,
    /// Where the pointer goes in the scene, and where it is in the view.
    at: Option<Vec3>,
    pub place: Option<Pos2>,
    /// When something was last done, for the ring around the tip.
    hit: f64,
    last: f64,
    frame: f64,
}

impl Show {
    /// Shows what a call did, from the scene before it. What an earlier call did is shown to its end
    /// first, but faster the more there is to show.
    pub fn play(&mut self, who: &str, before: Scene, film: Vec<Command>, now: f64) {
        who.clone_into(&mut self.who);
        self.last = now;
        let mut before = Some(before);
        self.beats.extend(film.into_iter().map(|command| Beat { before: before.take(), command }));
        let long: f64 = self.beats.iter().filter(|b| !b.command.only_selects()).map(|b| weight(&b.command)).sum();
        self.step = (WHOLE / long.max(1.0)).min(STEP);
        if self.stage.is_none() {
            self.began = now;
            self.next();
        }
    }

    /// Gets the next command ready, so that the pointer can already go to where it will work.
    fn next(&mut self) {
        let mut from = self.stage.as_ref().map(|s| s.scene().clone()).unwrap_or_default();
        while let Some(b) = self.beats.pop_front() {
            if let Some(s) = b.before {
                from = s;
            }
            let mut to = from.clone();
            if try_on(&mut to, &b.command).is_err() {
                break;
            }
            // Selecting is only worth a look when there is nothing else.
            if b.command.only_selects() && self.beats.iter().any(|b| !b.command.only_selects()) {
                from = to;
                continue;
            }
            let (at, name) = place(&from, &to);
            self.at = at.or(self.at);
            let label = b.command.label();
            let label = name.map_or_else(|| label.clone(), |n| format!("{label}: {n}"));
            if self.stage.is_none() {
                self.put(from.clone());
            }
            self.doing = Some(Doing { command: b.command, label, from, to, parts: 0 });
            return;
        }
        self.beats.clear();
        self.doing = None;
        self.stage = None;
    }

    fn put(&mut self, scene: Scene) {
        match &mut self.stage {
            Some(s) => s.show(scene),
            None => self.stage = Some(Editor::new(scene)),
        }
        self.shown += 1;
    }

    /// Says what an agent does that isn't a command.
    pub fn note(&mut self, who: &str, caption: &str, now: f64) {
        if self.playing() {
            return;
        }
        who.clone_into(&mut self.who);
        caption.clone_into(&mut self.caption);
        self.last = now;
    }

    /// Everything is shown as it is now.
    pub fn stop(&mut self) {
        if let Some(c) = self.beats.back().map(|b| &b.command).or(self.doing.as_ref().map(|d| &d.command)) {
            self.caption = c.label();
        }
        self.beats.clear();
        self.doing = None;
        self.stage = None;
    }

    #[must_use]
    pub fn playing(&self) -> bool {
        self.stage.is_some()
    }

    /// The scene to draw instead of the real one, with a number that no other scene has.
    pub fn stage(&mut self) -> Option<(&mut Editor, u64)> {
        let number = self.shown | 1 << 62;
        self.stage.as_mut().map(|s| (s, number))
    }

    /// Goes on to `now`. `project` gives the place in the view of a point in the scene. Returns how soon
    /// the window has to be drawn again.
    pub fn go(&mut self, now: f64, view: Rect, project: impl Fn(Vec3) -> Option<Pos2>) -> Option<f64> {
        let dt = (now - self.frame).clamp(0.0, 0.1);
        self.frame = now;
        if self.who.is_empty() {
            return None;
        }
        while let Some(d) = self.doing.take() {
            let time = self.step * weight(&d.command);
            if now < self.began + time {
                self.doing = Some(d);
                self.draw_part(((now - self.began) / time) as f32);
                break;
            }
            self.began += time;
            self.caption = d.label;
            self.hit = now;
            self.last = now;
            self.put(d.to);
            self.next();
        }
        let edge = view.shrink2(vec2(30.0, 40.0));
        let to = self.at.and_then(project).unwrap_or_else(|| view.center()).clamp(edge.min, edge.max);
        let from = self.place.unwrap_or_else(|| pos2(view.right() - 40.0, view.center().y));
        // Fast at first and then slower, and there well before the step ends.
        let part = 1.0 - (-dt / (self.step.max(0.12) * 0.2)).exp();
        let at = from + (to - from) * part as f32;
        let there = at.distance(to) < 0.4;
        self.place = Some(if there { to } else { at });
        let old = now - self.last;
        if self.playing() || !there || now - self.hit < 0.4 {
            return Some(0.0);
        }
        let gone = STAY + f64::from(FADE);
        if old < STAY { Some(STAY - old) } else { (old < gone).then_some(0.0) }
    }

    /// Shows what a command has come to after a part of its time.
    fn draw_part(&mut self, t: f32) {
        let Some(d) = &mut self.doing else { return };
        let Some((command, at)) = part(&d.command, &d.from, t) else {
            // The pointer gets there first.
            let t = ((t - 0.25) / 0.75).max(0.0);
            if t > 0.0
                && let Some(scene) = between(&d.from, &d.to, t * t * (3.0 - 2.0 * t))
            {
                self.caption.clone_from(&d.label);
                self.put(scene);
            }
            return;
        };
        self.at = Some(at);
        let parts = (t * PARTS) as u32;
        if parts > d.parts {
            d.parts = parts;
            let mut scene = d.from.clone();
            if try_on(&mut scene, &command).is_ok() {
                self.caption.clone_from(&d.label);
                self.put(scene);
            }
        }
    }

    pub fn draw(&self, p: &Painter) {
        let old = (self.frame - self.last) as f32;
        let seen = 1.0 - ((old - STAY as f32) / FADE).clamp(0.0, 1.0);
        let (Some(at), true) = (self.place, seen > 0.0 && !self.who.is_empty()) else { return };
        let color = |c: Color32| c.gamma_multiply(seen);
        let since = (self.frame - self.hit) as f32 / 0.4;
        if (0.0..1.0).contains(&since) {
            p.circle_stroke(at, 5.0 + 22.0 * since, Stroke::new(2.5 * (1.0 - since), color(COLOR).gamma_multiply(1.0 - since)));
        }
        // An arrow with a notch, as two triangles because only convex shapes can be filled.
        let [tip, left, notch, right] = [vec2(0.0, 0.0), vec2(5.4, 18.6), vec2(8.6, 9.8), vec2(18.0, 7.4)].map(|v| at + v);
        let fill = |a, b, c| egui::Shape::convex_polygon(vec![a, b, c], color(COLOR), Stroke::NONE);
        p.add(fill(tip, notch, left));
        p.add(fill(tip, right, notch));
        p.add(egui::Shape::closed_line(vec![tip, right, notch, left], Stroke::new(1.4, color(Color32::WHITE))));
        let name = p.layout_no_wrap(self.who.clone(), FontId::proportional(13.0), color(Color32::WHITE));
        let what = p.layout_no_wrap(self.caption.clone(), FontId::proportional(12.0), color(Color32::from_white_alpha(215)));
        let size = vec2(name.size().x.max(what.size().x) + 18.0, name.size().y + what.size().y + 9.0);
        let mut r = Rect::from_min_size(at + vec2(16.0, 20.0), size);
        // Not beyond the edge of the view.
        let over = (r.max - p.clip_rect().max + vec2(6.0, 6.0)).max(egui::Vec2::ZERO);
        r = r.translate(-over);
        p.rect_filled(r, CornerRadius::same(7), color(COLOR));
        let line = name.size().y;
        p.galley(r.min + vec2(9.0, 4.0), name, Color32::WHITE);
        p.galley(r.min + vec2(9.0, 4.0 + line), what, Color32::WHITE);
    }
}

fn weight(c: &Command) -> f64 {
    match c {
        Command::Mesh { op: MeshOp::Paint { points, .. }, .. } if points.len() > 1 => DRAWN,
        Command::Scene(SceneOp::AddStrands { paths, .. }) if paths.len() > 1 => DRAWN,
        Command::Mesh { op: MeshOp::SetVertices { .. } | MeshOp::SetColors { .. }, .. } => SHAPED,
        _ => 1.0,
    }
}

/// A scene on its way from one to another: what moves is between its places, colours and lights between
/// their values, and what is new grows. `None` when there is nothing between, only the end.
fn between(from: &Scene, to: &Scene, t: f32) -> Option<Scene> {
    let mix = |a: f32, b: f32| a + (b - a) * t;
    let mix3 = |a: [f32; 3], b: [f32; 3]| [0, 1, 2].map(|i| mix(a[i], b[i]));
    let mut out = to.clone();
    let mut any = false;
    for o in &mut out.objects {
        let Some(old) = from.by_id(o.id) else {
            if let Some((lo, hi)) = o.mesh().and_then(|m| mesh::bounds(m, glam::Mat4::IDENTITY)) {
                any = true;
                let n = Arc::make_mut(o);
                // Around its own middle, wherever its origin is.
                n.location += euler_quat(n.rotation) * (n.scale * (lo + hi) / 2.0) * (1.0 - t);
                n.scale *= t.max(0.01);
            }
            continue;
        };
        if Arc::ptr_eq(old, o) {
            continue;
        }
        let place = |o: &rooter_core::Object| (o.location, o.rotation, o.scale);
        let kind = match (&old.kind, &o.kind) {
            (ObjectKind::Mesh(a), ObjectKind::Mesh(b)) if !Arc::ptr_eq(a, b) => {
                mesh_between(a, b, t).map(|m| ObjectKind::Mesh(Arc::new(m)))
            }
            (ObjectKind::Light(a), ObjectKind::Light(b)) if a != b && a.kind == b.kind => Some(ObjectKind::Light(Light {
                kind: a.kind,
                color: mix3(a.color, b.color),
                power: mix(a.power, b.power),
                size: mix(a.size, b.size),
                spot_angle: mix(a.spot_angle, b.spot_angle),
                spot_blend: mix(a.spot_blend, b.spot_blend),
            })),
            _ => None,
        };
        let moved = place(old) != place(o) && old.parent == o.parent;
        let posed = old.shapes != o.shapes;
        if !moved && !posed && kind.is_none() {
            continue;
        }
        any = true;
        let n = Arc::make_mut(o);
        if moved {
            n.location = old.location.lerp(n.location, t);
            n.scale = old.scale.lerp(n.scale, t);
            n.rotation = quat_euler(euler_quat(old.rotation).slerp(euler_quat(n.rotation), t));
        }
        if let Some(k) = kind {
            n.kind = k;
        }
        if posed {
            let to = std::mem::take(&mut n.shapes);
            for name in old.shapes.keys().chain(to.keys()) {
                n.set_shape(name, mix(old.shape(name), to.get(name).copied().unwrap_or(0.0)));
            }
        }
    }
    for m in &mut out.materials {
        let Some(old) = from.material(&m.name).filter(|old| *old != m) else { continue };
        any = true;
        m.color = mix3(old.color, m.color);
        m.emission = mix3(old.emission, m.emission);
        m.bump_size = mix3(old.bump_size, m.bump_size);
        for (a, b) in [
            (old.metallic, &mut m.metallic),
            (old.roughness, &mut m.roughness),
            (old.emission_strength, &mut m.emission_strength),
            (old.subsurface, &mut m.subsurface),
            (old.subsurface_radius, &mut m.subsurface_radius),
            (old.bump, &mut m.bump),
            (old.clearcoat, &mut m.clearcoat),
            (old.clearcoat_roughness, &mut m.clearcoat_roughness),
            (old.transmission, &mut m.transmission),
            (old.ior, &mut m.ior),
            (old.alpha, &mut m.alpha),
            (old.normal_strength, &mut m.normal_strength),
        ] {
            *b = mix(a, *b);
        }
    }
    if from.world != to.world {
        any = true;
        out.world.background = mix3(from.world.background, to.world.background);
        out.world.light = mix(from.world.light, to.world.light);
        out.world.exposure = mix(from.world.exposure, to.world.exposure);
        out.world.rotation = mix(from.world.rotation, to.world.rotation);
    }
    any.then_some(out)
}

/// A surface between two shapes and paints of it.
fn mesh_between(a: &MeshData, b: &MeshData, t: f32) -> Option<MeshData> {
    if a.positions.len() != b.positions.len() || a.edges.len() != b.edges.len() || a.corner_verts != b.corner_verts {
        return None;
    }
    let (old, new) = (mesh::colors(a), mesh::colors(b));
    let painted = old != new;
    if !painted && a.positions == b.positions {
        return None;
    }
    let mut out = b.clone();
    for (p, old) in out.positions.iter_mut().zip(&a.positions) {
        *p = [0, 1, 2].map(|i| old[i] + (p[i] - old[i]) * t);
    }
    if painted {
        let none = || vec![[0u8; 4]; a.positions.len()];
        let (old, mut new) = (old.unwrap_or_else(none), new.unwrap_or_else(none));
        for (n, o) in new.iter_mut().zip(old) {
            // Paint that comes or goes keeps its colour.
            let (o, to) = match (o[3], n[3]) {
                (0, _) => ([n[0], n[1], n[2], 0], *n),
                (_, 0) => (o, [o[0], o[1], o[2], 0]),
                _ => (o, *n),
            };
            *n = [0, 1, 2, 3].map(|i| (f32::from(o[i]) + (f32::from(to[i]) - f32::from(o[i])) * t).round() as u8);
        }
        mesh::set_colors(&mut out, new);
    }
    Some(out)
}

/// What is drawn by hand, as far as it has come after a part of its time, and where in the world it is then.
fn part(c: &Command, scene: &Scene, t: f32) -> Option<(Command, Vec3)> {
    let mut c = c.clone();
    let at = match &mut c {
        Command::Mesh { op: MeshOp::Paint { points, .. }, .. } if points.len() > 1 => {
            let along = t.clamp(0.0, 1.0) * (points.len() - 1) as f32;
            let k = (along as usize).min(points.len() - 2);
            let p = Vec3::from(points[k]).lerp(points[k + 1].into(), along - k as f32);
            points.truncate(k + 1);
            points.push(p.to_array());
            p
        }
        Command::Scene(SceneOp::AddStrands { name, paths, colors, .. }) if paths.len() > 1 => {
            let n = ((t * paths.len() as f32).ceil() as usize).clamp(1, paths.len());
            paths.truncate(n);
            colors.truncate(n);
            let tip = Vec3::from(*paths.last()?.last()?);
            scene.by_name(name).map_or(tip, |o| scene.world(o).transform_point3(tip))
        }
        _ => return None,
    };
    Some((c, at))
}

/// The view turning to where an agent wants it.
pub struct Glide {
    from: View,
    pub to: View,
    began: f64,
    time: f64,
}

/// The short way round from one angle to another.
fn turn(from: f32, to: f32) -> f32 {
    (to - from + 180.0).rem_euclid(360.0) - 180.0
}

impl Glide {
    #[must_use]
    pub fn new(from: View, to: View, now: f64) -> Self {
        let angle = turn(from.azimuth, to.azimuth).abs() + (to.elevation - from.elevation).abs();
        let zoom = (to.distance / from.distance).ln().abs();
        let way = from.target.distance(to.target) / from.distance.max(to.distance);
        let time = (0.35 + angle / 130.0 + zoom * 0.35 + way * 0.8).min(1.6);
        Self { from, to, began: now, time: time.into() }
    }

    /// The view at a time, and whether that is the end.
    #[must_use]
    pub fn at(&self, now: f64) -> (View, bool) {
        let t = ((now - self.began) / self.time) as f32;
        if t >= 1.0 {
            return (self.to, true);
        }
        let t = t.max(0.0);
        let t = t * t * (3.0 - 2.0 * t);
        let (a, b) = (&self.from, &self.to);
        let mix = |a: f32, b: f32| a + (b - a) * t;
        let view = View {
            target: a.target.lerp(b.target, t),
            distance: mix(a.distance.ln(), b.distance.ln()).exp(),
            azimuth: a.azimuth + turn(a.azimuth, b.azimuth) * t,
            elevation: mix(a.elevation, b.elevation),
            fov: mix(a.fov, b.fov),
            ortho: a.ortho && b.ortho,
            through: None,
        };
        (view, false)
    }
}

/// Where the second scene differs most from the first, and the name of the object there.
fn place(a: &Scene, b: &Scene) -> (Option<Vec3>, Option<String>) {
    let middle = |s: &Scene, o: &rooter_core::Object| {
        let world = s.world(o);
        let around = o.mesh().and_then(|m| mesh::bounds(m, world));
        around.map_or(world.w_axis.truncate(), |(lo, hi)| (lo + hi) / 2.0)
    };
    for o in b.objects.iter().rev() {
        let Some(old) = a.by_id(o.id) else { return (Some(middle(b, o)), Some(o.name.clone())) };
        if let (Some(m), Some(n)) = (old.mesh(), o.mesh())
            && !Arc::ptr_eq(m, n)
        {
            let world = b.world(o);
            // New strands are at the end.
            let grown = || n.positions.last().filter(|_| n.faces_num() == 0).map(|p| Vec3::from(*p));
            let at = moved(m, n).or_else(|| painted(m, n)).or_else(grown).or_else(|| selected(n));
            let at = at.map(|p| world.transform_point3(p));
            return (at.or_else(|| Some(middle(b, o))), Some(o.name.clone()));
        }
        if (old.location, old.rotation, old.scale) != (o.location, o.rotation, o.scale)
            || old.modifiers != o.modifiers
            || old.materials != o.materials
            || old.visible != o.visible
            || old.name != o.name
            || old.parent != o.parent
        {
            return (Some(middle(b, o)), Some(o.name.clone()));
        }
    }
    if let Some(gone) = a.objects.iter().find(|o| b.by_id(o.id).is_none()) {
        return (Some(middle(a, gone)), Some(gone.name.clone()));
    }
    (b.active().map(|o| middle(b, o)), None)
}

/// The vertex that went furthest, when only places changed.
fn moved(a: &MeshData, b: &MeshData) -> Option<Vec3> {
    if a.positions.len() != b.positions.len() || a.corner_verts.len() != b.corner_verts.len() {
        return None;
    }
    let far = |i: usize| Vec3::from_array(a.positions[i]).distance_squared(b.positions[i].into());
    let most = (0..a.positions.len()).map(|i| (far(i), i)).max_by(|x, y| x.0.total_cmp(&y.0).then(y.1.cmp(&x.1)))?;
    (most.0 > 0.0).then(|| b.positions[most.1].into())
}

/// The vertex whose paint changed most.
fn painted(a: &MeshData, b: &MeshData) -> Option<Vec3> {
    let new = mesh::colors(b).filter(|_| a.positions.len() == b.positions.len())?;
    let old = mesh::colors(a).unwrap_or_else(|| vec![[0; 4]; new.len()]);
    let change = |i: usize| -> u32 { old[i].iter().zip(new[i]).map(|(x, y)| u32::from(x.abs_diff(y))).sum() };
    let most = (0..new.len()).map(|i| (change(i), i)).max()?;
    (most.0 > 0).then(|| b.positions[most.1].into())
}

/// The middle of what is selected.
fn selected(m: &MeshData) -> Option<Vec3> {
    let s = mesh::Selection::of(m);
    if s.verts.iter().all(|v| *v) {
        return None;
    }
    let mut n = 0.0;
    let mut sum = Vec3::ZERO;
    for (p, _) in m.positions.iter().zip(&s.verts).filter(|(_, v)| **v) {
        sum += Vec3::from_array(*p);
        n += 1.0;
    }
    (n > 0.0).then(|| sum / n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn commands(v: Value) -> Vec<Command> {
        v.as_array().unwrap().iter().map(|c| Command::from_json(c).unwrap()).collect()
    }

    /// What is shown ends with the scene as it is, strokes grow, and the pointer follows them.
    #[test]
    fn shows_strokes_as_they_are_drawn() {
        let before = Scene::starter();
        let film = commands(json!([
            {"op": "add", "shape": "uv_sphere", "name": "Ball", "segments": 64, "rings": 32},
            {"op": "paint", "color": "#ff0000", "points": [[-1, 0, 0], [0, 0, 1], [1, 0, 0]], "radius": 0.3},
            {"op": "add_strands", "name": "Hair", "paths": [[[0, 0, 1], [0, 0, 2]], [[1, 0, 1], [1, 0, 2]], [[2, 0, 1], [2, 0, 2]]]}
        ]));
        let mut real = Editor::new(before.clone());
        real.run_all(&film).unwrap();
        let mut show = Show::default();
        show.play("test", before, film, 10.0);
        assert!(show.playing());
        let view = Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0));
        let (mut now, mut painted, mut strands, mut last) = (10.0, Vec::new(), Vec::new(), None);
        while show.playing() {
            now += 0.02;
            show.go(now, view, |p| Some(pos2(500.0 + p.x * 100.0, 400.0 - p.z * 100.0)));
            assert!(now < 15.0, "it takes too long");
            let Some((s, number)) = show.stage() else { break };
            if last != Some(number) {
                last = Some(number);
                let get = |n: &str| s.scene().by_name(n).and_then(|o| o.mesh().cloned());
                if let Some(c) = get("Ball").and_then(|m| mesh::colors(&m)) {
                    painted.push(c.iter().filter(|c| c[3] > 0).count());
                }
                if let Some(m) = get("Hair") {
                    strands.push(m.edges.len());
                }
            }
        }
        assert!(painted.windows(2).all(|w| w[0] <= w[1]) && painted.len() > 8, "{painted:?}");
        strands.dedup();
        assert_eq!(strands, [1, 2, 3]);
        assert!(now > 11.0 && now < 14.0, "{now}");
    }

    #[test]
    fn things_move_instead_of_jumping() {
        let mut e = Editor::new(Scene::starter());
        let from = e.scene().clone();
        e.run_all(&commands(json!([
            {"op": "set_transform", "object": "Cube", "location": [4, 0, 0], "rotation": [0, 0, 90]},
            {"op": "add", "shape": "cube", "name": "New", "location": [0, 0, 9]},
            {"op": "set_vertices", "object": "Cube", "vertices": [0], "positions": [[-3, -1, -1]]},
            {"op": "set_colors", "object": "Cube", "vertices": [1], "colors": ["#ff8000"]},
            {"op": "set_world", "light": 0}
        ])))
        .unwrap();
        let s = between(&from, e.scene(), 0.5).unwrap();
        let cube = s.by_name("Cube").unwrap();
        assert!((cube.location.x - 2.0).abs() < 1e-5 && (cube.rotation.z - 45.0).abs() < 1e-3);
        let (old, m) = (from.by_name("Cube").unwrap().mesh().unwrap(), cube.mesh().unwrap());
        assert!((m.positions[0][0] - (old.positions[0][0] - 3.0) / 2.0).abs() < 1e-5);
        assert_eq!(mesh::colors(m).unwrap()[1], [255, 128, 0, 128]);
        assert_eq!((s.world.light, s.by_name("New").unwrap().scale.x), (0.5, 0.5));
        // At the end it is what it is, and where nothing moves there is nothing between.
        let last = between(&from, e.scene(), 1.0).unwrap();
        assert_eq!(last.by_name("Cube").unwrap().mesh().unwrap().positions, e.scene().by_name("Cube").unwrap().mesh().unwrap().positions);
        assert!(between(&from, &from, 0.5).is_none());
    }

    #[test]
    fn the_view_turns_the_short_way() {
        let from = View { azimuth: 350.0, distance: 10.0, ..View::default() };
        let to = View { azimuth: 20.0, distance: 2.5, target: Vec3::new(0.0, 0.0, 1.0), ..View::default() };
        let g = Glide::new(from, to, 5.0);
        let (v, there) = g.at(5.0);
        assert!(!there && (v.azimuth - 350.0).abs() < 1e-3 && (v.distance - 10.0).abs() < 1e-3);
        let (v, _) = g.at(5.0 + g.time / 2.0);
        assert!((v.azimuth - 365.0).abs() < 1e-2 && (v.distance - 5.0).abs() < 1e-2, "{v:?}");
        assert_eq!(g.at(8.0), (to, true));
    }
}
