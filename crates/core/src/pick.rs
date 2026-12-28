//! What is under the mouse.

use crate::camera::{Ray, View, project};
use crate::mesh::{Selection, ix};
use crate::scene::{Object, Scene, SelectMode};
use bmesh::MeshData;
use glam::{Mat4, Vec2, Vec3};
use rayon::prelude::*;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub distance: f32,
    pub face: u32,
}

/// Where a ray meets a mesh first. The distance is along the ray in the world.
#[must_use]
pub fn raycast(m: &MeshData, world: Mat4, ray: Ray) -> Option<Hit> {
    let inv = world.inverse();
    let from = inv.transform_point3(ray.from);
    // Not normalised, so that distances stay those of the world.
    let dir = inv.transform_vector3(ray.dir);
    let at = |c: usize| Vec3::from_array(m.positions[ix(m.corner_verts[c])]);
    (0..m.faces_num())
        .into_par_iter()
        .with_min_len(2048)
        .filter_map(|f| {
            let r = m.face(f);
            let a = at(r.start);
            let mut best: Option<f32> = None;
            for c in r.start + 1..r.end.saturating_sub(1) {
                if let Some(t) = triangle(from, dir, a, at(c), at(c + 1)) {
                    best = Some(best.map_or(t, |b| b.min(t)));
                }
            }
            best.map(|distance| Hit { distance, face: f as u32 })
        })
        .min_by(|a, b| a.distance.total_cmp(&b.distance))
}

fn triangle(from: Vec3, dir: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let (ab, ac) = (b - a, c - a);
    let p = dir.cross(ac);
    let det = ab.dot(p);
    if det.abs() < 1e-14 {
        return None;
    }
    let s = from - a;
    let u = s.dot(p) / det;
    let q = s.cross(ab);
    let v = dir.dot(q) / det;
    let t = ac.dot(q) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 1e-6).then_some(t)
}

/// The object under a point: meshes by their surface, others by their middle on the screen.
pub fn object_at(
    scene: &Scene,
    view: &View,
    at: Vec2,
    size: Vec2,
    mut mesh_of: impl FnMut(&Object) -> Option<Arc<MeshData>>,
) -> Option<u32> {
    let ray = view.ray(at, size);
    let mut best: Option<(f32, u32)> = None;
    for o in scene.objects.iter().filter(|o| scene.is_shown(o)) {
        let world = scene.world(o);
        let hit = if let Some(m) = mesh_of(o) {
            if m.faces_num() > 0 { raycast(&m, world, ray).map(|h| h.distance) } else { line_at(&m, world, view, at, size) }
        } else {
            let p = world.w_axis.truncate();
            let near = view.project(p, size).is_some_and(|s| s.distance(at) < 14.0);
            near.then(|| (p - ray.from).length())
        };
        if let Some(d) = hit
            && best.is_none_or(|(b, _)| d < b)
        {
            best = Some((d, o.id));
        }
    }
    best.map(|(_, id)| id)
}

/// The nearest edge of a mesh without faces under a point, such as a hair. Thin ones needn't be hit exactly.
fn line_at(m: &MeshData, world: Mat4, view: &View, at: Vec2, size: Vec2) -> Option<f32> {
    let matrix = view.matrix(size.x / size.y) * world;
    let radius = crate::mesh::radii(m);
    let thick = world.x_axis.truncate().length();
    let ray = view.ray(at, size);
    m.edges
        .par_iter()
        .with_min_len(4096)
        .filter_map(|e| {
            let [a, b] = e.map(|v| Vec3::from_array(m.positions[ix(v)]));
            let (sa, sb) = (project(matrix, a, size)?, project(matrix, b, size)?);
            let ab = sb - sa;
            let t = ((at - sa).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
            let p = world.transform_point3(a.lerp(b, t));
            let half = radius.as_ref().map_or(0.0, |r| r[ix(e[0])] * thick / view.pixel_size(p, size.y));
            ((sa + ab * t).distance(at) < half.max(4.0)).then(|| (p - ray.from).dot(ray.dir))
        })
        .min_by(f32::total_cmp)
}

/// Elements of a mesh seen in a view, for clicks and boxes.
pub struct ElementPicker<'a> {
    m: &'a MeshData,
    world: Mat4,
    view: View,
    size: Vec2,
    /// Hidden behind the mesh itself counts as not there.
    pub solid: bool,
}

