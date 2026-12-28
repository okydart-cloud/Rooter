//! What the mesh commands do. A mesh comes in and a new one goes out; the work on the topology is
//! done by the kernel's port of Blender's BMesh operators.

use crate::command::{DeleteKind, MeshOp};
use crate::mesh::{self, Selection, ix};
use crate::modifier::Axis;
use crate::query::{self, Query, Side};
use crate::scene::{SelectMode, euler_quat};
use crate::topo::Topo;
use bmesh::bmesh_class::{BM_EDGE, BM_ELEM_SELECT, BM_FACE, BM_VERT};
use bmesh::bmesh_error::ErrorLevel;
use bmesh::bmesh_operators::{MapValue, SlotMap, Slots};
use bmesh::{BMOperator, BMesh, EdgeId, Elem, FaceId, MeshData, VertId};
use glam::{Mat3, Mat4, Vec3};
use rayon::prelude::*;

const ALL: u8 = BM_VERT | BM_EDGE | BM_FACE;
/// Quads and rounds larger than this are surely a mistake, and would freeze the program.
const MAX_CUTS: u32 = 500;

/// Where a mesh command works.
pub struct Place {
    pub world: Mat4,
    pub mode: SelectMode,
}

impl Place {
    /// A world direction and length in the object's space.
    fn local_vector(&self, v: Vec3) -> Vec3 {
        Mat3::from_mat4(self.world).inverse() * v
    }

    fn local_point(&self, p: Vec3) -> Vec3 {
        self.world.inverse().transform_point3(p)
    }

    /// The world normal of a local one.
    fn world_normal(&self, n: Vec3) -> Vec3 {
        (Mat3::from_mat4(self.world).inverse().transpose() * n).normalize_or_zero()
    }
}

/// Runs a kernel operator and turns its errors into ours.
fn call(bm: &mut BMesh, name: &str, set: impl FnOnce(&mut Slots)) -> Result<BMOperator, String> {
    let op = bm.op_call(name, set).ok_or_else(|| format!("the kernel has no operator {name}"))?;
    while let Some(e) = bm.error_pop() {
        if matches!(e.level, ErrorLevel::Fatal | ErrorLevel::Cancel) {
            return Err(e.msg);
        }
    }
    Ok(op)
}

fn picked(bm: &BMesh, kinds: u8) -> Vec<Elem> {
    bm.elems_with_hflag(kinds, BM_ELEM_SELECT, true)
}

fn verts(bm: &BMesh) -> Vec<VertId> {
    picked(bm, BM_VERT).into_iter().filter_map(Elem::vert).collect()
}
fn edges(bm: &BMesh) -> Vec<EdgeId> {
    picked(bm, BM_EDGE).into_iter().filter_map(Elem::edge).collect()
}
fn faces(bm: &BMesh) -> Vec<FaceId> {
    picked(bm, BM_FACE).into_iter().filter_map(Elem::face).collect()
}

/// Selects these and nothing else.
fn select(bm: &mut BMesh, elems: &[Elem]) {
    bm.elem_hflag_disable_all(ALL, BM_ELEM_SELECT, false);
    for &e in elems {
        if bm.contains(e) {
            bm.elem_select_set(e, true);
        }
    }
}

fn need<T>(list: Vec<T>, what: &str) -> Result<Vec<T>, String> {
    if list.is_empty() {
        Err(format!("no {what} selected. Select some first, or say which with \"on\""))
    } else {
        Ok(list)
    }
}

fn shift(bm: &mut BMesh, list: &[Elem], by: Vec3) {
    for v in list.iter().filter_map(|e| e.vert()) {
        let co = Vec3::from_array(bm.verts[v].co) + by;
        bm.verts[v].co = co.to_array();
    }
}

/// The average normal of the selection in the world, by its faces or else its vertices.
#[must_use]
pub fn selection_normal(m: &MeshData, sel: &Selection, place: &Place) -> Vec3 {
    let n = mesh::face_normals(m);
    let mut sum: Vec3 = sel.faces.iter().zip(&n).filter(|(s, _)| **s).map(|(_, n)| *n).sum();
    if sum.length() < 1e-4 && !sel.faces.contains(&true) {
        let vn = m.as_mesh().vert_normals();
        sum = sel.verts.iter().zip(vn).filter(|(s, _)| **s).map(|(_, n)| Vec3::from_array(n)).sum();
    }
    place.world_normal(sum.normalize_or_zero())
}

