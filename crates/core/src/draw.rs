//! What a graphics card gets of a mesh: its surface, its strands, its edges and its points.

use crate::mesh::{
    SELECT_EDGE, SELECT_FACE, SELECT_VERT, SHARP_EDGE, SHARP_FACE, bools, colors, ix, loose_edges, material_indices,
    radii, uvs,
};
use bmesh::MeshData;
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use rayon::prelude::*;

/// One corner of a surface.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct DrawVertex {
    pub pos: [f32; 3],
    /// See [`fold`].
    pub normal: [i16; 2],
    /// Its place on images, from their lower left.
    pub uv: [f32; 2],
    /// Material slot, and 1 when the face is selected.
    pub slot: u16,
    pub selected: u16,
    /// See [`crate::mesh::COLOR`].
    pub paint: [u8; 4],
}

/// Triangles that follow each other and have the same material.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub slot: u16,
    /// The first of [`Surface::triangles`], and how many.
    pub first: u32,
    pub count: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Surface {
    pub corners: Vec<DrawVertex>,
    /// Three for each triangle.
    pub triangles: Vec<u32>,
    pub parts: Vec<Part>,
    /// The corner of the mesh that each of `corners` was made from.
    from: Vec<u32>,
    /// Whether every vertex has one normal, so that this can follow when the vertices move.
    smooth: bool,
}

/// One point of a strand, which is drawn as a ribbon that faces the eye and shaded as if it were round.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct StrandPoint {
    pub pos: [f32; 3],
    pub radius: f32,
    /// Which way the strand goes here.
    pub along: [i8; 3],
    /// Any number, the same all along a strand.
    pub chance: u8,
    pub paint: [u8; 4],
}

/// How many lots the strands of a mesh are in.
pub const LOTS: usize = 16;

#[derive(Clone, Debug, Default)]
pub struct Strands {
    pub points: Vec<StrandPoint>,
    /// For each point of a strand twice its number and that plus one, for the two sides of the ribbon; then
    /// `u32::MAX`.
    pub order: Vec<u32>,
    /// Where each lot starts in `order`, and the end. Each has strands from everywhere.
    pub lots: [u32; LOTS + 1],
    pub count: usize,
}

/// One edge, drawn as a thin rectangle that faces the screen.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct DrawEdge {
    pub a: [f32; 3],
    /// Bit 0: `a` is selected. Bit 1: `b` is. Bit 2: the whole edge is.
    pub flags: u32,
    pub b: [f32; 3],
}

/// One vertex, drawn as a dot.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct DrawPoint {
    pub pos: [f32; 3],
    pub selected: u32,
}

/// A direction as a place on a square: the ball becomes an octahedron, which unfolds.
#[must_use]
pub fn fold(n: Vec3) -> [i16; 2] {
    let n = n / (n.x.abs() + n.y.abs() + n.z.abs()).max(1e-20);
    let (x, y) = if n.z >= 0.0 {
        (n.x, n.y)
    } else {
        ((1.0 - n.y.abs()).copysign(n.x), (1.0 - n.x.abs()).copysign(n.y))
    };
    [x, y].map(|v| (v.clamp(-1.0, 1.0) * 32767.0).round() as i16)
}

/// The direction again.
#[must_use]
pub fn unfold(e: [i16; 2]) -> Vec3 {
    let [x, y] = e.map(|v| (f32::from(v) / 32767.0).max(-1.0));
    let z = 1.0 - x.abs() - y.abs();
    let t = (-z).max(0.0);
    Vec3::new(x - t.copysign(x), y - t.copysign(y), z).normalize_or(Vec3::Z)
}

