//! Changes made by moving the mouse: what a movement means as a command. Everything here is plain
//! arithmetic on a view and two mouse positions, so it is tested without a window.

use glam::{Quat, Vec2, Vec3};
use rooter_core::Command;
use rooter_core::camera::View;
use rooter_core::command::{MeshOp, Pivot, SceneOp};
use rooter_core::scene::quat_euler;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Move,
    Rotate,
    Scale,
    /// Copies and moves the copy.
    Duplicate,
    Extrude,
    Inset,
    Bevel,
    /// Slides a new edge loop.
    LoopCut,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lock {
    #[default]
    Free,
    /// Only along (or around) this axis.
    Axis(usize),
    /// All but this axis.
    Plane(usize),
}

#[derive(Clone, Debug)]
pub struct Drag {
    pub op: Op,
    /// Works on elements of the mesh being edited, not on objects.
    pub edit: bool,
    pub start: Vec2,
    pub at: Vec2,
    pub pivot: Vec3,
    pub around: Pivot,
    pub lock: Lock,
    /// The way faces are pulled out. Zero when there is none: then extruding moves freely.
    pub normal: Vec3,
    /// A number typed instead of moving the mouse.
    pub typed: String,
    /// Segments of a bevel, cuts of a loop cut.
    pub steps: u32,
    /// The edge a loop cut goes across, and its ends.
    pub edge: (u32, [Vec3; 2]),
    /// Began with a button pressed on a handle, so letting go confirms.
    pub held: bool,
    pub snap: bool,
    /// Degrees turned so far, over more than one turn if need be.
    turned: f32,
}

pub const AXIS: [Vec3; 3] = [Vec3::X, Vec3::Y, Vec3::Z];
const NAMES: [&str; 3] = ["X", "Y", "Z"];

/// The size of a grid square, which grows with the distance.
#[must_use]
pub fn grid_step(view: &View) -> f32 {
    10f32.powf((view.distance / 5.0).log10().floor())
}

/// How far along a line the mouse is: where the line passes nearest to what is under the mouse.
fn along(view: &View, size: Vec2, at: Vec2, from: Vec3, dir: Vec3) -> Option<f32> {
    let ray = view.ray(at, size);
    let w = from - ray.from;
    let b = dir.dot(ray.dir);
    let den = 1.0 - b * b;
    // Seen nearly end-on, a small movement would mean a huge distance.
    (den > 0.01).then(|| (b * ray.dir.dot(w) - dir.dot(w)) / den)
}

/// Where a point under the mouse is on a plane.
fn on_plane(view: &View, size: Vec2, at: Vec2, from: Vec3, normal: Vec3) -> Option<Vec3> {
    let ray = view.ray(at, size);
    let d = ray.dir.dot(normal);
    let t = (from - ray.from).dot(normal) / d;
    (d.abs() > 0.05 && t > 0.0).then(|| ray.from + ray.dir * t)
}

fn round_to(v: f32, step: f32) -> f32 {
    (v / step).round() * step
}

impl Drag {
    #[must_use]
    pub fn new(op: Op, edit: bool, at: Vec2, pivot: Vec3) -> Self {
        Self {
            op,
            edit,
            start: at,
            at,
            pivot,
            around: Pivot::Center,
            lock: Lock::Free,
            normal: Vec3::ZERO,
            typed: String::new(),
            steps: 1,
            edge: (0, [Vec3::ZERO; 2]),
            held: false,
            snap: false,
            turned: 0.0,
        }
    }

    /// Moves the mouse there.
    pub fn go(&mut self, to: Vec2, view: &View, size: Vec2) {
        if self.op == Op::Rotate {
            let c = view.project(self.pivot, size).unwrap_or(size / 2.0);
            let angle = |p: Vec2| (c.y - p.y).atan2(p.x - c.x);
            let mut d = (angle(to) - angle(self.at)).to_degrees();
            d -= 360.0 * (d / 360.0).round();
            self.turned += d;
        }
        self.at = to;
    }

    /// Locks to an axis (or, with `plane`, to all but it). The same again lets go.
    pub fn toggle(&mut self, axis: usize, plane: bool) {
        let new = if plane { Lock::Plane(axis) } else { Lock::Axis(axis) };
        self.lock = if self.lock == new { Lock::Free } else { new };
    }

    /// Takes a typed character. Arabic digits count as well.
    pub fn type_char(&mut self, c: char) {
        let c = match c {
            '\u{660}'..='\u{669}' => char::from(b'0' + (c as u32 - 0x660) as u8),
            ',' | '\u{66b}' => '.',
            c => c,
        };
        match c {
            '0'..='9' => self.typed.push(c),
            '.' if !self.typed.contains('.') => self.typed.push(c),
            '-' => match self.typed.strip_prefix('-') {
                Some(rest) => self.typed = rest.to_owned(),
                None => self.typed.insert(0, '-'),
            },
            _ => {}
        }
    }

