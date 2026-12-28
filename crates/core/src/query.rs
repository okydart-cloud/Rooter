//! Choosing vertices, edges and faces by what they are rather than by their numbers, which change
//! with every edit.

use crate::mesh::{self, Selection, ix};
use crate::scene::SelectMode;
use crate::topo::Topo;
use bmesh::MeshData;
use glam::{Mat3, Mat4, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Replaces the selection.
    #[default]
    Set,
    Add,
    Remove,
    Toggle,
}

/// A direction: a word or a vector.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Direction {
    Named(Side),
    Vector([f32; 3]),
}

/// World directions as seen from the front (-Y looking to +Y).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Top,
    Bottom,
    Front,
    Back,
    Left,
    Right,
}

impl Direction {
    #[must_use]
    pub fn vector(self) -> Vec3 {
        match self {
            Self::Vector(v) => Vec3::from_array(v).normalize_or_zero(),
            Self::Named(Side::Top) => Vec3::Z,
            Self::Named(Side::Bottom) => Vec3::NEG_Z,
            Self::Named(Side::Front) => Vec3::NEG_Y,
            Self::Named(Side::Back) => Vec3::Y,
            Self::Named(Side::Left) => Vec3::NEG_X,
            Self::Named(Side::Right) => Vec3::X,
        }
    }
}

/// A box in world space.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

/// Which elements. Several conditions of the first group add up; `facing`, `inside` and `extreme`
/// then narrow the result (or choose among all faces/vertices when used alone).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Query {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub all: bool,
    /// Indices as `inspect` lists them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub vertices: Vec<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub edges: Vec<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub faces: Vec<u32>,
    /// The edge loop through this edge.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edge_loop: Option<u32>,
    /// The edge ring through this edge.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edge_ring: Option<u32>,
    /// Edges with only one face.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub boundary: bool,
    /// Edges whose faces meet at more than this many degrees.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sharper_than: Option<f32>,
    /// Edges parallel to this direction within 5 degrees.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub along: Option<Direction>,
    /// Faces that face this way (top, bottom, front, back, left, right or a vector).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub facing: Option<Direction>,
    /// How far from `facing` still counts, in degrees. 30 unless given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub angle: Option<f32>,
    /// Only what is wholly inside this world-space box.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inside: Option<Region>,
    /// Only what is furthest in this direction, such as the top face.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extreme: Option<Direction>,
    /// Everything connected to the result.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub linked: bool,
}

impl Query {
    /// The kind of element it talks about, when it is clear.
    #[must_use]
    pub fn implied_mode(&self) -> Option<SelectMode> {
        if !self.faces.is_empty() || self.facing.is_some() {
            Some(SelectMode::Face)
        } else if !self.edges.is_empty()
            || self.edge_loop.is_some()
            || self.edge_ring.is_some()
            || self.boundary
            || self.sharper_than.is_some()
            || self.along.is_some()
        {
            Some(SelectMode::Edge)
        } else if !self.vertices.is_empty() {
            Some(SelectMode::Vertex)
        } else {
            None
        }
    }

