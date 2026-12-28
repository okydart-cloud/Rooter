//! Shapes of a mesh: ways it can change its form while its faces stay the same, such as a smile or a
//! closed eye. Each is an attribute that says how far every vertex moves when the shape is fully on, so
//! edits carry it along like any other attribute. How much each is on belongs to the object.

use blenkernel::attribute_storage::{AttrData, AttrDomain, AttrValues, Attribute};
use bmesh::MeshData;
use glam::{Mat3, Mat4, Vec3};
use rayon::prelude::*;
use std::borrow::Cow;
use std::collections::BTreeMap;

const PREFIX: &str = "shape:";
/// Where the vertices were when the making of a shape began; after it comes the name of the shape.
const REST: &str = ".rest:";
/// How far they have moved when a shape is half on, for one that doesn't go straight.
const HALF: &str = ".half:";

type V3 = [f32; 3];

fn key(name: &str) -> String {
    format!("{PREFIX}{name}")
}

fn half_key(name: &str) -> String {
    format!("{HALF}{name}")
}

fn ours(name: &str) -> bool {
    [PREFIX, REST, HALF].iter().any(|p| name.starts_with(p))
}

/// The names of the shapes, in the order they were made.
pub fn names(m: &MeshData) -> impl Iterator<Item = &str> {
    m.attributes.iter().filter_map(|a| a.name.strip_prefix(PREFIX))
}

#[must_use]
pub fn has(m: &MeshData, name: &str) -> bool {
    names(m).any(|n| n == name)
}

fn values<'a>(m: &'a MeshData, attribute: &str) -> Option<Cow<'a, [V3]>> {
    let n = m.verts_num();
    match &m.attributes.lookup(attribute)?.data {
        AttrData::Array(AttrValues::Float3(v)) if v.len() == n => Some(Cow::Borrowed(v)),
        AttrData::Single(AttrValues::Float3(v)) => Some(Cow::Owned(vec![*v.first()?; n])),
        _ => None,
    }
}

/// How far each vertex moves when a shape is fully on.
#[must_use]
pub fn offsets<'a>(m: &'a MeshData, name: &str) -> Option<Cow<'a, [V3]>> {
    values(m, &key(name))
}

fn put(m: &mut MeshData, attribute: String, values: Vec<V3>) {
    let data = AttrData::Array(AttrValues::Float3(Cow::Owned(values)));
    match m.attributes.lookup_mut(&attribute) {
        // In place, so that the shapes keep their order.
        Some(a) => a.data = data,
        None => {
            m.attributes.add(Attribute { name: attribute, domain: AttrDomain::Point, data });
        }
    }
}

/// Stores a shape that goes straight from off to on.
pub fn set(m: &mut MeshData, name: &str, offsets: Vec<V3>) {
    m.attributes.remove(&half_key(name));
    put(m, key(name), offsets);
}

/// Where a shape is when it is half on, if it doesn't go straight: an eyelid goes around the eye.
#[must_use]
pub fn half<'a>(m: &'a MeshData, name: &str) -> Option<Cow<'a, [V3]>> {
    values(m, &half_key(name))
}

pub fn set_half(m: &mut MeshData, name: &str, offsets: Vec<V3>) {
    put(m, half_key(name), offsets);
}

pub fn remove(m: &mut MeshData, name: &str) -> bool {
    m.attributes.remove(&half_key(name));
    m.attributes.remove(&key(name)).is_some()
}

pub fn rename(m: &mut MeshData, old: &str, new: &str) -> bool {
    m.attributes.rename(&half_key(old), &half_key(new));
    m.attributes.rename(&key(old), &key(new))
}

/// The shape that is being made: until it is done, the mesh itself has its form.
#[must_use]
pub fn making(m: &MeshData) -> Option<&str> {
    m.attributes.iter().find_map(|a| a.name.strip_prefix(REST))
}

/// Begins to make a shape, or to change one that is there. The mesh takes its form.
pub fn begin(m: &mut MeshData, name: &str) {
    let rest = m.positions.clone();
    if let Some(d) = offsets(m, name).map(Cow::into_owned) {
        m.positions.par_iter_mut().zip(&d).with_min_len(8192).for_each(|(p, d)| add(p, d, 1.0));
    }
    put(m, format!("{REST}{name}"), rest);
}

/// Ends the making: what was moved since is the shape, and the mesh goes back. Without `keep` the shape
/// stays what it was. Returns its name.
pub fn end(m: &mut MeshData, keep: bool) -> Option<String> {
    let name = making(m)?.to_owned();
    let at = format!("{REST}{name}");
    let rest = values(m, &at).map(Cow::into_owned);
    m.attributes.remove(&at);
    let rest = rest?;
    let now = std::mem::replace(&mut m.positions, rest);
    if keep {
        let moved: Vec<V3> = now.iter().zip(&m.positions).map(|(a, b)| minus(a, b)).collect();
        // Half way it moves by half of what is new.
        let half = half(m, &name).zip(offsets(m, &name)).map(|(h, old)| {
            h.iter().zip(old.iter().zip(&moved)).map(|(h, (a, b))| [0, 1, 2].map(|i| h[i] + (b[i] - a[i]) / 2.0)).collect()
        });
        set(m, &name, moved);
        if let Some(h) = half {
            set_half(m, &name, h);
        }
    }
    Some(name)
}