/// The triangles of a mesh, sorted by material, and their corners, each kept once.
#[must_use]
pub fn surface(m: &MeshData, with_selection: bool) -> Surface {
    if m.faces_num() == 0 {
        return Surface::default();
    }
    let mut shape = m.as_mesh();
    shape.sharp_faces = Some(bools(m, SHARP_FACE, m.faces_num()));
    shape.sharp_edges = Some(bools(m, SHARP_EDGE, m.edges.len()));
    let smooth = !m.attributes.iter().any(|a| [SHARP_FACE, SHARP_EDGE, "custom_normal"].contains(&&*a.name));
    let face_n = blenkernel::mesh_normals::face_normals(&shape);
    let corner_n = shape.corner_normals();
    let tris = blenkernel::mesh_tessellate::corner_tris(&shape, &face_n);
    let mats = material_indices(m);
    let paint = colors(m);
    let uv = uvs(m);
    let sel = if with_selection { bools(m, SELECT_FACE, m.faces_num()) } else { vec![false; m.faces_num()] };

    let mut all = vec![DrawVertex::zeroed(); m.corner_verts.len()];
    let faces: Vec<_> = (0..m.faces_num()).map(|f| m.face(f)).collect();
    let mut rest = all.as_mut_slice();
    let mut chunks = Vec::with_capacity(faces.len() / 4096 + 1);
    for (i, part) in faces.chunks(4096).enumerate() {
        let n = part.last().map_or(0, |r| r.end) - part.first().map_or(0, |r| r.start);
        let (mine, others) = rest.split_at_mut(n);
        rest = others;
        chunks.push((i * 4096, part, mine));
    }
    chunks.into_par_iter().for_each(|(first, faces, out)| {
        let start = faces.first().map_or(0, |r| r.start);
        for (i, r) in faces.iter().enumerate() {
            let f = first + i;
            let (slot, selected) = (u16::try_from(mats[f]).unwrap_or(0), u16::from(sel[f]));
            for c in r.clone() {
                let v = ix(m.corner_verts[c]);
                out[c - start] = DrawVertex {
                    pos: m.positions[v],
                    normal: fold(corner_n[c].into()),
                    uv: uv.as_ref().map_or([0.0; 2], |u| u[c]),
                    slot,
                    selected,
                    paint: paint.as_ref().map_or([0; 4], |p| p[v]),
                };
            }
        }
    });

    // Corners of a vertex that are the same become one.
    const NONE: u32 = u32::MAX;
    let mut last = vec![NONE; m.verts_num()];
    let mut before: Vec<u32> = Vec::with_capacity(m.verts_num());
    let mut corners: Vec<DrawVertex> = Vec::with_capacity(m.verts_num());
    let mut from = Vec::with_capacity(m.verts_num());
    let mut to = vec![0u32; all.len()];
    for (c, new) in all.iter().enumerate() {
        let v = ix(m.corner_verts[c]);
        let mut k = last[v];
        while k != NONE && corners[k as usize] != *new {
            k = before[k as usize];
        }
        if k == NONE {
            k = corners.len() as u32;
            corners.push(*new);
            from.push(c as u32);
            before.push(last[v]);
            last[v] = k;
        }
        to[c] = k;
    }

    // A face of n corners has n - 2 triangles, one after the other.
    let mut slots: Vec<u16> = mats.iter().map(|&s| u16::try_from(s).unwrap_or(0)).collect();
    slots.sort_unstable();
    slots.dedup();
    let place = |s: i32| slots.binary_search(&u16::try_from(s).unwrap_or(0)).unwrap_or(0);
    let mut counts = vec![0u32; slots.len()];
    for (f, r) in faces.iter().enumerate() {
        counts[place(mats[f])] += r.len().saturating_sub(2) as u32 * 3;
    }
    let mut parts = Vec::with_capacity(slots.len());
    let mut at = 0;
    for (&slot, &count) in slots.iter().zip(&counts) {
        parts.push(Part { slot, first: at, count });
        at += count;
    }
    let mut next: Vec<usize> = parts.iter().map(|p| p.first as usize).collect();
    let mut triangles = vec![0u32; at as usize];
    let mut t = 0;
    for (f, r) in faces.iter().enumerate() {
        let k = place(mats[f]);
        for tri in &tris[t..t + r.len().saturating_sub(2)] {
            for &c in tri {
                triangles[next[k]] = to[c as usize];
                next[k] += 1;
            }
        }
        t += r.len().saturating_sub(2);
    }
    parts.retain(|p| p.count > 0);
    Surface { corners, triangles, parts, from, smooth }
}

