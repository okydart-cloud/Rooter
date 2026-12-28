//! Helpers over the kernel's [`MeshData`]: making meshes, their selection, their attributes, and
//! measurements.

use crate::scene::SelectMode;
use blenkernel::attribute_storage::{AttrData, AttrDomain, AttrValues, Attribute};
use bmesh::bmesh_operators::Slots;
use bmesh::{BMesh, FromMeshParams, MeshData};
use glam::{Mat4, Vec3};
use rayon::prelude::*;
use std::borrow::Cow;

pub const SELECT_VERT: &str = ".select_vert";
pub const SELECT_EDGE: &str = ".select_edge";
pub const SELECT_FACE: &str = ".select_poly";
pub const SHARP_FACE: &str = "sharp_face";
pub const SHARP_EDGE: &str = "sharp_edge";
pub const MATERIAL: &str = "material_index";
/// Paint per vertex: sRGB, and how much it covers the colour of the material.
pub const COLOR: &str = "Color";
/// Half the thickness of edges without faces, per vertex.
pub const RADIUS: &str = "radius";

/// An index from the kernel's signed ones.
#[inline]
#[must_use]
pub fn ix(i: i32) -> usize {
    i.cast_unsigned() as usize
}

/// A mesh as an editable [`BMesh`].
pub fn to_bmesh(m: &MeshData, mode: SelectMode) -> Result<BMesh, String> {
    let mut bm = BMesh::default();
    bm.from_mesh(m, &FromMeshParams::default())?;
    bm.selectmode = kernel_mode(mode);
    Ok(bm)
}

#[must_use]
pub fn kernel_mode(mode: SelectMode) -> i16 {
    match mode {
        SelectMode::Vertex => bmesh::bmesh_class::SCE_SELECT_VERTEX,
        SelectMode::Edge => bmesh::bmesh_class::SCE_SELECT_EDGE,
        SelectMode::Face => bmesh::bmesh_class::SCE_SELECT_FACE,
    }
}

/// A mesh from one of the kernel's `create_*` operators, flat shaded, nothing selected.
pub fn primitive(op: &str, set: impl FnOnce(&mut Slots)) -> MeshData {
    let mut bm = BMesh::default();
    bm.op_call(op, |s| {
        s.set_mat4("matrix", blenlib::math_matrix::Float4x4(Mat4::IDENTITY.to_cols_array_2d()));
        s.set_bool("calc_uvs", false);
        set(s);
    });
    let mut m = bm.to_mesh();
    set_flat(&mut m, true);
    clear_selection(&mut m);
    m
}

#[must_use]
pub fn cube(size: f32) -> MeshData {
    primitive("create_cube", |s| s.set_float("size", size))
}

/// A ring around Z. Blender makes its torus in a Python script; this has the same layout.
#[must_use]
pub fn torus(major: f32, minor: f32, major_n: u32, minor_n: u32) -> MeshData {
    let (a, b) = (major_n.clamp(3, 1024), minor_n.clamp(3, 1024));
    let mut verts = Vec::with_capacity((a * b) as usize);
    for i in 0..a {
        let t = i as f32 / a as f32 * std::f32::consts::TAU;
        for j in 0..b {
            let p = j as f32 / b as f32 * std::f32::consts::TAU;
            let r = major + minor * p.cos();
            verts.push([r * t.cos(), r * t.sin(), minor * p.sin()]);
        }
    }
    let at = |i: u32, j: u32| (i % a) * b + j % b;
    let faces: Vec<Vec<u32>> = (0..a)
        .flat_map(|i| (0..b).map(move |j| (i, j)))
        .map(|(i, j)| vec![at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)])
        .collect();
    from_faces(verts, &faces).unwrap_or_default()
}