/// The middle of the box around the selected vertices, in the world.
#[must_use]
pub fn selection_center(m: &MeshData, sel: &Selection, world: Mat4) -> Option<Vec3> {
    let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
    for (p, _) in m.positions.iter().zip(&sel.verts).filter(|(_, s)| **s) {
        let p = world.transform_point3(Vec3::from_array(*p));
        lo = lo.min(p);
        hi = hi.max(p);
    }
    (lo.x <= hi.x).then_some((lo + hi) / 2.0)
}

/// The matrix of a move, turn and scale around a point.
#[must_use]
pub fn around(point: Vec3, translate: Vec3, rotate: Vec3, scale: Vec3) -> Mat4 {
    Mat4::from_translation(point + translate)
        * Mat4::from_quat(euler_quat(rotate))
        * Mat4::from_scale(scale)
        * Mat4::from_translation(-point)
}

/// Selects by `on`. The mode the query implies replaces the scene's.
pub fn select_on(m: &mut MeshData, place: &mut Place, on: &Query, action: query::Action) -> Result<(), String> {
    if let Some(mode) = on.implied_mode() {
        place.mode = mode;
    }
    let found = on.find(m, place.world, place.mode)?;
    let old = Selection::of(m);
    if found.is_empty() && action != query::Action::Remove {
        return Err("\"on\" matches nothing on this mesh".into());
    }
    query::combine(m, &old, &found, action, place.mode).store(m);
    Ok(())
}