    /// The selection it describes.
    pub fn find(&self, m: &MeshData, world: Mat4, mode: SelectMode) -> Result<Selection, String> {
        let mut out = Selection::none(m);
        let mark = |list: &[u32], to: &mut Vec<bool>, what: &str| {
            for &i in list {
                let n = to.len();
                *to.get_mut(i as usize).ok_or_else(|| {
                    format!("there is no {what} {i}: the mesh has {n}, numbered from 0. Numbers change after edits")
                })? = true;
            }
            Ok::<_, String>(())
        };
        mark(&self.vertices, &mut out.verts, "vertex")?;
        mark(&self.edges, &mut out.edges, "edge")?;
        mark(&self.faces, &mut out.faces, "face")?;

        let topo = Topo::new(m);
        let edge = |e: u32| {
            ((e as usize) < m.edges.len()).then_some(e as usize).ok_or_else(|| format!("there is no edge {e}"))
        };
        if let Some(e) = self.edge_loop {
            topo.edge_loop(edge(e)?).into_iter().for_each(|e| out.edges[e as usize] = true);
        }
        if let Some(e) = self.edge_ring {
            topo.edge_ring(edge(e)?).0.into_iter().for_each(|(e, _)| out.edges[e as usize] = true);
        }
        let co = |v: usize| world.transform_point3(Vec3::from_array(m.positions[v]));
        // Normals go to the world by the inverse transpose.
        let normal_m = Mat3::from_mat4(world).inverse().transpose();
        let normals = if self.sharper_than.is_some() || self.facing.is_some() || self.extreme.is_some() {
            mesh::face_normals(m).into_iter().map(|n| (normal_m * n).normalize_or_zero()).collect()
        } else {
            Vec::new()
        };
        if self.boundary {
            (0..m.edges.len()).filter(|&e| topo.edge_faces(e).len() == 1).for_each(|e| out.edges[e] = true);
        }
        if let Some(deg) = self.sharper_than {
            let limit = deg.to_radians().cos();
            for e in 0..m.edges.len() {
                if let [f, g] = topo.edge_faces(e)
                    && normals[*f as usize].dot(normals[*g as usize]) < limit
                {
                    out.edges[e] = true;
                }
            }
        }
        if let Some(d) = self.along {
            let d = d.vector();
            for (e, &[a, b]) in m.edges.iter().enumerate() {
                if (co(ix(b)) - co(ix(a))).normalize_or_zero().dot(d).abs() > 5f32.to_radians().cos() {
                    out.edges[e] = true;
                }
            }
        }

        let first_group = self.implied_mode().is_some() && (self.facing.is_none() || !self.faces.is_empty());
        let kind = self.implied_mode().unwrap_or(mode);
        let narrows = self.facing.is_some() || self.inside.is_some() || self.extreme.is_some();
        if self.all || (!first_group && narrows) {
            match kind {
                SelectMode::Vertex => out.verts.fill(true),
                SelectMode::Edge => out.edges.fill(true),
                SelectMode::Face => out.faces.fill(true),
            }
        } else if !first_group && !self.linked {
            return Err("this selects nothing: give all, vertices, edges, faces, edge_loop, edge_ring, boundary, \
                        sharper_than, along, facing, inside or extreme"
                .into());
        }

        if let Some(d) = self.facing {
            let (d, limit) = (d.vector(), self.angle.unwrap_or(30.0).to_radians().cos());
            for (f, on) in out.faces.iter_mut().enumerate() {
                *on &= normals[f].dot(d) >= limit;
            }
        }
        let ends = |e: usize| m.edges[e].map(ix);
        let corners = |f: usize| m.face(f).map(|c| ix(m.corner_verts[c]));
        if let Some(r) = self.inside {
            let (lo, hi) = (Vec3::from_array(r.min) - 1e-4, Vec3::from_array(r.max) + 1e-4);
            let within = |v: usize| co(v).cmpge(lo).all() && co(v).cmple(hi).all();
            out.verts.iter_mut().enumerate().for_each(|(v, on)| *on &= within(v));
            out.edges.iter_mut().enumerate().for_each(|(e, on)| *on &= ends(e).into_iter().all(within));
            out.faces.iter_mut().enumerate().for_each(|(f, on)| *on &= corners(f).all(within));
        }
        if let Some(d) = self.extreme {
            let d = d.vector();
            let far = |v: usize| co(v).dot(d);
            // By its nearest vertex, so a side face that only touches the top isn't the top.
            let keep = |marks: &mut Vec<bool>, height: &dyn Fn(usize) -> f32| {
                let best = (0..marks.len()).filter(|&i| marks[i]).map(height).fold(f32::MIN, f32::max);
                marks.iter_mut().enumerate().for_each(|(i, on)| *on &= height(i) >= best - 1e-4);
            };
            keep(&mut out.verts, &far);
            keep(&mut out.edges, &|e| ends(e).into_iter().map(far).fold(f32::MAX, f32::min));
            keep(&mut out.faces, &|f| corners(f).map(far).fold(f32::MAX, f32::min));
        }
        // What was named directly in another kind than `kind` counts by its vertices.
        out.flush(m, kind);
        if self.linked {
            if out.is_empty() && !first_group && !narrows {
                out = Selection::of(m);
            }
            topo.grow_linked(&mut out.verts);
            out.flush(m, SelectMode::Vertex);
        }
        Ok(out)
    }
}

/// Mixes a found selection into the one there is.
#[must_use]
pub fn combine(m: &MeshData, old: &Selection, found: &Selection, action: Action, mode: SelectMode) -> Selection {
    if action == Action::Set {
        return found.clone();
    }
    let mix = |a: &[bool], b: &[bool]| -> Vec<bool> {
        a.iter()
            .zip(b)
            .map(|(&a, &b)| match action {
                Action::Set => b,
                Action::Add => a | b,
                Action::Remove => a & !b,
                Action::Toggle => a ^ b,
            })
            .collect()
    };
    let mut out = Selection {
        verts: mix(&old.verts, &found.verts),
        edges: mix(&old.edges, &found.edges),
        faces: mix(&old.faces, &found.faces),
    };
    out.flush(m, mode);
    out
}