/// A mesh from vertices and faces of any number of corners, flat shaded.
pub fn from_faces(positions: Vec<[f32; 3]>, faces: &[Vec<u32>]) -> Result<MeshData, String> {
    if let Some(p) = positions.iter().position(|p| p.iter().any(|x| !x.is_finite())) {
        return Err(format!("vertex {p} is not a finite position"));
    }
    let mut offsets = vec![0i32];
    let mut corners = Vec::new();
    for (i, f) in faces.iter().enumerate() {
        if f.len() < 3 {
            return Err(format!("face {i} has {} corners; a face needs 3 or more", f.len()));
        }
        for (k, &v) in f.iter().enumerate() {
            if v as usize >= positions.len() {
                return Err(format!("face {i} uses vertex {v}, but there are only {} (0-based)", positions.len()));
            }
            if f[..k].contains(&v) {
                return Err(format!("face {i} uses vertex {v} twice"));
            }
            corners.push(i32::try_from(v).map_err(|_| "too many vertices")?);
        }
        offsets.push(i32::try_from(corners.len()).map_err(|_| "too many corners")?);
    }
    let mut m = MeshData { positions, face_offsets: offsets, corner_verts: corners, ..Default::default() };
    calc_edges(&mut m);
    set_flat(&mut m, true);
    Ok(m)
}

/// Makes the edges the faces need, and keeps loose ones.
pub fn calc_edges(m: &mut MeshData) {
    let faces = blenlib::offset_indices::OffsetIndices::new(&m.face_offsets);
    let made = blenkernel::mesh_calc_edges::calc_edges(faces, &m.corner_verts, &m.edges, true);
    m.edges = made.edges;
    m.corner_edges = made.corner_edges;
}

/// A boolean attribute as one value per element; all `false` when there is none.
#[must_use]
pub fn bools(m: &MeshData, name: &str, len: usize) -> Vec<bool> {
    match m.attributes.lookup(name).map(|a| &a.data) {
        Some(AttrData::Array(AttrValues::Bool(v))) if v.len() == len => v.iter().map(|&b| b != 0).collect(),
        Some(AttrData::Single(AttrValues::Bool(v))) => vec![v.first().is_some_and(|&b| b != 0); len],
        _ => vec![false; len],
    }
}

/// Stores a boolean attribute, or removes it when nothing is set.
pub fn set_bools(m: &mut MeshData, name: &str, domain: AttrDomain, values: &[bool]) {
    m.attributes.remove(name);
    if values.iter().any(|&b| b) {
        let values = values.iter().map(|&b| u8::from(b)).collect();
        m.attributes.add(Attribute {
            name: name.into(),
            domain,
            data: AttrData::Array(AttrValues::Bool(Cow::Owned(values))),
        });
    }
}

/// The selected vertices, edges and faces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub verts: Vec<bool>,
    pub edges: Vec<bool>,
    pub faces: Vec<bool>,
}

impl Selection {
    #[must_use]
    pub fn of(m: &MeshData) -> Self {
        Self {
            verts: bools(m, SELECT_VERT, m.verts_num()),
            edges: bools(m, SELECT_EDGE, m.edges.len()),
            faces: bools(m, SELECT_FACE, m.faces_num()),
        }
    }

    #[must_use]
    pub fn none(m: &MeshData) -> Self {
        Self { verts: vec![false; m.verts_num()], edges: vec![false; m.edges.len()], faces: vec![false; m.faces_num()] }
    }

    pub fn store(&self, m: &mut MeshData) {
        set_bools(m, SELECT_VERT, AttrDomain::Point, &self.verts);
        set_bools(m, SELECT_EDGE, AttrDomain::Edge, &self.edges);
        set_bools(m, SELECT_FACE, AttrDomain::Face, &self.faces);
    }

    /// Makes the other two kinds follow the one of the mode, as Blender does.
    pub fn flush(&mut self, m: &MeshData, mode: SelectMode) {
        if mode == SelectMode::Face {
            self.verts.iter_mut().for_each(|v| *v = false);
            self.edges.iter_mut().for_each(|e| *e = false);
            for f in 0..self.faces.len() {
                if self.faces[f] {
                    for c in m.face(f) {
                        self.verts[ix(m.corner_verts[c])] = true;
                        self.edges[ix(m.corner_edges[c])] = true;
                    }
                }
            }
            return;
        }
        if mode == SelectMode::Edge {
            self.verts.iter_mut().for_each(|v| *v = false);
            for (e, &[a, b]) in m.edges.iter().enumerate() {
                if self.edges[e] {
                    self.verts[ix(a)] = true;
                    self.verts[ix(b)] = true;
                }
            }
        } else {
            for (e, &[a, b]) in m.edges.iter().enumerate() {
                self.edges[e] = self.verts[ix(a)] && self.verts[ix(b)];
            }
        }
        for f in 0..self.faces.len() {
            self.faces[f] = m.face(f).all(|c| self.edges[ix(m.corner_edges[c])]);
        }
    }