impl Surface {
    /// Goes along when a mesh is the same as before but for the places of its vertices, which takes much less
    /// than making it anew. Says whether it did.
    #[must_use]
    pub fn follow(&mut self, old: &MeshData, new: &MeshData) -> bool {
        if !self.smooth || self.from.is_empty() || !only_moved(old, new) {
            return false;
        }
        let mut shape = new.as_mesh();
        shape.sharp_faces = None;
        shape.sharp_edges = None;
        let normals = shape.vert_normals();
        self.corners.par_iter_mut().zip(&self.from).with_min_len(4096).for_each(|(o, &c)| {
            let v = ix(new.corner_verts[c as usize]);
            o.pos = new.positions[v];
            o.normal = fold(normals[v].into());
        });
        true
    }
}

/// Whether two meshes differ at most in the places of their vertices.
fn only_moved(a: &MeshData, b: &MeshData) -> bool {
    a.verts_num() == b.verts_num()
        && a.face_offsets == b.face_offsets
        && a.corner_verts == b.corner_verts
        && a.edges == b.edges
        && a.attributes.iter().count() == b.attributes.iter().count()
        && a.attributes.iter().zip(b.attributes.iter()).all(|(x, y)| {
            x.name == y.name && x.domain == y.domain && x.data.values().as_bytes() == y.data.values().as_bytes()
        })
}

/// A number that has nothing to do with the one it was made from.
fn mixed(i: u32) -> u32 {
    let mut x = i.wrapping_mul(0x9E37_79B9) ^ 0x5bd1_e995;
    x ^= x >> 16;
    x = x.wrapping_mul(0x85eb_ca6b);
    x ^= x >> 13;
    x = x.wrapping_mul(0xc2b2_ae35);
    x ^ x >> 16
}

/// The edges without faces that have a thickness, put together to strands.
#[must_use]
pub fn strands(m: &MeshData) -> Strands {
    let Some(radius) = radii(m) else { return Strands::default() };
    let loose = loose_edges(m);
    let paint = colors(m);
    let thick = |e: usize| loose[e] && m.edges[e].iter().any(|&v| radius[ix(v)] > 0.0);
    const NONE: u32 = u32::MAX;
    // The first two edges of each vertex, and how many it has.
    let mut links = vec![[NONE; 2]; m.verts_num()];
    let mut many = vec![0u32; m.verts_num()];
    for (e, ends) in m.edges.iter().enumerate().filter(|(e, _)| thick(*e)) {
        for v in ends.map(ix) {
            if let Some(l) = links[v].get_mut(many[v] as usize) {
                *l = e as u32;
            }
            many[v] += 1;
        }
    }
    let mut done = vec![false; m.edges.len()];
    // One strand after the other: its vertices.
    let mut list: Vec<u32> = Vec::with_capacity(m.verts_num());
    let mut ends: Vec<u32> = Vec::new();
    let mut walk = |start: usize, first: usize, done: &mut [bool]| {
        let (mut v, mut e) = (start, first);
        list.push(v as u32);
        loop {
            done[e] = true;
            let [a, b] = m.edges[e].map(ix);
            v = if a == v { b } else { a };
            list.push(v as u32);
            // It ends where nothing goes on, and where more than two meet.
            let next = links[v].iter().copied().find(|&l| l != NONE && !done[l as usize]);
            match next {
                Some(l) if many[v] == 2 => e = l as usize,
                _ => break,
            }
        }
        ends.push(list.len() as u32);
    };
    for e in 0..m.edges.len() {
        if done[e] || !thick(e) {
            continue;
        }
        let [a, b] = m.edges[e].map(ix);
        if many[a] != 2 {
            walk(a, e, &mut done);
        } else if many[b] != 2 {
            walk(b, e, &mut done);
        }
    }
    // What is left goes round in circles.
    for e in 0..m.edges.len() {
        if !done[e] && thick(e) {
            walk(ix(m.edges[e][0]), e, &mut done);
        }
    }

    let at = |v: u32| Vec3::from_array(m.positions[v as usize]);
    let mut mixed_up: Vec<u32> = (0..ends.len() as u32).collect();
    mixed_up.sort_unstable_by_key(|&s| (mixed(s), s));
    let mut out = Strands { count: ends.len(), ..Default::default() };
    out.points.reserve(list.len());
    out.order.reserve(list.len() * 2 + ends.len());
    for (i, &s) in mixed_up.iter().enumerate() {
        let lot = i * LOTS / ends.len();
        for l in &mut out.lots[lot + 1..] {
            *l = 0;
        }
        let from = if s == 0 { 0 } else { ends[s as usize - 1] as usize };
        let strand = &list[from..ends[s as usize] as usize];
        let chance = (mixed(s) & 255) as u8;
        for (k, &v) in strand.iter().enumerate() {
            let way = |a: usize, b: usize| (at(strand[b]) - at(strand[a])).normalize_or_zero();
            let d = if k > 0 { way(k - 1, k) } else { Vec3::ZERO }
                + if k + 1 < strand.len() { way(k, k + 1) } else { Vec3::ZERO };
            let n = out.points.len() as u32;
            out.points.push(StrandPoint {
                pos: m.positions[v as usize],
                radius: radius[v as usize],
                along: d.normalize_or_zero().to_array().map(|x| (x * 127.0).round() as i8),
                chance,
                paint: paint.as_ref().map_or([0; 4], |p| p[v as usize]),
            });
            out.order.extend([n * 2, n * 2 + 1]);
        }
        out.order.push(u32::MAX);
        out.lots[lot + 1] = out.order.len() as u32;
    }
    // Lots without strands start where the one before ends.
    for i in 1..=LOTS {
        out.lots[i] = out.lots[i].max(out.lots[i - 1]);
    }
    out
}