/// Commands that only read and write the arrays, without a BMesh. `None` when it isn't one of them.
fn simple(m: &MeshData, place: &Place, op: &MeshOp) -> Option<Result<MeshData, String>> {
    let sel = Selection::of(m);
    let out = |s: Selection| {
        let mut m = m.clone();
        s.store(&mut m);
        m
    };
    let some = |sel: &Selection| {
        if sel.is_empty() { Err("nothing is selected. Select something first, or say what with \"on\"".to_owned()) } else { Ok(()) }
    };
    Some(match op {
        MeshOp::SelectElements { .. } => Ok(m.clone()),
        MeshOp::DeselectElements {} => Ok(out(Selection::none(m))),
        MeshOp::InvertElements {} => {
            let mut s = sel;
            let list = match place.mode {
                SelectMode::Vertex => &mut s.verts,
                SelectMode::Edge => &mut s.edges,
                SelectMode::Face => &mut s.faces,
            };
            list.iter_mut().for_each(|b| *b = !*b);
            s.flush(m, place.mode);
            Ok(out(s))
        }
        MeshOp::GrowElements { shrink } => {
            // Faces that touch: by a vertex when growing; when shrinking those with a vertex outside go.
            let mut s = sel.clone();
            if place.mode == SelectMode::Face {
                let mut outside = vec![false; m.verts_num()];
                for f in 0..m.faces_num() {
                    if !sel.faces[f] {
                        m.face(f).for_each(|c| outside[ix(m.corner_verts[c])] = true);
                    }
                }
                for f in 0..m.faces_num() {
                    let mut corners = m.face(f).map(|c| ix(m.corner_verts[c]));
                    s.faces[f] =
                        if *shrink { sel.faces[f] && !corners.any(|v| outside[v]) } else { corners.any(|v| sel.verts[v]) };
                }
            } else {
                for &[a, b] in &m.edges {
                    let (a, b) = (ix(a), ix(b));
                    if sel.verts[a] != sel.verts[b] {
                        s.verts[a] = !shrink;
                        s.verts[b] = !shrink;
                    }
                }
                s.flush(m, SelectMode::Vertex);
            }
            s.flush(m, place.mode);
            Ok(out(s))
        }
        MeshOp::MoveElements { translate, rotate, scale, around: point } => some(&sel).map(|()| {
            let mut m = m.clone();
            let center = point.map(Vec3::from_array).or_else(|| selection_center(&m, &sel, place.world)).unwrap_or_default();
            let by = around(center, (*translate).into(), (*rotate).into(), (*scale).into());
            let local = place.world.inverse() * by * place.world;
            for (p, _) in m.positions.iter_mut().zip(&sel.verts).filter(|(_, s)| **s) {
                *p = local.transform_point3(Vec3::from_array(*p)).to_array();
            }
            m
        }),
        MeshOp::Inflate { distance } => some(&sel).map(|()| {
            let mut m = m.clone();
            let normals = m.as_mesh().vert_normals();
            for (v, p) in m.positions.iter_mut().enumerate().filter(|(v, _)| sel.verts[*v]) {
                let by = place.local_vector(place.world_normal(Vec3::from_array(normals[v])) * *distance);
                *p = (Vec3::from_array(*p) + by).to_array();
            }
            m
        }),
        MeshOp::ToSphere { factor } => some(&sel).map(|()| {
            let mut m = m.clone();
            let picked: Vec<usize> = (0..m.verts_num()).filter(|&v| sel.verts[v]).collect();
            let n = picked.len() as f32;
            let center = picked.iter().map(|&v| Vec3::from_array(m.positions[v])).sum::<Vec3>() / n;
            let radius = picked.iter().map(|&v| Vec3::from_array(m.positions[v]).distance(center)).sum::<f32>() / n;
            for v in picked {
                let p = Vec3::from_array(m.positions[v]);
                let on = center + (p - center).normalize_or_zero() * radius;
                m.positions[v] = p.lerp(on, *factor).to_array();
            }
            m
        }),
        MeshOp::SetVertices { vertices, positions } => {
            if vertices.len() != positions.len() {
                return Some(Err(format!("{} vertices but {} positions", vertices.len(), positions.len())));
            }
            let mut m = m.clone();
            let n = m.verts_num();
            for (&v, p) in vertices.iter().zip(positions) {
                if !p.iter().all(|x| x.is_finite()) {
                    return Some(Err(format!("the position of vertex {v} is not finite")));
                }
                match m.positions.get_mut(v as usize) {
                    Some(at) => *at = *p,
                    None => return Some(Err(format!("there is no vertex {v}: the mesh has {n}"))),
                }
            }
            Ok(m)
        }
        MeshOp::Paint { color, strength, points, radius, hardness } => {
            let color = match color.linear() {
                Ok(c) => c,
                Err(e) => return Some(Err(e)),
            };
            let mut how = vec![0.0f32; m.verts_num()];
            if points.is_empty() {
                if let Err(e) = some(&sel) {
                    return Some(Err(e));
                }
                how.iter_mut().zip(&sel.verts).filter(|(_, s)| **s).for_each(|(h, _)| *h = 1.0);
            } else {
                let Some(r) = radius.filter(|r| r.is_finite() && *r > 0.0) else {
                    return Some(Err("a brush with \"points\" needs a \"radius\" above 0".into()));
                };
                let path: Vec<Vec3> = points.iter().map(|p| Vec3::from_array(*p)).collect();
                let hard = hardness.clamp(0.0, 0.99);
                how.par_iter_mut().zip(&m.positions).with_min_len(1024).for_each(|(h, p)| {
                    let p = place.world.transform_point3(Vec3::from_array(*p));
                    let far = |a: Vec3, b: Vec3| {
                        let ab = b - a;
                        let t = ((p - a).dot(ab) / ab.length_squared().max(1e-12)).clamp(0.0, 1.0);
                        p.distance(a + ab * t)
                    };
                    let d = match path.as_slice() {
                        [one] => p.distance(*one),
                        _ => path.windows(2).map(|w| far(w[0], w[1])).fold(f32::MAX, f32::min),
                    };
                    let t = ((1.0 - d / r) / (1.0 - hard)).clamp(0.0, 1.0);
                    *h = t * t * (3.0 - 2.0 * t);
                });
            }
            let mut m = m.clone();
            let mut paint = mesh::colors(&m).unwrap_or_else(|| vec![[0; 4]; m.verts_num()]);
            for (c, h) in paint.iter_mut().zip(how) {
                *c = cover(*c, color, h * strength.clamp(0.0, 1.0));
            }
            mesh::set_colors(&mut m, paint);
            Ok(m)
        }
        MeshOp::SetColors { vertices, colors } => {
            let n = m.verts_num();
            let all = vertices.is_empty();
            let want = if all { n } else { vertices.len() };
            if colors.len() != want {
                return Some(Err(format!("{want} vertices but {} colors", colors.len())));
            }
            let mut m = m.clone();
            let mut paint = mesh::colors(&m).unwrap_or_else(|| vec![[0; 4]; n]);
            for (i, c) in colors.iter().enumerate() {
                let v = if all { i } else { vertices[i] as usize };
                let Some(at) = paint.get_mut(v) else {
                    return Some(Err(format!("there is no vertex {v}: the mesh has {n}")));
                };
                *at = match c.paint() {
                    Ok(c) => c,
                    Err(e) => return Some(Err(e)),
                };
            }
            mesh::set_colors(&mut m, paint);
            Ok(m)
        }
        MeshOp::SetThickness { radius } => some(&sel).map(|()| {
            let mut m = m.clone();
            let mut all = mesh::radii(&m).unwrap_or_else(|| vec![0.0; m.verts_num()]);
            all.iter_mut().zip(&sel.verts).filter(|(_, s)| **s).for_each(|(r, _)| *r = radius.max(0.0));
            mesh::set_radii(&mut m, all);
            m
        }),
        MeshOp::ShadeElements { smooth } => {
            if !sel.faces.contains(&true) {
                return Some(Err("no faces selected".into()));
            }
            let mut m = m.clone();
            let mut flat = mesh::bools(&m, mesh::SHARP_FACE, m.faces_num());
            flat.iter_mut().zip(&sel.faces).filter(|(_, s)| **s).for_each(|(f, _)| *f = !smooth);
            mesh::set_bools(&mut m, mesh::SHARP_FACE, blenkernel::attribute_storage::AttrDomain::Face, &flat);
            Ok(m)
        }
        _ => return None,
    })
}