    /// Vertices, edges, faces.
    #[must_use]
    pub fn counts(&self) -> [usize; 3] {
        [&self.verts, &self.edges, &self.faces].map(|s| s.iter().filter(|&&b| b).count())
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.verts.contains(&true)
    }
}

pub fn clear_selection(m: &mut MeshData) {
    for name in [SELECT_VERT, SELECT_EDGE, SELECT_FACE] {
        m.attributes.remove(name);
    }
    m.mselect.clear();
    m.act_face = None;
}

/// Flat or smooth shading of every face.
pub fn set_flat(m: &mut MeshData, flat: bool) {
    let n = m.faces_num();
    set_bools(m, SHARP_FACE, AttrDomain::Face, &vec![flat; n]);
}

/// Marks edges sharper than an angle in degrees as sharp, and unmarks the rest. `None` unmarks all.
pub fn set_sharp_by_angle(m: &mut MeshData, angle: Option<f32>) {
    let sharp = match angle {
        None => vec![false; m.edges.len()],
        Some(a) => {
            let normals = face_normals(m);
            let topo = crate::topo::Topo::new(m);
            let limit = a.to_radians().cos();
            (0..m.edges.len())
                .map(|e| match topo.edge_faces(e) {
                    [f, g] => normals[*f as usize].dot(normals[*g as usize]) < limit,
                    _ => false,
                })
                .collect()
        }
    };
    set_bools(m, SHARP_EDGE, AttrDomain::Edge, &sharp);
}

#[must_use]
pub fn material_indices(m: &MeshData) -> Vec<i32> {
    match m.attributes.lookup(MATERIAL).map(|a| &a.data) {
        Some(AttrData::Array(AttrValues::Int32(v))) if v.len() == m.faces_num() => v.to_vec(),
        Some(AttrData::Single(AttrValues::Int32(v))) => vec![v.first().copied().unwrap_or(0); m.faces_num()],
        _ => vec![0; m.faces_num()],
    }
}

pub fn set_material_indices(m: &mut MeshData, values: Vec<i32>) {
    m.attributes.remove(MATERIAL);
    if values.iter().any(|&i| i != 0) {
        m.attributes.add(Attribute {
            name: MATERIAL.into(),
            domain: AttrDomain::Face,
            data: AttrData::Array(AttrValues::Int32(Cow::Owned(values))),
        });
    }
}

/// Paint per vertex, when there is any.
#[must_use]
pub fn colors(m: &MeshData) -> Option<Vec<[u8; 4]>> {
    let a = m.attributes.lookup(COLOR)?;
    let n = m.verts_num();
    let byte = |c: &[f32; 4]| {
        let s = |x: f32| (crate::command::to_srgb(x.clamp(0.0, 1.0)) * 255.0).round() as u8;
        [s(c[0]), s(c[1]), s(c[2]), (c[3].clamp(0.0, 1.0) * 255.0).round() as u8]
    };
    let all: Vec<[u8; 4]> = match &a.data {
        AttrData::Array(AttrValues::ColorByte(v)) => v.to_vec(),
        AttrData::Array(AttrValues::ColorFloat(v)) => v.iter().map(byte).collect(),
        AttrData::Single(AttrValues::ColorByte(v)) => return Some(vec![*v.first()?; n]),
        AttrData::Single(AttrValues::ColorFloat(v)) => return Some(vec![byte(v.first()?); n]),
        _ => return None,
    };
    match a.domain {
        AttrDomain::Point if all.len() == n => Some(all),
        // Other programs keep one per corner; the last corner of a vertex is as good as any.
        AttrDomain::Corner if all.len() == m.corner_verts.len() => {
            let mut out = vec![[0; 4]; n];
            m.corner_verts.iter().zip(all).for_each(|(&v, c)| out[ix(v)] = c);
            Some(out)
        }
        _ => None,
    }
}