    fn number(&self) -> Option<f32> {
        (!self.typed.is_empty()).then(|| self.typed.parse().unwrap_or(0.0))
    }

    /// The way the mouse went from its start, in the world.
    fn vector(&self, view: &View, size: Vec2) -> Vec3 {
        let px = view.pixel_size(self.pivot, size.y);
        let d = self.at - self.start;
        let free = view.right() * d.x * px - view.up() * d.y * px;
        let step = grid_step(view);
        match self.lock {
            Lock::Free => match self.number() {
                Some(n) => Vec3::X * n,
                None if self.snap => (free / step).round() * step,
                None => free,
            },
            Lock::Axis(i) => AXIS[i] * self.length(view, size, AXIS[i]),
            Lock::Plane(i) => {
                if let Some(n) = self.number() {
                    return (Vec3::ONE - AXIS[i]) * n;
                }
                let ends = [self.start, self.at].map(|p| on_plane(view, size, p, self.pivot, AXIS[i]));
                let v = if let [Some(a), Some(b)] = ends { b - a } else { free };
                let v = v * (Vec3::ONE - AXIS[i]);
                if self.snap { (v / step).round() * step } else { v }
            }
        }
    }

    /// How far the mouse went along a direction through the pivot.
    fn length(&self, view: &View, size: Vec2, dir: Vec3) -> f32 {
        if let Some(n) = self.number() {
            return n;
        }
        let ends = [self.start, self.at].map(|p| along(view, size, p, self.pivot, dir));
        let t = if let [Some(a), Some(b)] = ends {
            b - a
        } else {
            (self.start.y - self.at.y) * view.pixel_size(self.pivot, size.y)
        };
        if self.snap { round_to(t, grid_step(view)) } else { t }
    }

    /// Degrees around the axis, or around the line of sight.
    fn angle(&self, view: &View) -> f32 {
        let axis = match self.lock {
            Lock::Axis(i) | Lock::Plane(i) => AXIS[i],
            Lock::Free => return self.number().unwrap_or(if self.snap { round_to(self.turned, 15.0) } else { self.turned }),
        };
        // What looks counterclockwise from behind is clockwise around the axis.
        let sign = if axis.dot(view.forward()) > 0.0 { -1.0 } else { 1.0 };
        self.number().unwrap_or(sign * if self.snap { round_to(self.turned, 15.0) } else { self.turned })
    }

    fn factor(&self, view: &View, size: Vec2) -> f32 {
        if let Some(n) = self.number() {
            return n;
        }
        let c = view.project(self.pivot, size).unwrap_or(size / 2.0);
        let f = self.at.distance(c) / self.start.distance(c).max(12.0);
        if self.snap { round_to(f, 0.1) } else { f }
    }

    /// How far the mouse went towards or away from the middle: a width that is never negative.
    fn width(&self, view: &View, size: Vec2) -> f32 {
        if let Some(n) = self.number() {
            return n.max(0.0);
        }
        let c = view.project(self.pivot, size).unwrap_or(size / 2.0);
        let w = (self.at.distance(c) - self.start.distance(c)).abs() * view.pixel_size(self.pivot, size.y);
        if self.snap { round_to(w, grid_step(view) / 10.0) } else { w }
    }

    fn slide(&self, view: &View, size: Vec2) -> f32 {
        if let Some(n) = self.number() {
            return n.clamp(-1.0, 1.0);
        }
        let ends = self.edge.1.map(|p| view.project(p, size));
        let [Some(a), Some(b)] = ends else { return 0.0 };
        let ab = b - a;
        let t = (self.at - self.start).dot(ab) / ab.length_squared().max(1.0) * 2.0;
        (if self.snap { round_to(t, 0.1) } else { t }).clamp(-1.0, 1.0)
    }