#[must_use]
pub fn edges(m: &MeshData, with_selection: bool) -> Vec<DrawEdge> {
    let (v, e) = if with_selection {
        (bools(m, SELECT_VERT, m.verts_num()), bools(m, SELECT_EDGE, m.edges.len()))
    } else {
        (vec![false; m.verts_num()], vec![false; m.edges.len()])
    };
    m.edges
        .par_iter()
        .with_min_len(8192)
        .enumerate()
        .map(|(i, &[a, b])| DrawEdge {
            a: m.positions[ix(a)],
            flags: u32::from(v[ix(a)]) | u32::from(v[ix(b)]) << 1 | u32::from(e[i]) << 2,
            b: m.positions[ix(b)],
        })
        .collect()
}

#[must_use]
pub fn points(m: &MeshData) -> Vec<DrawPoint> {
    let v = bools(m, SELECT_VERT, m.verts_num());
    m.positions.iter().zip(v).map(|(&pos, s)| DrawPoint { pos, selected: s.into() }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions_fold_and_unfold() {
        for i in 0..500 {
            let (u, v) = ((i as f32 + 0.5) / 500.0, (i as f32 * 0.618_034).fract() * std::f32::consts::TAU);
            let z = 1.0 - 2.0 * u;
            let r = (1.0 - z * z).sqrt();
            let n = Vec3::new(r * v.cos(), r * v.sin(), z);
            assert!((unfold(fold(n)) - n).length() < 2e-4, "{n} {}", unfold(fold(n)));
        }
        for n in [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z] {
            assert!((unfold(fold(n)) - n).length() < 1e-4, "{n}");
        }
    }

    #[test]
    fn a_surface_keeps_each_corner_once() {
        let mut m = crate::mesh::cube(2.0);
        let flat = surface(&m, false);
        assert_eq!((flat.corners.len(), flat.triangles.len()), (24, 36), "a flat cube has three normals at a corner");
        crate::mesh::set_flat(&mut m, false);
        crate::mesh::set_material_indices(&mut m, vec![1, 0, 1, 0, 0, 0]);
        let s = surface(&m, false);
        assert_eq!(s.parts, [Part { slot: 0, first: 0, count: 24 }, Part { slot: 1, first: 24, count: 12 }]);
        for p in &s.parts {
            let those = &s.triangles[p.first as usize..(p.first + p.count) as usize];
            assert!(those.iter().all(|&c| s.corners[c as usize].slot == p.slot));
        }
        // Each side is there, and seen from outside.
        for t in s.triangles.chunks_exact(3) {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| Vec3::from(s.corners[i as usize].pos));
            assert!((b - a).cross(c - a).dot(a + b + c) > 0.0);
        }
        // It goes along with vertices that move.
        let mut moved = m.clone();
        moved.positions.iter_mut().for_each(|p| p[2] *= 3.0);
        let mut s2 = s.clone();
        assert!(s2.follow(&m, &moved));
        let new = surface(&moved, false);
        assert_eq!((s2.corners.len(), s2.corners[5]), (new.corners.len(), new.corners[5]));
        assert!(!s2.follow(&m, &crate::mesh::cube(1.0)), "that is another mesh");
    }
}