/// The place of each corner on images, from their lower left: the active UV map, or else the first.
#[must_use]
pub fn uvs(m: &MeshData) -> Option<Cow<'_, [[f32; 2]]>> {
    let n = m.corner_verts.len();
    let is_uv = |a: &&Attribute<'static>| a.domain == AttrDomain::Corner && matches!(a.data.values(), AttrValues::Float2(_));
    let active = m.active_uv_map.as_deref().and_then(|n| m.attributes.lookup(n)).filter(is_uv);
    match &active.or_else(|| m.attributes.iter().find(is_uv))?.data {
        AttrData::Array(AttrValues::Float2(v)) if v.len() == n => Some(Cow::Borrowed(v)),
        AttrData::Single(AttrValues::Float2(v)) => Some(Cow::Owned(vec![*v.first()?; n])),
        _ => None,
    }
}

pub fn set_colors(m: &mut MeshData, values: Vec<[u8; 4]>) {
    m.attributes.remove(COLOR);
    if values.iter().any(|c| c[3] != 0) {
        m.attributes.add(Attribute {
            name: COLOR.into(),
            domain: AttrDomain::Point,
            data: AttrData::Array(AttrValues::ColorByte(Cow::Owned(values))),
        });
    }
}

/// Half the thickness of the strands per vertex, when there are any.
#[must_use]
pub fn radii(m: &MeshData) -> Option<Vec<f32>> {
    match m.attributes.lookup(RADIUS).map(|a| &a.data)? {
        AttrData::Array(AttrValues::Float(v)) if v.len() == m.verts_num() => Some(v.to_vec()),
        AttrData::Single(AttrValues::Float(v)) => Some(vec![*v.first()?; m.verts_num()]),
        _ => None,
    }
}

pub fn set_radii(m: &mut MeshData, values: Vec<f32>) {
    m.attributes.remove(RADIUS);
    if values.iter().any(|&r| r > 0.0) {
        m.attributes.add(Attribute {
            name: RADIUS.into(),
            domain: AttrDomain::Point,
            data: AttrData::Array(AttrValues::Float(Cow::Owned(values))),
        });
    }
}

/// About how much memory a mesh takes.
#[must_use]
pub fn bytes(m: &MeshData) -> usize {
    let attributes: usize = m.attributes.iter().map(|a| a.data.values().as_bytes().len()).sum();
    m.positions.len() * 12 + m.edges.len() * 8 + m.corner_verts.len() * 8 + m.face_offsets.len() * 4 + attributes
}

/// Which edges have no face.
#[must_use]
pub fn loose_edges(m: &MeshData) -> Vec<bool> {
    let mut loose = vec![true; m.edges.len()];
    m.corner_edges.iter().for_each(|&e| loose[ix(e)] = false);
    loose
}

#[must_use]
pub fn face_normals(m: &MeshData) -> Vec<Vec3> {
    blenkernel::mesh_normals::face_normals(&m.as_mesh()).into_iter().map(Vec3::from_array).collect()
}

#[must_use]
pub fn face_center(m: &MeshData, f: usize) -> Vec3 {
    let r = m.face(f);
    let n = r.len().max(1) as f32;
    r.map(|c| Vec3::from_array(m.positions[ix(m.corner_verts[c])])).sum::<Vec3>() / n
}

/// The box around the vertices, moved by `world`.
#[must_use]
pub fn bounds(m: &MeshData, world: Mat4) -> Option<(Vec3, Vec3)> {
    (!m.positions.is_empty()).then(|| {
        m.positions
            .par_iter()
            .with_min_len(8192)
            .map(|&p| world.transform_point3(Vec3::from_array(p)))
            .fold(|| (Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(p), b.max(p)))
            .reduce(|| (Vec3::MAX, Vec3::MIN), |x, y| (x.0.min(y.0), x.1.max(y.1)))
    })
}