/// Paint over paint. Nothing under it is the colour of the material, which shows as far as nothing covers it.
fn cover(old: [u8; 4], color: [f32; 3], how: f32) -> [u8; 4] {
    if how <= 0.0 {
        return old;
    }
    let was = f32::from(old[3]) / 255.0;
    let alpha = how + was * (1.0 - how);
    let mix = |i: usize| {
        let under = crate::command::to_linear(f32::from(old[i]) / 255.0);
        let c = (color[i] * how + under * was * (1.0 - how)) / alpha;
        (crate::command::to_srgb(c.clamp(0.0, 1.0)) * 255.0).round() as u8
    };
    [mix(0), mix(1), mix(2), (alpha * 255.0).round() as u8]
}

/// Runs a mesh command. Those that involve other objects (separate, materials) are in `exec`.
pub fn run(m: &MeshData, place: &Place, op: &MeshOp) -> Result<MeshData, String> {
    if let Some(done) = simple(m, place, op) {
        return done;
    }
    let mut bm = mesh::to_bmesh(m, place.mode)?;
    let bm = &mut bm;
    match op {
        MeshOp::Extrude { distance, offset, individual } => {
            let by = |n: Vec3| place.local_vector(place.world_normal(n) * *distance);
            let picked_faces = faces(bm);
            if *individual && !picked_faces.is_empty() {
                let op = call(bm, "extrude_discrete_faces", |s| s.set_ids("faces", picked_faces))?;
                let new = op.slots_out.elems("faces.out").to_vec();
                for f in new.iter().filter_map(|e| e.face()) {
                    let move_by = match offset {
                        Some(o) => place.local_vector((*o).into()),
                        None => by(Vec3::from_array(bm.faces[f].no)),
                    };
                    let around: Vec<Elem> = bm.verts_of_face(f).map(Elem::from).collect();
                    shift(bm, &around, move_by);
                }
                select(bm, &new);
            } else {
                let sel = Selection::of(m);
                let move_by = match offset {
                    Some(o) => place.local_vector((*o).into()),
                    None => {
                        let n = selection_normal(m, &sel, place);
                        if n == Vec3::ZERO {
                            return Err("the selected faces have no common direction: give \"offset\", or use \"individual\"".into());
                        }
                        place.local_vector(n * *distance)
                    }
                };
                let new = if !picked_faces.is_empty() {
                    let geom = picked(bm, ALL);
                    call(bm, "extrude_face_region", |s| s.set_elems("geom", geom))?.slots_out.elems("geom.out").to_vec()
                } else if let picked_edges @ [_, ..] = edges(bm).as_slice() {
                    let list = picked_edges.to_vec();
                    let out = call(bm, "extrude_edge_only", |s| s.set_ids("edges", list))?;
                    // Only the far side moves and stays selected, not the new faces' near edges.
                    out.slots_out.elems("geom.out").iter().copied().filter(|e| e.face().is_none()).collect()
                } else {
                    let list = need(verts(bm), "vertices, edges or faces")?;
                    let out = call(bm, "extrude_vert_indiv", |s| s.set_ids("verts", list))?;
                    out.slots_out.elems("verts.out").to_vec()
                };
                shift(bm, &new, move_by);
                select(bm, &new);
            }
        }
        MeshOp::Inset { thickness, depth, individual } => {
            let list = need(faces(bm), "faces")?;
            let name = if *individual { "inset_individual" } else { "inset_region" };
            call(bm, name, |s| {
                s.set_ids("faces", list.clone());
                s.set_float("thickness", *thickness);
                s.set_float("depth", *depth);
                s.set_bool("use_even_offset", true);
                s.set_bool("use_interpolate", true);
                if !individual {
                    s.set_bool("use_boundary", true);
                }
            })?;
            let inner: Vec<Elem> = list.into_iter().map(Elem::from).collect();
            select(bm, &inner);
        }
        MeshOp::Bevel { width, segments, profile, vertices } => {
            if *width <= 0.0 {
                return Err("bevel needs a \"width\" above 0".into());
            }
            let geom = if *vertices { picked(bm, BM_VERT) } else { picked(bm, BM_VERT | BM_EDGE) };
            if *vertices {
                need(verts(bm), "vertices")?;
            } else {
                need(edges(bm), "edges")?;
            }
            let out = call(bm, "bevel", |s| {
                s.set_elems("geom", geom);
                s.set_float("offset", *width);
                s.set_int("segments", segments.clamp(&1, &MAX_CUTS).cast_signed());
                s.set_float("profile", *profile);
                s.set_enum("affect", if *vertices { "VERTICES" } else { "EDGES" });
                s.set_bool("clamp_overlap", true);
                s.set_int("material", -1);
                s.set_bool("loop_slide", true);
                s.set_float("spread", 0.1);
            })?;
            let mut new = out.slots_out.elems("faces.out").to_vec();
            if new.is_empty() {
                new = out.slots_out.elems("edges.out").to_vec();
            }
            select(bm, &new);
        }
        MeshOp::Subdivide { cuts, smooth } => {
            let list = need(edges(bm), "edges")?;
            let grown = f64::from(cuts + 1).powi(2) * faces(bm).len() as f64;
            if *cuts > 100 || grown > 20e6 {
                return Err(format!("{cuts} cuts here would make about {grown:.0} faces; use fewer"));
            }
            let out = call(bm, "subdivide_edges", |s| {
                s.set_ids("edges", list);
                s.set_int("cuts", (*cuts).max(1).cast_signed());
                s.set_float("smooth", *smooth);
                s.set_enum("smooth_falloff", "INVERSE_SQUARE");
                s.set_enum("quad_corner_type", "STRAIGHT_CUT");
                s.set_bool("use_grid_fill", true);
            })?;
            for &e in out.slots_out.elems("geom_inner.out") {
                bm.elem_select_set(e, true);
            }
            bm.select_flush_from_verts(true);
        }
        MeshOp::LoopCut { edge, cuts, slide } => {
            let start = match edge {
                Some(e) if (*e as usize) < m.edges.len() => *e as usize,
                Some(e) => return Err(format!("there is no edge {e}: the mesh has {}", m.edges.len())),
                None => {
                    let sel = Selection::of(m).edges;
                    sel.iter().position(|&s| s).ok_or("say which \"edge\" to cut across, or select one")?
                }
            };
            let (ring, _) = Topo::new(m).edge_ring(start);
            if ring.len() < 2 {
                return Err(format!("edge {start} is on no quad, so there is no ring to cut"));
            }
            let ids: Vec<EdgeId> = bm.edges.ids().collect();
            let vert_ids: Vec<VertId> = bm.verts.ids().collect();
            let t = (slide.clamp(-0.999, 0.999) + 1.0) / 2.0;
            let mut percents = SlotMap::default();
            if *cuts == 1 && *slide != 0.0 {
                for (e, [a, _]) in &ring {
                    let id = ids[*e as usize];
                    let along = bm.edges[id].v1 == vert_ids[*a];
                    percents.insert(id, MapValue::Float(if along { t } else { 1.0 - t }));
                }
            }
            let list: Vec<EdgeId> = ring.iter().map(|(e, _)| ids[*e as usize]).collect();
            let out = call(bm, "subdivide_edges", |s| {
                s.set_ids("edges", list);
                s.set_int("cuts", (*cuts).clamp(1, MAX_CUTS).cast_signed());
                s.set_enum("quad_corner_type", "PATH");
                s.set_bool("use_single_edge", true);
                s.set_map("edge_percents", percents);
            })?;
            let new: Vec<Elem> = out.slots_out.edges("geom_inner.out").into_iter().map(Elem::from).collect();
            select(bm, &new);
        }
        MeshOp::DeleteElements { what } => {
            let (geom, context) = match what {
                DeleteKind::Vertices => (picked(bm, BM_VERT), "VERTS"),
                DeleteKind::Edges => (picked(bm, BM_EDGE), "EDGES"),
                DeleteKind::Faces => (picked(bm, BM_FACE), "FACES"),
                DeleteKind::OnlyFaces => (picked(bm, BM_FACE), "FACES_ONLY"),
            };
            let geom = need(geom, "elements of that kind")?;
            call(bm, "delete", |s| {
                s.set_elems("geom", geom);
                s.set_enum("context", context);
            })?;
        }
        MeshOp::Dissolve {} => match place.mode {
            SelectMode::Vertex => {
                let list = need(verts(bm), "vertices")?;
                call(bm, "dissolve_verts", |s| s.set_ids("verts", list))?;
            }
            SelectMode::Edge => {
                let list = need(edges(bm), "edges")?;
                call(bm, "dissolve_edges", |s| {
                    s.set_ids("edges", list);
                    s.set_bool("use_verts", true);
                    s.set_float("angle_threshold", std::f32::consts::PI);
                })?;
            }
            SelectMode::Face => {
                let list = need(faces(bm), "faces")?;
                call(bm, "dissolve_faces", |s| s.set_ids("faces", list))?;
            }
        },
        MeshOp::Merge { distance } => {
            let list = need(verts(bm), "vertices")?;
            match distance {
                Some(d) => {
                    call(bm, "remove_doubles", |s| {
                        s.set_ids("verts", list);
                        s.set_float("dist", *d);
                    })?;
                }
                None => {
                    let n = list.len() as f32;
                    let co = list.iter().map(|&v| Vec3::from_array(bm.verts[v].co)).sum::<Vec3>() / n;
                    call(bm, "pointmerge", |s| {
                        s.set_ids("verts", list);
                        s.set_vec("merge_co", co.to_array());
                    })?;
                }
            }
        }
        MeshOp::Fill {} => {
            need(verts(bm), "vertices or edges")?;
            let geom = picked(bm, ALL);
            let out = call(bm, "contextual_create", |s| s.set_elems("geom", geom))?;
            let mut new = out.slots_out.elems("faces.out").to_vec();
            new.extend(out.slots_out.elems("edges.out"));
            if new.is_empty() {
                return Err("nothing could be made from the selection: select 2 vertices, a face's corners or a closed border".into());
            }
            select(bm, &new);
        }
        MeshOp::GridFill {} => {
            let list = need(edges(bm), "edges")?;
            let out = call(bm, "grid_fill", |s| s.set_ids("edges", list))?;
            let new = need(out.slots_out.elems("faces.out").to_vec(), "border that a grid fits in")?;
            select(bm, &new);
        }
        MeshOp::Bridge { twist } => {
            let gone = faces(bm);
            let list: Vec<EdgeId> = if gone.is_empty() {
                need(edges(bm), "edge loops")?
            } else {
                edges(bm)
                    .into_iter()
                    .filter(|&e| bm.faces_of_edge(e).filter(|&f| bm.faces[f].test(BM_ELEM_SELECT)).count() == 1)
                    .collect()
            };
            if !gone.is_empty() {
                call(bm, "delete", |s| {
                    s.set_ids("geom", gone);
                    s.set_enum("context", "FACES_KEEP_BOUNDARY");
                })?;
            }
            let out = call(bm, "bridge_loops", |s| {
                s.set_ids("edges", list);
                s.set_int("twist_offset", *twist);
                s.set_float("merge_factor", 0.5);
            })?;
            let new = need(out.slots_out.elems("faces.out").to_vec(), "two edge loops to join")?;
            select(bm, &new);
        }
        MeshOp::FlipNormals {} | MeshOp::RecalcNormals {} => {
            let list = need(faces(bm), "faces")?;
            let name = if matches!(op, MeshOp::FlipNormals {}) { "reverse_faces" } else { "recalc_face_normals" };
            call(bm, name, |s| s.set_ids("faces", list))?;
        }
        MeshOp::Triangulate {} => {
            let list = need(faces(bm), "faces")?;
            call(bm, "triangulate", |s| s.set_ids("faces", list))?;
        }
        MeshOp::TrisToQuads {} => {
            let list = need(faces(bm), "faces")?;
            call(bm, "join_triangles", |s| {
                s.set_ids("faces", list);
                s.set_bool("cmp_sharp", true);
                s.set_bool("cmp_materials", true);
                s.set_float("angle_face_threshold", 40f32.to_radians());
                s.set_float("angle_shape_threshold", 40f32.to_radians());
            })?;
        }
        MeshOp::Poke { offset } => {
            let list = need(faces(bm), "faces")?;
            let out = call(bm, "poke", |s| {
                s.set_ids("faces", list);
                s.set_float("offset", *offset);
            })?;
            let new = out.slots_out.elems("verts.out").to_vec();
            select(bm, &new);
        }
        MeshOp::Bisect { point, normal, clear_outer, clear_inner, fill } => {
            need(verts(bm), "elements")?;
            let geom = picked(bm, ALL);
            let co = place.local_point((*point).into());
            // A plane's normal goes to local space by the transpose.
            let no = (Mat3::from_mat4(place.world).transpose() * Vec3::from_array(*normal)).normalize_or_zero();
            if no == Vec3::ZERO {
                return Err("\"normal\" has no direction".into());
            }
            let out = call(bm, "bisect_plane", |s| {
                s.set_elems("geom", geom);
                s.set_float("dist", 1e-4);
                s.set_vec("plane_co", co.to_array());
                s.set_vec("plane_no", no.to_array());
                s.set_bool("clear_outer", *clear_outer);
                s.set_bool("clear_inner", *clear_inner);
            })?;
            let cut = out.slots_out.elems("geom_cut.out").to_vec();
            if cut.is_empty() {
                return Err("the plane doesn't cross the selection".into());
            }
            let rim: Vec<EdgeId> = cut.iter().filter_map(|e| e.edge()).collect();
            if *fill && !rim.is_empty() {
                let normal = if *clear_outer { no } else { -no };
                let made = call(bm, "holes_fill", |s| s.set_ids("edges", rim))?;
                for f in made.slots_out.faces("faces.out") {
                    if Vec3::from_array(bm.faces[f].no).dot(normal) < 0.0 && (*clear_outer != *clear_inner) {
                        call(bm, "reverse_faces", |s| s.set_ids("faces", [f]))?;
                    }
                }
            }
            select(bm, &cut);
        }
        MeshOp::Symmetrize { from } => {
            let geom: Vec<Elem> = bm.elems_all(ALL);
            let side = match from {
                Side::Left => "-X",
                Side::Right => "X",
                Side::Front => "-Y",
                Side::Back => "Y",
                Side::Bottom => "-Z",
                Side::Top => "Z",
            };
            call(bm, "symmetrize", |s| {
                s.set_elems("input", geom);
                s.set_enum("direction", side);
                s.set_float("dist", 1e-4);
            })?;
        }
        MeshOp::Spin { angle, steps, center, axis, copies } => {
            need(verts(bm), "elements")?;
            let geom = picked(bm, ALL);
            let axis = match axis {
                Axis::X => Vec3::X,
                Axis::Y => Vec3::Y,
                Axis::Z => Vec3::Z,
            };
            let full = (angle.abs() - 360.0).abs() < 1e-3;
            let out = call(bm, "spin", |s| {
                s.set_elems("geom", geom);
                s.set_vec("cent", *center);
                s.set_vec("axis", axis.to_array());
                s.set_float("angle", angle.to_radians());
                s.set_int("steps", (*steps).clamp(1, MAX_CUTS).cast_signed());
                s.set_mat4("space", blenlib::math_matrix::Float4x4(place.world.to_cols_array_2d()));
                s.set_bool("use_duplicate", *copies);
                s.set_bool("use_merge", full);
            })?;
            let new = out.slots_out.elems("geom_last.out").to_vec();
            select(bm, &new);
        }
        MeshOp::SmoothVertices { factor, repeat } => {
            let list = need(verts(bm), "vertices")?;
            for _ in 0..(*repeat).min(1000) {
                call(bm, "smooth_vert", |s| {
                    s.set_ids("verts", list.clone());
                    s.set_float("factor", *factor);
                    for a in ["use_axis_x", "use_axis_y", "use_axis_z"] {
                        s.set_bool(a, true);
                    }
                })?;
            }
        }
        MeshOp::DuplicateElements { offset } => {
            need(verts(bm), "elements")?;
            let geom = picked(bm, ALL);
            let out = call(bm, "duplicate", |s| s.set_elems("geom", geom))?;
            let new = out.slots_out.elems("geom.out").to_vec();
            shift(bm, &new, place.local_vector((*offset).into()));
            select(bm, &new);
        }
        MeshOp::Split {} => {
            need(faces(bm), "faces")?;
            let geom = picked(bm, ALL);
            let out = call(bm, "split", |s| {
                s.set_elems("geom", geom);
                s.set_bool("use_only_faces", true);
            })?;
            let new = out.slots_out.elems("geom.out").to_vec();
            select(bm, &new);
        }
        MeshOp::Connect {} => {
            let list = need(verts(bm), "vertices")?;
            let name = if list.len() == 2 { "connect_vert_pair" } else { "connect_verts" };
            let out = call(bm, name, |s| s.set_ids("verts", list))?;
            let new = need(out.slots_out.elems("edges.out").to_vec(), "vertices on a common face that aren't joined yet")?;
            select(bm, &new);
        }
        MeshOp::FillHoles { sides } => {
            let rim: Vec<EdgeId> = bm.edges.ids().filter(|&e| bm.edge_is_boundary(e)).collect();
            if rim.is_empty() {
                return Err("the mesh has no holes".into());
            }
            let out = call(bm, "holes_fill", |s| {
                s.set_ids("edges", rim);
                s.set_int("sides", (*sides).cast_signed());
            })?;
            let new = need(out.slots_out.elems("faces.out").to_vec(), "holes of that size")?;
            select(bm, &new);
        }
        _ => return Err("this command isn't one for a single mesh".into()),
    }
    bm.normals_update();
    let mut out = mesh::from_bmesh(bm, m);
    // The kernel leaves some combinations of selected parts; ours follow from the mode's kind.
    let mut sel = Selection::of(&out);
    let kind = if place.mode == SelectMode::Face && !sel.faces.contains(&true) && !sel.is_empty() {
        SelectMode::Vertex
    } else {
        place.mode
    };
    if place.mode == SelectMode::Edge && !sel.edges.contains(&true) && !sel.is_empty() {
        sel.flush(&out, SelectMode::Vertex);
    } else {
        sel.flush(&out, kind);
    }
    sel.store(&mut out);
    Ok(out)
}