    /// The command this movement stands for. `None` when it changes nothing, so that nothing is left
    /// behind by a click without a movement.
    #[must_use]
    pub fn command(&self, view: &View, size: Vec2) -> Option<Command> {
        let moved = |translate: Vec3, rotate: Vec3, scale: Vec3| -> Command {
            let (translate, rotate, scale) = (translate.into(), rotate.into(), scale.into());
            if self.edit {
                MeshOp::MoveElements { translate, rotate, scale, around: None }.into()
            } else {
                SceneOp::Transform { objects: None, translate, rotate, scale, pivot: self.around }.into()
            }
        };
        let some = |v: Vec3| v.length() > 1e-7;
        match self.op {
            Op::Move => {
                let v = self.vector(view, size);
                some(v).then(|| moved(v, Vec3::ZERO, Vec3::ONE))
            }
            Op::Rotate => {
                let a = self.angle(view);
                let turn = match self.lock {
                    Lock::Axis(i) | Lock::Plane(i) => AXIS[i] * a,
                    Lock::Free => quat_euler(Quat::from_axis_angle(-view.forward(), a.to_radians())),
                };
                (a.abs() > 1e-4).then(|| moved(Vec3::ZERO, turn, Vec3::ONE))
            }
            Op::Scale => {
                let f = self.factor(view, size);
                let s = match self.lock {
                    Lock::Free => Vec3::splat(f),
                    Lock::Axis(i) => Vec3::ONE + AXIS[i] * (f - 1.0),
                    Lock::Plane(i) => Vec3::splat(f) + AXIS[i] * (1.0 - f),
                };
                ((f - 1.0).abs() > 1e-5).then(|| moved(Vec3::ZERO, Vec3::ZERO, s))
            }
            Op::Duplicate => {
                let offset = self.vector(view, size);
                some(offset).then(|| {
                    if self.edit {
                        MeshOp::DuplicateElements { offset: offset.into() }.into()
                    } else {
                        SceneOp::Duplicate { objects: None, offset: offset.into(), count: 1 }.into()
                    }
                })
            }
            Op::Extrude => {
                if self.normal == Vec3::ZERO || self.lock != Lock::Free {
                    let v = self.vector(view, size);
                    return some(v)
                        .then(|| MeshOp::Extrude { distance: 0.0, offset: Some(v.into()), individual: false }.into());
                }
                let distance = self.length(view, size, self.normal);
                (distance.abs() > 1e-6).then(|| MeshOp::Extrude { distance, offset: None, individual: false }.into())
            }
            Op::Inset => {
                let thickness = self.width(view, size);
                (thickness > 1e-6).then(|| MeshOp::Inset { thickness, depth: 0.0, individual: false }.into())
            }
            Op::Bevel => {
                let width = self.width(view, size);
                (width > 1e-6)
                    .then(|| MeshOp::Bevel { width, segments: self.steps, profile: 0.5, vertices: false }.into())
            }
            Op::LoopCut => {
                let slide = if self.steps == 1 { self.slide(view, size) } else { 0.0 };
                Some(MeshOp::LoopCut { edge: Some(self.edge.0), cuts: self.steps, slide }.into())
            }
        }
    }

    /// What is being done, for the person doing it.
    #[must_use]
    pub fn readout(&self, view: &View, size: Vec2) -> String {
        let lock = match self.lock {
            Lock::Free => String::new(),
            Lock::Axis(i) => format!(" along {}", NAMES[i]),
            Lock::Plane(0) => " in YZ".into(),
            Lock::Plane(1) => " in XZ".into(),
            Lock::Plane(_) => " in XY".into(),
        };
        let vector = |what: &str| {
            let v = self.vector(view, size);
            match self.lock {
                Lock::Axis(i) => format!("{what}{lock}: {:.3}", v[i]),
                _ => format!("{what}{lock}: {:.3}, {:.3}, {:.3}", v.x, v.y, v.z),
            }
        };
        let mut s = match self.op {
            Op::Move => vector("Move"),
            Op::Duplicate => vector("Copy"),
            Op::Rotate => {
                let axis = if let Lock::Axis(i) | Lock::Plane(i) = self.lock { format!(" around {}", NAMES[i]) } else { String::new() };
                format!("Rotate{axis}: {:.1}°", self.angle(view))
            }
            Op::Scale => format!("Scale{lock}: {:.3}", self.factor(view, size)),
            Op::Extrude if self.normal == Vec3::ZERO || self.lock != Lock::Free => vector("Extrude"),
            Op::Extrude => format!("Extrude: {:.3}", self.length(view, size, self.normal)),
            Op::Inset => format!("Inset: {:.3}", self.width(view, size)),
            Op::Bevel => format!("Bevel: {:.3}, {} segments", self.width(view, size), self.steps),
            Op::LoopCut if self.steps == 1 => format!("Loop cut: slide {:.2}", self.slide(view, size)),
            Op::LoopCut => format!("Loop cut: {} cuts", self.steps),
        };
        if !self.typed.is_empty() {
            s.push_str(&format!("   [{}]", self.typed));
        }
        s
    }