/// Moves every vertex; turns the faces around when the matrix mirrors.
pub fn transform(m: &mut MeshData, by: Mat4) {
    m.positions.par_iter_mut().with_min_len(8192).for_each(|p| {
        *p = by.transform_point3(Vec3::from_array(*p)).to_array();
    });
    crate::shapes::transform(m, by);
    if by.determinant() < 0.0
        && let Ok(mut bm) = to_bmesh(m, SelectMode::Vertex)
    {
        let faces: Vec<_> = bm.faces.ids().collect();
        bm.op_call("reverse_faces", |s| s.set_ids("faces", faces));
        *m = from_bmesh(&mut bm, m);
    }
}

/// Back to a mesh, with what a BMesh doesn't keep taken from `old`.
pub fn from_bmesh(bm: &mut BMesh, old: &MeshData) -> MeshData {
    let mut m = bm.to_mesh();
    m.vertex_group_names.clone_from(&old.vertex_group_names);
    m.materials.clone_from(&old.materials);
    m
}

/// What an agent or a person needs to know to judge a mesh.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Report {
    pub vertices: usize,
    pub edges: usize,
    pub faces: usize,
    pub triangles: usize,
    pub quads: usize,
    pub ngons: usize,
    /// Closed, with every edge between exactly two faces that agree on which side is out.
    pub watertight: bool,
    pub boundary_edges: usize,
    pub non_manifold_edges: usize,
    /// Edges whose two faces point opposite ways.
    pub flipped_edges: usize,
    pub loose_vertices: usize,
    pub zero_area_faces: usize,
    /// Of the mesh with its world transform; only when watertight.
    pub volume: Option<f32>,
    pub area: f32,
}

#[must_use]
pub fn report(m: &MeshData, world: Mat4) -> Report {
    let topo = crate::topo::Topo::new(m);
    let (mut boundary, mut bad, mut flipped) = (0, 0, 0);
    for (e, &[a, _]) in m.edges.iter().enumerate() {
        match topo.edge_faces(e) {
            [_] => boundary += 1,
            [f, g] => {
                // In a consistent mesh the two faces run along their edge in opposite directions.
                let starts_at_a = |f: u32| {
                    m.face(f as usize).any(|c| ix(m.corner_edges[c]) == e && m.corner_verts[c] == a)
                };
                if starts_at_a(*f) == starts_at_a(*g) {
                    flipped += 1;
                }
            }
            _ => bad += 1,
        }
    }
    let at = |c: usize| world.transform_point3(Vec3::from_array(m.positions[ix(m.corner_verts[c])]));
    let (mut volume, mut area, mut zero) = (0.0f64, 0.0f64, 0);
    let mut sides = [0usize; 3];
    for f in 0..m.faces_num() {
        let r = m.face(f);
        sides[r.len().saturating_sub(3).min(2)] += 1;
        let first = at(r.start);
        let mut n = Vec3::ZERO;
        for c in r.start + 1..r.end.saturating_sub(1) {
            let (b, d) = (at(c), at(c + 1));
            n += (b - first).cross(d - first);
            volume += f64::from(first.dot(b.cross(d))) / 6.0;
        }
        let face = f64::from(n.length()) / 2.0;
        if face < 1e-12 {
            zero += 1;
        }
        area += face;
    }
    let mut used = vec![false; m.verts_num()];
    m.edges.iter().flatten().for_each(|&v| used[ix(v)] = true);
    let watertight = m.faces_num() > 0 && boundary + bad + flipped == 0;
    let sign = if world.determinant() < 0.0 { -1.0 } else { 1.0 };
    Report {
        vertices: m.verts_num(),
        edges: m.edges.len(),
        faces: m.faces_num(),
        triangles: sides[0],
        quads: sides[1],
        ngons: sides[2],
        watertight,
        boundary_edges: boundary,
        non_manifold_edges: bad,
        flipped_edges: flipped,
        loose_vertices: used.iter().filter(|&&u| !u).count(),
        zero_area_faces: zero,
        volume: watertight.then_some((volume * sign) as f32),
        area: area as f32,
    }
}