impl<'a> ElementPicker<'a> {
    #[must_use]
    pub fn new(m: &'a MeshData, world: Mat4, view: View, size: Vec2, solid: bool) -> Self {
        Self { m, world, view, size, solid }
    }

    fn co(&self, v: usize) -> Vec3 {
        self.world.transform_point3(Vec3::from_array(self.m.positions[v]))
    }

    /// Whether nothing of the mesh is in front of a point.
    fn sees(&self, p: Vec3) -> bool {
        if !self.solid {
            return true;
        }
        let Some(s) = self.view.project(p, self.size) else { return false };
        let ray = self.view.ray(s, self.size);
        let depth = (p - ray.from).dot(ray.dir);
        raycast(self.m, self.world, ray).is_none_or(|h| h.distance >= depth - depth.abs() * 2e-3 - 1e-4)
    }

    /// The element of the mode's kind nearest to a point, within `reach` pixels.
    #[must_use]
    pub fn at(&self, at: Vec2, mode: SelectMode, reach: f32) -> Option<usize> {
        let matrix = self.view.matrix(self.size.x / self.size.y) * self.world;
        let screen = |v: usize| project(matrix, Vec3::from_array(self.m.positions[v]), self.size);
        let nearest = |mut found: Vec<(f32, usize, Vec3)>| {
            found.sort_by(|a, b| a.0.total_cmp(&b.0));
            // Rays are not free: only the nearest few are tried.
            found.into_iter().take(24).find(|(_, _, p)| self.sees(*p)).map(|(_, i, _)| i)
        };
        match mode {
            SelectMode::Vertex => nearest(
                (0..self.m.verts_num())
                    .into_par_iter()
                    .with_min_len(4096)
                    .filter_map(|v| {
                        let d = screen(v)?.distance(at);
                        (d < reach).then(|| (d, v, self.co(v)))
                    })
                    .collect(),
            ),
            SelectMode::Edge => nearest(
                (0..self.m.edges.len())
                    .into_par_iter()
                    .with_min_len(4096)
                    .filter_map(|e| {
                        let [a, b] = self.m.edges[e].map(ix);
                        let (sa, sb) = (screen(a)?, screen(b)?);
                        let ab = sb - sa;
                        let t = ((at - sa).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
                        let d = (sa + ab * t).distance(at);
                        (d < reach).then(|| (d, e, self.co(a).lerp(self.co(b), t)))
                    })
                    .collect(),
            ),
            SelectMode::Face => {
                raycast(self.m, self.world, self.view.ray(at, self.size)).map(|h| h.face as usize)
            }
        }
    }

    /// Everything of the mode's kind in a rectangle: vertices and edges wholly, faces by their middle.
    #[must_use]
    pub fn in_box(&self, lo: Vec2, hi: Vec2, mode: SelectMode) -> Selection {
        let mut out = Selection::none(self.m);
        let matrix = self.view.matrix(self.size.x / self.size.y) * self.world;
        let inside = |p: Vec3| {
            project(matrix, p, self.size).is_some_and(|s| s.cmpge(lo).all() && s.cmple(hi).all())
        };
        let verts: Vec<bool> = self
            .m
            .positions
            .par_iter()
            .with_min_len(4096)
            .enumerate()
            .map(|(v, &p)| inside(Vec3::from_array(p)) && (mode == SelectMode::Face || self.sees_vertex(v)))
            .collect();
        match mode {
            SelectMode::Vertex => out.verts = verts,
            SelectMode::Edge => {
                for (e, &[a, b]) in self.m.edges.iter().enumerate() {
                    out.edges[e] = verts[ix(a)] && verts[ix(b)];
                }
            }
            SelectMode::Face => {
                out.faces = (0..self.m.faces_num())
                    .into_par_iter()
                    .map(|f| {
                        let c = crate::mesh::face_center(self.m, f);
                        inside(c) && self.sees(self.world.transform_point3(c))
                    })
                    .collect();
            }
        }
        out.flush(self.m, mode);
        out
    }

    /// A ray per vertex is too slow on large meshes, so those test by facing only.
    fn sees_vertex(&self, v: usize) -> bool {
        !self.solid || self.m.faces_num() > 20_000 || self.sees(self.co(v))
    }
}