    /// The lines that show a lock, for `Frame::lines`.
    #[must_use]
    pub fn guides(&self) -> Vec<([f32; 3], [f32; 3], u32)> {
        let line = |i: usize| {
            let d = AXIS[i] * 1000.0;
            ((self.pivot - d).to_array(), (self.pivot + d).to_array(), i as u32 + 2)
        };
        match self.lock {
            Lock::Axis(i) => vec![line(i)],
            Lock::Plane(i) => (0..3).filter(|&a| a != i).map(line).collect(),
            Lock::Free => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Vec2 = Vec2::new(1000.0, 600.0);

    fn translate(c: Option<Command>) -> Vec3 {
        match c {
            Some(Command::Scene(SceneOp::Transform { translate, .. })) => translate.into(),
            c => panic!("{c:?}"),
        }
    }

    fn drag(op: Op, view: &View, pivot: Vec3, to: Vec3) -> Drag {
        let from = view.project(pivot, SIZE).unwrap();
        let mut d = Drag::new(op, false, from, pivot);
        d.go(view.project(to, SIZE).unwrap(), view, SIZE);
        d
    }

    #[test]
    fn what_is_dragged_stays_under_the_mouse() {
        for ortho in [false, true] {
            let view = View { ortho, ..Default::default() };
            let pivot = Vec3::new(1.0, -0.5, 0.7);
            for i in 0..3 {
                let mut d = drag(Op::Move, &view, pivot, pivot + AXIS[i] * 1.7);
                d.toggle(i, false);
                let t = translate(d.command(&view, SIZE));
                assert!((t - AXIS[i] * 1.7).length() < 1e-2, "axis {i}, ortho {ortho}: {t}");
            }
            let mut d = drag(Op::Move, &view, pivot, pivot + Vec3::new(1.0, 2.0, 0.0));
            d.toggle(2, true);
            let t = translate(d.command(&view, SIZE));
            assert!((t - Vec3::new(1.0, 2.0, 0.0)).length() < 1e-2, "plane, ortho {ortho}: {t}");
            // Free movement stays in the plane of the screen.
            let d = drag(Op::Move, &view, pivot, pivot + view.right() * 2.0 + view.up());
            let t = translate(d.command(&view, SIZE));
            assert!((t - view.right() * 2.0 - view.up()).length() < 1e-2, "free, ortho {ortho}: {t}");
        }
    }

    #[test]
    fn rotation_follows_the_mouse() {
        let turn = |view: &View, axis: usize| {
            let c = view.project(Vec3::ZERO, SIZE).unwrap();
            let mut d = Drag::new(Op::Rotate, false, c + Vec2::X * 100.0, Vec3::ZERO);
            d.toggle(axis, false);
            // Counterclockwise on the screen by a turn and a quarter.
            for i in 1..=45 {
                let a = (i as f32 * 10.0).to_radians();
                d.go(c + Vec2::new(a.cos(), -a.sin()) * 100.0, view, SIZE);
            }
            match d.command(view, SIZE) {
                Some(Command::Scene(SceneOp::Transform { rotate, .. })) => rotate[axis],
                c => panic!("{c:?}"),
            }
        };
        let top = View { azimuth: 0.0, elevation: 90.0, ..Default::default() };
        assert!((turn(&top, 2) - 450.0).abs() < 0.1);
        let bottom = View { azimuth: 0.0, elevation: -90.0, ..Default::default() };
        assert!((turn(&bottom, 2) + 450.0).abs() < 0.1, "from below it is the other way round");
    }

    #[test]
    fn typed_numbers_win() {
        let view = View::default();
        let mut d = drag(Op::Move, &view, Vec3::ZERO, Vec3::X);
        d.toggle(2, false);
        "2.5-".chars().for_each(|c| d.type_char(c));
        assert_eq!(translate(d.command(&view, SIZE)), Vec3::new(0.0, 0.0, -2.5));
        d.typed.clear();
        "\u{663}\u{66b}\u{665}".chars().for_each(|c| d.type_char(c));
        assert_eq!(d.typed, "3.5", "Arabic digits");
    }

    #[test]
    fn nothing_moved_is_nothing_done() {
        let view = View::default();
        for op in [Op::Move, Op::Rotate, Op::Scale, Op::Duplicate, Op::Extrude, Op::Inset, Op::Bevel] {
            assert_eq!(Drag::new(op, true, Vec2::new(400.0, 200.0), Vec3::ZERO).command(&view, SIZE), None, "{op:?}");
        }
    }

    #[test]
    fn snapping_goes_by_the_grid() {
        let view = View::default();
        let mut d = drag(Op::Move, &view, Vec3::ZERO, Vec3::X * 1.8);
        d.toggle(0, false);
        d.snap = true;
        assert!((translate(d.command(&view, SIZE)) - Vec3::X * 2.0).length() < 1e-5);
    }
}