fn minus(a: &V3, b: &V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(p: &mut V3, d: &V3, k: f32) {
    for i in 0..3 {
        p[i] += d[i] * k;
    }
}

/// Whether a value is worth its work.
fn on(v: f32) -> bool {
    v.abs() > 1e-5
}

/// The mesh with its shapes on by so much and without the shapes themselves, which nothing after this
/// needs. `None` when there is nothing to do: no shape is on.
#[must_use]
pub fn posed(m: &MeshData, values: &BTreeMap<String, f32>) -> Option<MeshData> {
    let making = making(m);
    let list: Vec<(Cow<'_, [V3]>, f32)> = values
        .iter()
        // The one that is being made is in the mesh already.
        .filter(|(n, v)| on(**v) && making != Some(n))
        .filter_map(|(n, v)| Some((offsets(m, n)?, half(m, n), *v)))
        .flat_map(|(full, half, v)| match half {
            // The curve through nothing, half way and all of it.
            Some(h) => [Some((full, v * (2.0 * v - 1.0))), Some((h, 4.0 * v * (1.0 - v)))],
            None => [Some((full, v)), None],
        })
        .flatten()
        .collect();
    if list.is_empty() {
        return None;
    }
    let mut out = bare(m);
    out.positions.par_chunks_mut(4096).enumerate().for_each(|(i, part)| {
        for (d, k) in &list {
            part.iter_mut().zip(&d[i * 4096..]).for_each(|(p, d)| add(p, d, *k));
        }
    });
    Some(out)
}

/// The mesh without its shapes.
#[must_use]
pub fn bare(m: &MeshData) -> MeshData {
    let mut out = MeshData {
        positions: m.positions.clone(),
        edges: m.edges.clone(),
        face_offsets: m.face_offsets.clone(),
        corner_verts: m.corner_verts.clone(),
        corner_edges: m.corner_edges.clone(),
        attributes: Default::default(),
        vert_data: m.vert_data.clone(),
        edge_data: m.edge_data.clone(),
        face_data: m.face_data.clone(),
        corner_data: m.corner_data.clone(),
        act_face: m.act_face,
        mselect: m.mselect.clone(),
        active_uv_map: m.active_uv_map.clone(),
        default_uv_map: m.default_uv_map.clone(),
        active_color: m.active_color.clone(),
        default_color: m.default_color.clone(),
        uv_select_sync_valid: m.uv_select_sync_valid,
        vertex_group_names: m.vertex_group_names.clone(),
        materials: m.materials.clone(),
    };
    for a in m.attributes.iter().filter(|a| !ours(&a.name)) {
        out.attributes.add(a.clone());
    }
    out
}

/// Turns and scales the shapes along with a mesh that is moved.
pub fn transform(m: &mut MeshData, by: Mat4) {
    let turn = Mat3::from_mat4(by);
    let n = m.verts_num();
    for a in m.attributes.iter_mut() {
        if !ours(&a.name) {
            continue;
        }
        let rest = a.name.starts_with(REST);
        if let AttrData::Array(AttrValues::Float3(v)) | AttrData::Single(AttrValues::Float3(v)) = &mut a.data
            && v.len() <= n
        {
            v.to_mut().par_iter_mut().with_min_len(8192).for_each(|d| {
                let d0 = Vec3::from_array(*d);
                *d = if rest { by.transform_point3(d0) } else { turn * d0 }.to_array();
            });
        }
    }
}

/// Carries the shapes of a mesh over to what something made of it: `make` is asked for the result with
/// each shape fully on, and the difference is the new shape. Where a result has other vertices, that
/// shape is left out. Returns the names of those.
pub fn carry(from: &MeshData, to: &mut MeshData, make: impl Fn(&BTreeMap<String, f32>) -> Option<MeshData>) -> Vec<String> {
    let mut lost = Vec::new();
    for name in names(from) {
        let moved = |v: f32, to: &MeshData| -> Option<Vec<V3>> {
            let r = make(&BTreeMap::from([(name.to_owned(), v)])).filter(|r| r.verts_num() == to.verts_num())?;
            Some(r.positions.iter().zip(&to.positions).map(|(a, b)| minus(a, b)).collect())
        };
        let Some(d) = moved(1.0, to) else {
            lost.push(name.to_owned());
            continue;
        };
        let h = half(from, name).and_then(|_| moved(0.5, to));
        set(to, name, d);
        if let Some(h) = h {
            set_half(to, name, h);
        }
    }
    lost
}
