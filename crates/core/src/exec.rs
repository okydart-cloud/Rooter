//! Runs commands on a scene. Either all of a command happens or, on an error, the caller throws
//! the scene away.

use crate::anim::Before;
use crate::command::{Color, Command, MeshOp, OriginTo, Pivot, SceneOp, Shape, V3};
use crate::mesh::{self, Selection, ix};
use crate::modifier::{ModifierKind, ModifierSpec, evaluate};
use crate::query::Action;
use crate::shapes;
use crate::scene::{Light, LightKind, Material, Mode, Object, ObjectKind, Scene, SelectMode, euler_quat, quat_euler, unique};
use bmesh::MeshData;
use glam::{Mat3, Mat4, Quat, Vec3};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

pub fn run(scene: &mut Scene, command: &Command) -> Result<String, String> {
    if let Command::Scene(op) = command
        && let Some(done) = crate::motion::run(scene, op)
    {
        return done;
    }
    let before = Before::of(scene);
    let said = match command {
        Command::Scene(op) => scene_op(scene, op),
        Command::Mesh { object, on, op } => mesh_op(scene, object.as_deref(), on.as_ref(), op),
    }?;
    before.keep_changes(scene);
    Ok(said)
}

fn no_object(scene: &Scene, name: &str) -> String {
    let names: Vec<&str> = scene.objects.iter().take(20).map(|o| o.name.as_str()).collect();
    format!("there is no object called \"{name}\". There are: {}", if names.is_empty() { "none".into() } else { names.join(", ") })
}

pub(crate) fn find(scene: &Scene, name: &str) -> Result<u32, String> {
    scene.by_name(name).map(|o| o.id).ok_or_else(|| no_object(scene, name))
}

/// The named objects, or the selected ones.
pub(crate) fn targets(scene: &Scene, names: Option<&Vec<String>>) -> Result<Vec<u32>, String> {
    let ids = match names {
        Some(list) => list.iter().map(|n| find(scene, n)).collect::<Result<Vec<_>, _>>()?,
        None => scene.selected(),
    };
    if ids.is_empty() { Err("no objects given and none selected".into()) } else { Ok(ids) }
}

/// The named object, or the active one.
pub(crate) fn one(scene: &Scene, name: Option<&str>) -> Result<u32, String> {
    match name {
        Some(n) => find(scene, n),
        None => scene.active().map(|o| o.id).ok_or_else(|| "no \"object\" given and none is active".into()),
    }
}

pub(crate) fn get(scene: &mut Scene, id: u32) -> Result<&mut Object, String> {
    scene.by_id_mut(id).ok_or_else(|| "the object is gone".into())
}

fn need_material(scene: &Scene, name: &str) -> Result<(), String> {
    if scene.material(name).is_some() {
        return Ok(());
    }
    let names: Vec<&str> = scene.materials.iter().map(|m| m.name.as_str()).collect();
    Err(format!("there is no material \"{name}\"; make it with the command \"material\" first. There are: {}", names.join(", ")))
}

/// Resolves an image name already in `scene.images`, or auto-loads a file path from disk.
/// An empty string returns `Ok(None)` (clears the texture slot).
fn resolve_image_arg(scene: &mut Scene, raw: &str, srgb: bool) -> Result<Option<String>, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(None);
    }
    if scene.image(s).is_some() {
        return Ok(Some(s.to_owned()));
    }
    let path = std::path::Path::new(s);
    if path.exists() {
        let img = crate::texture::load_image(path, None, srgb)?;
        return Ok(Some(scene.put_image(img)));
    }
    Err(format!("there is no image or file \"{s}\"; load it with \"load_image\" or give an existing path"))
}

/// Ensures an object has a material with a 1024x1024 `color_map` canvas for texture painting or decal stamping.
fn ensure_paint_canvas(scene: &mut Scene, id: u32) -> Result<String, String> {
    let o = scene.by_id(id).ok_or("gone")?;
    let obj_name = o.name.clone();
    let mat_name = match o.materials.first().filter(|n| !n.is_empty() && scene.material(n).is_some()) {
        Some(n) => n.clone(),
        None => {
            let n = unique(&format!("{obj_name}_Mat"), |x| scene.material(x).is_some());
            scene.materials.push(Material { name: n.clone(), ..Default::default() });
            give_material(scene, id, &n)?;
            n
        }
    };
    let need_canvas = scene.material(&mat_name).and_then(|m| m.color_map.as_ref()).is_none();
    if need_canvas {
        let base_lin = scene.material(&mat_name).map_or([0.8; 3], |m| m.color);
        let rgba = [
            (crate::command::to_srgb(base_lin[0].clamp(0.0, 1.0)) * 255.0).round() as u8,
            (crate::command::to_srgb(base_lin[1].clamp(0.0, 1.0)) * 255.0).round() as u8,
            (crate::command::to_srgb(base_lin[2].clamp(0.0, 1.0)) * 255.0).round() as u8,
            255,
        ];
        let canvas_name = unique(&format!("{mat_name}_canvas"), |x| scene.image(x).is_some());
        let img = crate::texture::blank_image(&canvas_name, 1024, 1024, rgba, true);
        scene.put_image(img);
        if let Some(m) = scene.materials.iter_mut().find(|m| m.name == mat_name) {
            m.color_map = Some(canvas_name);
            m.color = [1.0; 3];
        }
    }
    Ok(mat_name)
}

pub(crate) fn names(scene: &Scene, ids: &[u32]) -> String {
    let list: Vec<String> = ids.iter().take(8).filter_map(|&i| scene.by_id(i)).map(|o| format!("\"{}\"", o.name)).collect();
    if ids.len() > 8 { format!("{} and {} more", list.join(", "), ids.len() - 8) } else { list.join(", ") }
}

fn finite(v: V3, what: &str) -> Result<Vec3, String> {
    if v.iter().all(|x| x.is_finite() && x.abs() < 1e9) { Ok(v.into()) } else { Err(format!("\"{what}\" has a number out of range")) }
}

/// The rotation in degrees that aims a camera (which looks along -Z with Y up) at a point.
#[must_use]
pub fn aim(from: Vec3, at: Vec3) -> Vec3 {
    let back = (from - at).normalize_or(Vec3::Z);
    let right = Vec3::Z.cross(back).try_normalize().unwrap_or(Vec3::X);
    quat_euler(Quat::from_mat3(&Mat3::from_cols(right, back.cross(right), back)))
}

/// Ends edit mode when the object being edited isn't active any more.
fn check_mode(scene: &mut Scene) {
    if scene.active.is_some_and(|a| scene.by_id(a).is_none()) {
        scene.active = scene.selected().last().copied();
    }
    if scene.mode == Mode::Edit && scene.active().is_none_or(|o| o.mesh().is_none()) {
        scene.mode = Mode::Object;
    }
}

fn make_shape(shape: Shape, size: f32, height: f32, size2: Option<f32>, segments: Option<u32>, rings: Option<u32>) -> Result<MeshData, String> {
    let r = size / 2.0;
    let n = |default: u32, min: u32, max: u32| segments.unwrap_or(default).clamp(min, max).cast_signed();
    let rings_or = |default: u32, min: u32, max: u32| rings.unwrap_or(default).clamp(min, max).cast_signed();
    if !(size.is_finite() && size > 0.0 && height.is_finite() && height > 0.0) {
        return Err("sizes must be above 0".into());
    }
    Ok(match shape {
        Shape::Cube => mesh::cube(size),
        Shape::Plane => mesh::primitive("create_grid", |s| {
            s.set_int("x_segments", 1);
            s.set_int("y_segments", 1);
            s.set_float("size", r);
        }),
        Shape::Grid => mesh::primitive("create_grid", |s| {
            s.set_int("x_segments", n(10, 1, 2000));
            s.set_int("y_segments", rings.or(segments).unwrap_or(10).clamp(1, 2000).cast_signed());
            s.set_float("size", r);
        }),
        Shape::Circle => mesh::primitive("create_circle", |s| {
            s.set_int("segments", n(32, 3, 4096));
            s.set_float("radius", r);
            s.set_bool("cap_ends", true);
        }),
        Shape::UvSphere => mesh::primitive("create_uvsphere", |s| {
            s.set_int("u_segments", n(32, 3, 2048));
            s.set_int("v_segments", rings_or(16, 3, 2048));
            s.set_float("radius", r);
        }),
        Shape::IcoSphere => mesh::primitive("create_icosphere", |s| {
            s.set_int("subdivisions", rings_or(3, 1, 8));
            s.set_float("radius", r);
        }),
        Shape::Cylinder | Shape::Cone => mesh::primitive("create_cone", |s| {
            s.set_int("segments", n(32, 3, 4096));
            s.set_float("radius1", r);
            s.set_float("radius2", if shape == Shape::Cylinder { r } else { size2.unwrap_or(0.0).max(0.0) / 2.0 });
            s.set_float("depth", height);
            s.set_bool("cap_ends", true);
        }),
        Shape::Torus => {
            let tube = size2.unwrap_or(size * 0.2) / 2.0;
            if tube <= 0.0 || tube >= r {
                return Err("the tube (size2) must be above 0 and less than size".into());
            }
            mesh::torus(r - tube, tube, segments.unwrap_or(48), rings.unwrap_or(12))
        }
        Shape::Monkey => {
            let mut m = mesh::primitive("create_monkey", |_| {});
            mesh::transform(&mut m, Mat4::from_scale(Vec3::splat(r)));
            m
        }
    })
}

fn shape_name(s: Shape) -> &'static str {
    match s {
        Shape::Cube => "Cube",
        Shape::Plane => "Plane",
        Shape::Grid => "Grid",
        Shape::Circle => "Circle",
        Shape::UvSphere => "Sphere",
        Shape::IcoSphere => "Icosphere",
        Shape::Cylinder => "Cylinder",
        Shape::Cone => "Cone",
        Shape::Torus => "Torus",
        Shape::Monkey => "Suzanne",
    }
}

/// The box around objects with their modifiers, in the world.
#[must_use]
pub fn world_bounds(scene: &Scene, ids: &[u32]) -> Option<(Vec3, Vec3)> {
    let mut out: Option<(Vec3, Vec3)> = None;
    for o in ids.iter().filter_map(|&i| scene.by_id(i)) {
        let w = scene.world(o);
        let b = match evaluate(scene, o.id, usize::MAX) {
            Some(e) => mesh::bounds(&e.mesh, w),
            None => Some((w.w_axis.truncate(), w.w_axis.truncate())),
        };
        if let Some((lo, hi)) = b {
            out = Some(out.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
        }
    }
    out
}

/// Those of the objects whose parents aren't among them, so that nothing is moved twice.
fn roots(scene: &Scene, ids: &[u32]) -> Vec<u32> {
    let moved = |name: &str| scene.by_name(name).is_some_and(|p| ids.contains(&p.id));
    let mut out = Vec::new();
    for &id in ids {
        let mut at = scene.by_id(id).and_then(|o| o.parent.clone());
        let mut under = false;
        for _ in 0..64 {
            let Some(p) = at else { break };
            under |= moved(&p);
            at = scene.by_name(&p).and_then(|o| o.parent.clone());
        }
        if !under {
            out.push(id);
        }
    }
    out
}

fn move_world(scene: &mut Scene, id: u32, by: Mat4) -> Result<(), String> {
    let o = scene.by_id(id).ok_or("the object is gone")?;
    let local = scene.parent_world(o).inverse() * by * scene.placed(o);
    get(scene, id)?.set_local(local);
    Ok(())
}

/// Reads modifier settings over what there is, so only those named change.
fn read_modifier(kind: &str, old: Option<&ModifierKind>, settings: &Map<String, Value>) -> Result<ModifierKind, String> {
    let mut map = match old.map(serde_json::to_value) {
        Some(Ok(Value::Object(m))) => m,
        _ => Map::new(),
    };
    for (k, v) in settings {
        map.insert(k.clone(), v.clone());
    }
    map.insert("type".into(), kind.into());
    if !ModifierKind::ALL.contains(&kind) {
        return Err(format!("there is no modifier \"{kind}\". There are: {}", ModifierKind::ALL.join(", ")));
    }
    serde_json::from_value(Value::Object(map)).map_err(|e| format!("{kind} modifier: {e}"))
}

/// Checks a modifier's object, and that its stack doesn't end up depending on itself.
fn check_target(scene: &Scene, id: u32, kind: &ModifierKind) -> Result<(), String> {
    let Some(name) = kind.target() else { return Ok(()) };
    let mut queue = vec![find(scene, name)?];
    let mut seen = Vec::new();
    while let Some(at) = queue.pop() {
        if at == id {
            return Err(format!("\"{name}\" depends on this object, so it can't be used by its modifier"));
        }
        if !seen.contains(&at)
            && let Some(o) = scene.by_id(at)
        {
            seen.push(at);
            queue.extend(o.modifiers.iter().filter_map(|m| m.kind.target()).filter_map(|n| scene.by_name(n)).map(|o| o.id));
        }
    }
    Ok(())
}

/// Bakes the first `count` modifiers into the mesh.
fn apply_modifiers(scene: &mut Scene, id: u32, count: usize) -> Result<usize, String> {
    let done = evaluate(scene, id, count).ok_or("the object has no mesh")?;
    if let Some((i, e)) = done.errors.iter().enumerate().find_map(|(i, e)| e.as_ref().map(|e| (i, e))) {
        return Err(format!("modifier {i} can't be applied: {e}"));
    }
    let mut m = (*done.mesh).clone();
    let o = scene.by_id(id).ok_or("gone")?;
    let mut values = o.shapes.clone();
    if let Some(old) = o.mesh().filter(|old| shapes::names(old).next().is_some()) {
        // Each shape goes through the modifiers too, so that it still fits.
        let mut one = scene.clone();
        let mut with = |on: &BTreeMap<String, f32>| -> Option<MeshData> {
            one.by_id_mut(id)?.shapes.clone_from(on);
            Some((*evaluate(&one, id, count)?.mesh).clone())
        };
        m = with(&BTreeMap::new()).ok_or("no mesh")?;
        let with = std::cell::RefCell::new(with);
        for lost in shapes::carry(old, &mut m, |on| (with.borrow_mut())(on)) {
            values.remove(&lost);
        }
    }
    let o = get(scene, id)?;
    let count = count.min(o.modifiers.len());
    o.modifiers.drain(..count);
    mesh::clear_selection(&mut m);
    o.kind = ObjectKind::Mesh(Arc::new(m));
    o.shapes = values;
    Ok(count)
}

/// The slot of a material on an object, added when it isn't there.
fn slot_of(o: &mut Object, material: &str) -> i32 {
    let at = o.materials.iter().position(|m| m == material).unwrap_or_else(|| {
        o.materials.push(material.to_owned());
        o.materials.len() - 1
    });
    i32::try_from(at).unwrap_or(0)
}

fn give_material(scene: &mut Scene, id: u32, name: &str) -> Result<(), String> {
    let o = get(scene, id)?;
    if let ObjectKind::Mesh(m) = &mut o.kind {
        if mesh::material_indices(m).iter().any(|&i| i != 0) {
            mesh::set_material_indices(Arc::make_mut(m), Vec::new());
        }
        o.materials = vec![name.to_owned()];
    }
    Ok(())
}

fn scene_op(scene: &mut Scene, op: &SceneOp) -> Result<String, String> {
    match op {
        SceneOp::Add { shape, name, location, rotation, size, dimensions, height, segments, rings, size2, smooth, material } => {
            let at = finite(*location, "location")?;
            let turn = finite(*rotation, "rotation")?;
            if let Some(m) = material {
                need_material(scene, m)?;
            }
            let mut m = make_shape(*shape, *size, height.unwrap_or(*size), *size2, *segments, *rings)?;
            if let Some(d) = dimensions {
                let d = finite(*d, "dimensions")?;
                if d.min_element() < 0.0 {
                    return Err("\"dimensions\" can't be negative".into());
                }
                let (lo, hi) = mesh::bounds(&m, Mat4::IDENTITY).ok_or("the shape is empty")?;
                let now = hi - lo;
                let by = Vec3::from_array(std::array::from_fn(|i| if now[i] > 1e-6 { d[i] / now[i] } else { 1.0 }));
                mesh::transform(&mut m, Mat4::from_scale(by));
            }
            if *smooth {
                mesh::set_flat(&mut m, false);
                mesh::set_sharp_by_angle(&mut m, Some(30.0));
            }
            let id = scene.add_object(name.as_deref().unwrap_or(shape_name(*shape)), ObjectKind::Mesh(Arc::new(m)), at);
            get(scene, id)?.rotation = turn;
            if let Some(m) = material {
                give_material(scene, id, m)?;
            }
            scene.mode = Mode::Object;
            scene.select_only(&[id]);
            Ok(format!("added {}", names(scene, &[id])))
        }
        SceneOp::AddMesh { name, vertices, faces, edges, colors, uvs, location, material } => {
            if let Some(m) = material {
                need_material(scene, m)?;
            }
            let mut m = mesh::from_faces(vertices.clone(), faces)?;
            for (i, &[a, b]) in edges.iter().enumerate() {
                if a == b || a.max(b) as usize >= vertices.len() {
                    return Err(format!("edge {i} ({a}, {b}) isn't between two of the {} vertices", vertices.len()));
                }
                m.edges.push([a.cast_signed(), b.cast_signed()]);
            }
            if !edges.is_empty() {
                mesh::calc_edges(&mut m);
            }
            if !colors.is_empty() {
                if colors.len() != vertices.len() {
                    return Err(format!("{} vertices but {} colors", vertices.len(), colors.len()));
                }
                mesh::set_colors(&mut m, colors.iter().map(Color::paint).collect::<Result<_, _>>()?);
            }
            if !uvs.is_empty() {
                if uvs.len() == m.corner_verts.len() {
                    crate::uv::set_uvs(&mut m, uvs.clone());
                } else if uvs.len() == vertices.len() {
                    let per_corner: Vec<[f32; 2]> = m.corner_verts.iter().map(|&v| uvs[ix(v)]).collect();
                    crate::uv::set_uvs(&mut m, per_corner);
                } else {
                    return Err(format!(
                        "{} uvs don't match {} corners or {} vertices",
                        uvs.len(),
                        m.corner_verts.len(),
                        vertices.len()
                    ));
                }
            }
            let id = scene.add_object(name, ObjectKind::Mesh(Arc::new(m)), finite(*location, "location")?);
            if let Some(m) = material {
                give_material(scene, id, m)?;
            }
            scene.mode = Mode::Object;
            scene.select_only(&[id]);
            Ok(format!("added {} with {} vertices and {} faces", names(scene, &[id]), vertices.len(), faces.len()))
        }
        SceneOp::AddStrands { name, paths, radius, tip, colors, material } => {
            if let Some(m) = material {
                need_material(scene, m)?;
            }
            add_strands(scene, name, paths, [*radius, tip.unwrap_or(*radius)], colors, material.as_deref())
        }
        SceneOp::AddLight { kind, name, location, rotation, look_at, power, color, size, spot_angle, spot_blend } => {
            let color = color.as_ref().map_or(Ok([1.0; 3]), |c| c.linear())?;
            let (base, usual, wide) = match kind {
                LightKind::Point => ("Light", 1000.0, 0.2),
                LightKind::Sun => ("Sun", 3.0, 0.5),
                LightKind::Area => ("Softbox", 400.0, 1.0),
                LightKind::Spot => ("Spot", 1200.0, 0.2),
            };
            let light = Light {
                kind: *kind,
                color,
                power: power.unwrap_or(usual).max(0.0),
                size: size.unwrap_or(wide).max(0.0),
                spot_angle: spot_angle.unwrap_or(45.0).clamp(1.0, 175.0),
                spot_blend: spot_blend.unwrap_or(0.25).clamp(0.0, 1.0),
            };
            let at = finite(*location, "location")?;
            let id = scene.add_object(name.as_deref().unwrap_or(base), ObjectKind::Light(light), at);
            get(scene, id)?.rotation = match look_at {
                Some(p) => aim(at, finite(*p, "look_at")?),
                None => finite(*rotation, "rotation")?,
            };
            scene.mode = Mode::Object;
            scene.select_only(&[id]);
            Ok(format!("added {}", names(scene, &[id])))
        }
        SceneOp::SetLight { object, power, color, size, spot_angle, spot_blend, look_at } => {
            let id = find(scene, object)?;
            if let Some(p) = look_at {
                let from = scene.world(scene.by_id(id).ok_or("gone")?).w_axis.truncate();
                get(scene, id)?.rotation = aim(from, finite(*p, "look_at")?);
            }
            let ObjectKind::Light(l) = &mut get(scene, id)?.kind else { return Err(format!("\"{object}\" is not a light")) };
            if let Some(p) = power {
                l.power = p.max(0.0);
            }
            if let Some(c) = color {
                l.color = c.linear()?;
            }
            if let Some(s) = size {
                l.size = s.max(0.0);
            }
            if let Some(a) = spot_angle {
                l.spot_angle = a.clamp(1.0, 175.0);
            }
            if let Some(b) = spot_blend {
                l.spot_blend = b.clamp(0.0, 1.0);
            }
            Ok(format!("changed \"{object}\""))
        }
        SceneOp::SetWorld { background, light, hdri, rotation, show_hdri, exposure } => {
            if let Some(c) = background {
                scene.world.background = c.linear()?;
            }
            if let Some(x) = light {
                scene.world.light = x.clamp(0.0, 100.0);
            }
            if let Some(r) = rotation {
                scene.world.rotation = *r;
            }
            if let Some(s) = show_hdri {
                scene.world.show_hdri = *s;
            }
            if let Some(e) = exposure {
                scene.world.exposure = e.clamp(0.05, 20.0);
            }
            if let Some(p) = hdri {
                if p.trim().is_empty() {
                    scene.hdri = None;
                    scene.world.hdri = None;
                } else {
                    let data = crate::texture::load_hdri(std::path::Path::new(p), None)?;
                    scene.world.hdri = Some(data.name.clone());
                    scene.hdri = Some(Arc::new(data));
                }
            }
            Ok("changed the surroundings".into())
        }
        SceneOp::LoadImage { path, name, srgb } => {
            let img = crate::texture::load_image(std::path::Path::new(path), name.as_deref(), *srgb)?;
            let (w, h) = (img.width, img.height);
            let stored = scene.put_image(img);
            Ok(format!("loaded image \"{stored}\" ({w}x{h})"))
        }
        SceneOp::LoadHdri { path, rotation, strength, show_background } => {
            let data = crate::texture::load_hdri(std::path::Path::new(path), None)?;
            let (w, h, label) = (data.width, data.height, data.name.clone());
            scene.world.hdri = Some(label.clone());
            scene.hdri = Some(Arc::new(data));
            if let Some(r) = rotation {
                scene.world.rotation = *r;
            }
            if let Some(s) = strength {
                scene.world.light = s.clamp(0.0, 100.0);
            }
            if let Some(show) = show_background {
                scene.world.show_hdri = *show;
            }
            Ok(format!("loaded HDRI \"{label}\" ({w}x{h})"))
        }
        SceneOp::CreateSkinPbr { material, color, size } => {
            if scene.material(material).is_none() {
                scene.materials.push(Material { name: material.clone(), ..Default::default() });
            }
            let base_lin = match color {
                Some(c) => c.linear()?,
                None => scene.material(material).map_or([0.62, 0.36, 0.25], |m| m.color),
            };
            let base_srgb = base_lin.map(|x| (crate::command::to_srgb(x.clamp(0.0, 1.0)) * 255.0).round() as u8);
            let (alb, nrm, rgh) = crate::texture::generate_skin_pbr(material, base_srgb, size.unwrap_or(512));
            let alb_name = scene.put_image(alb);
            let nrm_name = scene.put_image(nrm);
            let rgh_name = scene.put_image(rgh);
            let m = scene.materials.iter_mut().find(|m| m.name == *material).ok_or("gone")?;
            m.color = [1.0; 3];
            m.color_map = Some(alb_name);
            m.normal_map = Some(nrm_name);
            m.normal_strength = 0.45;
            m.roughness_map = Some(rgh_name);
            m.roughness = 1.0;
            m.metallic = 0.0;
            m.subsurface = 0.85;
            m.subsurface_radius = 0.005;
            m.uv_scale = [6.0, 6.0];
            Ok(format!("created PBR skin maps (albedo, pore normal, roughness) on \"{material}\""))
        }
        SceneOp::ProjectDecal { object, image, at, uv, size, rotate, opacity } => {
            let id = find(scene, object)?;
            let decal_name = resolve_image_arg(scene, image, true)?.ok_or("empty decal image")?;
            let decal = Arc::clone(scene.image(&decal_name).ok_or("decal image not found")?);
            let o = Arc::clone(scene.by_id(id).ok_or("gone")?);
            let mesh_ref = o.mesh().ok_or_else(|| format!("\"{object}\" is not a mesh"))?;
            // Ensure mesh has UVs; unwrap automatically if missing.
            if mesh::uvs(mesh_ref).is_none() {
                if let ObjectKind::Mesh(m) = &mut get(scene, id)?.kind {
                    crate::uv::unwrap(Arc::make_mut(m), crate::uv::UvMethod::Smart, 1.0, 0.02, crate::modifier::Axis::Z)?;
                }
            }
            let target_uv = match (uv, at) {
                (Some(u), _) => *u,
                (None, Some(pt)) => {
                    let o = scene.by_id(id).ok_or("gone")?;
                    let local = scene.world(o).inverse().transform_point3(finite(*pt, "at")?);
                    let m = o.mesh().ok_or("not a mesh")?;
                    crate::uv::nearest_uv(m, local).ok_or("could not map world point to UV")?
                }
                (None, None) => [0.5, 0.5],
            };
            // Ensure material has an editable color_map canvas.
            let mat_name = ensure_paint_canvas(scene, id)?;
            let canvas_name = scene
                .material(&mat_name)
                .and_then(|m| m.color_map.clone())
                .ok_or("canvas missing")?;
            let canvas = scene.image_mut(&canvas_name).ok_or("canvas image missing")?;
            crate::texture::stamp_decal(
                canvas,
                &decal,
                target_uv,
                size.unwrap_or([0.25, 0.25]),
                *rotate,
                *opacity,
            );
            Ok(format!("projected decal \"{decal_name}\" onto \"{object}\" at UV [{:.3}, {:.3}]", target_uv[0], target_uv[1]))
        }
        SceneOp::AddCamera { name, location, rotation, look_at, fov } => {
            let at = finite(*location, "location")?;
            let kind = ObjectKind::Camera { fov: fov.unwrap_or(39.6).clamp(1.0, 170.0) };
            let id = scene.add_object(name.as_deref().unwrap_or("Camera"), kind, at);
            get(scene, id)?.rotation = look_at.map_or(Vec3::from_array(*rotation), |p| aim(at, p.into()));
            scene.mode = Mode::Object;
            scene.select_only(&[id]);
            Ok(format!("added {}", names(scene, &[id])))
        }
        SceneOp::SetCamera { object, fov, look_at } => {
            let id = find(scene, object)?;
            let o = scene.by_id(id).ok_or("gone")?;
            let from = scene.world(o).w_axis.truncate();
            let o = get(scene, id)?;
            let ObjectKind::Camera { fov: old } = &mut o.kind else { return Err(format!("\"{object}\" is not a camera")) };
            if let Some(f) = fov {
                *old = f.clamp(1.0, 170.0);
            }
            if let Some(p) = look_at {
                o.rotation = aim(from, (*p).into());
            }
            Ok(format!("changed \"{object}\""))
        }
        SceneOp::FetchAsset { kind, id, resolution, material, objects, rotation, strength, show_background, uv_scale } => {
            let res = resolution.as_deref().unwrap_or("1k");
            match kind.to_lowercase().as_str() {
                "hdri" | "hdris" => {
                    crate::polyhaven::apply_hdri(scene, id, res, *rotation, *strength, *show_background)
                }
                "texture" | "textures" | "material" | "materials" => {
                    let obj_ids = objects.as_ref().map(|l| targets(scene, Some(l))).transpose()?.unwrap_or_default();
                    let mat_name = material.as_deref().unwrap_or(id);
                    let msg = crate::polyhaven::apply_texture(scene, id, res, Some(mat_name), *uv_scale)?;
                    for oid in &obj_ids {
                        give_material(scene, *oid, mat_name)?;
                        // Auto-unwrap if object lacks UVs so PBR texture displays immediately!
                        if let ObjectKind::Mesh(m) = &mut get(scene, *oid)?.kind {
                            if mesh::uvs(m).is_none() {
                                let _ = crate::uv::unwrap(
                                    Arc::make_mut(m),
                                    crate::uv::UvMethod::Smart,
                                    1.0,
                                    0.02,
                                    crate::modifier::Axis::Z,
                                );
                            }
                        }
                    }
                    Ok(msg)
                }
                "model" | "models" => crate::polyhaven::import_model(scene, id, res),
                other => Err(format!("unknown asset kind \"{other}\"; use \"hdri\", \"texture\", or \"model\"")),
            }
        }
        SceneOp::AddCurve { name, points, profile, radius, sides, subdivisions, closed, taper, cap, material } => {
            if let Some(m) = material {
                need_material(scene, m)?;
            }
            let m = crate::curve::sweep(
                points,
                profile.as_deref(),
                *radius,
                *sides,
                *subdivisions,
                *closed,
                *taper,
                *cap,
            )?;
            let nf = m.faces_num();
            let id = scene.add_object(name.as_deref().unwrap_or("Curve"), ObjectKind::Mesh(Arc::new(m)), Vec3::ZERO);
            if let Some(mat) = material {
                give_material(scene, id, mat)?;
            }
            scene.mode = Mode::Object;
            scene.select_only(&[id]);
            Ok(format!("added curve {} ({nf} faces)", names(scene, &[id])))
        }
        SceneOp::AddLoft { name, profiles, closed, cap, material } => {
            if let Some(m) = material {
                need_material(scene, m)?;
            }
            let m = crate::curve::loft(profiles, *closed, *cap)?;
            let nf = m.faces_num();
            let id = scene.add_object(name.as_deref().unwrap_or("Loft"), ObjectKind::Mesh(Arc::new(m)), Vec3::ZERO);
            if let Some(mat) = material {
                give_material(scene, id, mat)?;
            }
            scene.mode = Mode::Object;
            scene.select_only(&[id]);
            Ok(format!("added loft {} ({nf} faces)", names(scene, &[id])))
        }
        SceneOp::Shrinkwrap { object, target, offset, direction, strength } => {
            let id = find(scene, object)?;
            let tid = find(scene, target)?;
            if id == tid {
                return Err("can't shrinkwrap an object onto itself".into());
            }
            let mesh_world = scene.world(scene.by_id(id).ok_or("gone")?);
            let target_world = scene.world(scene.by_id(tid).ok_or("gone")?);
            let target_mesh = evaluate(scene, tid, usize::MAX)
                .ok_or_else(|| format!("\"{target}\" has no mesh"))?
                .mesh;
            let dir = direction.map(|d| finite(d, "direction")).transpose()?;
            let ObjectKind::Mesh(m) = &mut get(scene, id)?.kind else {
                return Err(format!("\"{object}\" is not a mesh"));
            };
            let moved = crate::shrinkwrap::shrinkwrap_mesh(
                Arc::make_mut(m),
                mesh_world,
                &target_mesh,
                target_world,
                *offset,
                dir,
                *strength,
                false,
            );
            Ok(format!("shrinkwrapped {moved} vertices of \"{object}\" onto \"{target}\""))
        }
        SceneOp::AddArmature { name, preset, height, fit_object, bones, location } => {
            let (mut arm, mut loc) = if preset.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("humanoid")) {
                let (h, base_loc) = if let Some(fit) = fit_object {
                    let fid = find(scene, fit)?;
                    if let Some((lo, hi)) = world_bounds(scene, &[fid]) {
                        ((hi.z - lo.z).max(0.2), Vec3::new((lo.x + hi.x) * 0.5, (lo.y + hi.y) * 0.5, lo.z))
                    } else {
                        (height.unwrap_or(1.70), finite(*location, "location")?)
                    }
                } else {
                    (height.unwrap_or(1.70), finite(*location, "location")?)
                };
                (crate::rig::ArmatureData::humanoid(h), base_loc)
            } else {
                if bones.is_empty() {
                    return Err("add_armature needs preset: \"humanoid\" or a list of bones".into());
                }
                (crate::rig::ArmatureData { bones: bones.clone() }, finite(*location, "location")?)
            };
            if arm.bones.is_empty() {
                arm = crate::rig::ArmatureData::humanoid(1.70);
            }
            if !loc.is_finite() {
                loc = Vec3::ZERO;
            }
            let nb = arm.bones.len();
            let id = scene.add_object(
                name.as_deref().unwrap_or("Armature"),
                ObjectKind::Armature(Arc::new(arm)),
                loc,
            );
            scene.mode = Mode::Object;
            scene.select_only(&[id]);
            Ok(format!("added armature {} with {nb} bones", names(scene, &[id])))
        }
        SceneOp::BindArmature { object, armature, falloff } => {
            let id = find(scene, object)?;
            let aid = find(scene, armature)?;
            let mesh_world = scene.world(scene.by_id(id).ok_or("gone")?);
            let arm_world = scene.world(scene.by_id(aid).ok_or("gone")?);
            let arm = Arc::clone(
                scene
                    .by_id(aid)
                    .and_then(|o| o.armature())
                    .ok_or_else(|| format!("\"{armature}\" is not an armature"))?,
            );
            let n_verts = {
                let ObjectKind::Mesh(m) = &mut get(scene, id)?.kind else {
                    return Err(format!("\"{object}\" is not a mesh"));
                };
                crate::rig::bind_automatic_weights(Arc::make_mut(m), mesh_world, &arm, arm_world, *falloff)?
            };
            // Attach a live Armature modifier at index 0 (before Subdivision!) if not already present.
            let o = get(scene, id)?;
            let has_mod = o
                .modifiers
                .iter()
                .any(|m| matches!(&m.kind, ModifierKind::Armature { armature: a } if a == armature));
            if !has_mod {
                o.modifiers.insert(
                    0,
                    ModifierSpec {
                        enabled: true,
                        kind: ModifierKind::Armature { armature: armature.clone() },
                    },
                );
            }
            Ok(format!("bound \"{object}\" ({n_verts} vertices) to armature \"{armature}\""))
        }
        SceneOp::PoseBone { armature, bone, rotation, location, scale, reset } => {
            let aid = find(scene, armature)?;
            let ObjectKind::Armature(arm) = &mut get(scene, aid)?.kind else {
                return Err(format!("\"{armature}\" is not an armature"));
            };
            let arm_mut = Arc::make_mut(arm);
            if *reset {
                for b in &mut arm_mut.bones {
                    b.pose_rotation = [0.0; 3];
                    b.pose_location = [0.0; 3];
                    b.pose_scale = [1.0; 3];
                }
                return Ok(format!("reset all bones in \"{armature}\""));
            }
            let b = arm_mut
                .bone_mut(bone)
                .ok_or_else(|| format!("armature \"{armature}\" has no bone \"{bone}\""))?;
            if let Some(r) = rotation {
                b.pose_rotation = finite(*r, "rotation")?.to_array();
            }
            if let Some(l) = location {
                b.pose_location = finite(*l, "location")?.to_array();
            }
            if let Some(s) = scale {
                b.pose_scale = finite(*s, "scale")?.to_array();
            }
            Ok(format!("posed bone \"{bone}\" of \"{armature}\""))
        }
        SceneOp::SolveIk { armature, bone, target, pole } => {
            let aid = find(scene, armature)?;
            let arm_world = scene.world(scene.by_id(aid).ok_or("gone")?);
            let inv = arm_world.inverse();
            let target_local = inv.transform_point3(finite(*target, "target")?);
            let pole_local = pole
                .map(|p| Ok::<_, String>(inv.transform_point3(finite(p, "pole")?)))
                .transpose()?;
            let ObjectKind::Armature(arm) = &mut get(scene, aid)?.kind else {
                return Err(format!("\"{armature}\" is not an armature"));
            };
            Arc::make_mut(arm).solve_two_bone_ik(bone, target_local, pole_local)
        }
        SceneOp::AddEmpty { name, location } => {
            let id = scene.add_object(name.as_deref().unwrap_or("Empty"), ObjectKind::Empty, finite(*location, "location")?);
            scene.mode = Mode::Object;
            scene.select_only(&[id]);
            Ok(format!("added {}", names(scene, &[id])))
        }
        SceneOp::Select { objects, action } => {
            let ids = match objects {
                Some(l) => l.iter().map(|n| find(scene, n)).collect::<Result<Vec<_>, _>>()?,
                None => scene.objects.iter().filter(|o| scene.is_shown(o)).map(|o| o.id).collect(),
            };
            let active = scene.active;
            let mut now = scene.selected();
            match action {
                Action::Set => now.clone_from(&ids),
                Action::Add => now.extend(ids.iter().filter(|i| !scene.by_id(**i).is_some_and(|o| o.selected))),
                Action::Remove => now.retain(|i| !ids.contains(i)),
                Action::Toggle => {
                    for i in &ids {
                        match now.iter().position(|n| n == i) {
                            Some(at) => drop(now.remove(at)),
                            None => now.push(*i),
                        }
                    }
                }
            }
            scene.select_only(&now);
            if objects.is_none() && active.is_some_and(|a| now.contains(&a)) {
                scene.active = active;
            } else if let Some(last) = ids.last().filter(|l| now.contains(l)) {
                scene.active = Some(*last);
            }
            if scene.active != active {
                scene.mode = Mode::Object;
            }
            Ok(format!("{} selected", now.len()))
        }
        SceneOp::SelectNone {} => {
            scene.select_only(&[]);
            Ok("nothing selected".into())
        }
        SceneOp::Delete { objects } => {
            let ids = targets(scene, objects.as_ref())?;
            let said = format!("deleted {}", names(scene, &ids));
            // Children stay where they are.
            let children: Vec<(u32, Mat4)> = scene
                .objects
                .iter()
                .filter(|o| !ids.contains(&o.id))
                .filter(|o| o.parent.as_deref().and_then(|p| scene.by_name(p)).is_some_and(|p| ids.contains(&p.id)))
                .map(|o| (o.id, scene.placed(o)))
                .collect();
            scene.objects.retain(|o| !ids.contains(&o.id));
            for (id, world) in children {
                let o = get(scene, id)?;
                o.parent = None;
                o.set_local(world);
            }
            check_mode(scene);
            Ok(said)
        }
        SceneOp::Duplicate { objects, offset, count } => {
            let ids = targets(scene, objects.as_ref())?;
            let offset = finite(*offset, "offset")?;
            let count = (*count).max(1);
            if ids.len() * count as usize > 20_000 {
                return Err("that is more than 20000 copies".into());
            }
            let mut new = Vec::new();
            for step in 1..=count {
                let mut renamed: Vec<(String, String)> = Vec::new();
                let mut made = Vec::new();
                for &id in &ids {
                    let mut o = (**scene.by_id(id).ok_or("gone")?).clone();
                    let old = o.name.clone();
                    scene.next_id += 1;
                    o.id = scene.next_id;
                    o.name = scene.unique_name(&o.name);
                    renamed.push((old, o.name.clone()));
                    made.push(o.id);
                    scene.objects.push(Arc::new(o));
                }
                // Copies refer to the copies of what they were copied with.
                let find_new = |n: &str| renamed.iter().find(|(old, _)| old == n).map(|(_, new)| new.clone());
                for &id in &made {
                    let o = get(scene, id)?;
                    if let Some(p) = o.parent.as_deref().and_then(find_new) {
                        o.parent = Some(p);
                    }
                    let aim = o.aim.as_mut().map(|a| &mut a.at);
                    for t in o.modifiers.iter_mut().filter_map(|m| m.kind.target_mut()).chain(aim) {
                        if let Some(n) = find_new(t) {
                            *t = n;
                        }
                    }
                }
                for id in roots(scene, &made) {
                    move_world(scene, id, Mat4::from_translation(offset * step as f32))?;
                }
                new.extend(made);
            }
            scene.mode = Mode::Object;
            scene.select_only(&new);
            Ok(format!("made {}", names(scene, &new)))
        }
        SceneOp::Transform { objects, translate, rotate, scale, pivot } => {
            let ids = roots(scene, &targets(scene, objects.as_ref())?);
            let (t, r, s) = (finite(*translate, "translate")?, finite(*rotate, "rotate")?, finite(*scale, "scale")?);
            let origin = |scene: &Scene, id: u32| scene.by_id(id).map(|o| scene.world(o).w_axis.truncate()).unwrap_or_default();
            let middle = ids.iter().map(|&i| origin(scene, i)).sum::<Vec3>() / ids.len() as f32;
            for id in &ids {
                let point = match pivot {
                    Pivot::Center => middle,
                    Pivot::Individual => origin(scene, *id),
                    Pivot::World => Vec3::ZERO,
                };
                if s == Vec3::ONE {
                    move_world(scene, *id, crate::edit::around(point, t, r, s))?;
                    continue;
                }
                // Scaling along the world's axes would shear a turned object, which location, rotation
                // and scale can't hold; as in Blender, each object is scaled along its own.
                move_world(scene, *id, crate::edit::around(point, t, r, Vec3::ONE))?;
                let o = scene.by_id(*id).ok_or("gone")?;
                let turned = Mat3::from_quat(euler_quat(o.rotation));
                let own = Vec3::from_array(std::array::from_fn(|i| (turned.col(i) * s).length() * if s[i] < 0.0 { -1.0 } else { 1.0 }));
                let world = scene.world(o).w_axis.truncate();
                let to = point + t + euler_quat(r) * (s * (euler_quat(r).inverse() * (world - point - t)));
                move_world(scene, *id, Mat4::from_translation(to - world))?;
                get(scene, *id)?.scale *= own;
            }
            Ok(format!("moved {}", names(scene, &ids)))
        }
        SceneOp::SetTransform { object, location, rotation, scale, dimensions } => {
            let id = find(scene, object)?;
            if let Some(l) = location {
                get(scene, id)?.location = finite(*l, "location")?;
            }
            if let Some(r) = rotation {
                get(scene, id)?.rotation = finite(*r, "rotation")?;
            }
            if let Some(s) = scale {
                get(scene, id)?.scale = finite(*s, "scale")?;
            }
            if let Some(d) = dimensions {
                let d = finite(*d, "dimensions")?;
                let e = evaluate(scene, id, usize::MAX).ok_or("only a mesh has dimensions")?;
                let (lo, hi) = mesh::bounds(&e.mesh, Mat4::IDENTITY).ok_or("the mesh is empty")?;
                let now = hi - lo;
                let o = get(scene, id)?;
                for i in 0..3 {
                    if now[i] > 1e-6 && d[i] > 0.0 {
                        o.scale[i] = d[i] / now[i];
                    }
                }
            }
            Ok(format!("placed \"{object}\""))
        }
        SceneOp::ApplyTransform { objects, location, rotation, scale } => {
            let ids = targets(scene, objects.as_ref())?;
            for &id in &ids {
                let kept = children_worlds(scene, id);
                let o = get(scene, id)?;
                // What stays on the object goes on the outside of what goes into the mesh.
                let whole = o.local();
                let left = Mat4::from_scale_rotation_translation(
                    if *scale { Vec3::ONE } else { o.scale },
                    euler_quat(if *rotation { Vec3::ZERO } else { o.rotation }),
                    if *location { Vec3::ZERO } else { o.location },
                );
                let bake = left.inverse() * whole;
                let ObjectKind::Mesh(m) = &mut o.kind else { continue };
                mesh::transform(Arc::make_mut(m), bake);
                o.set_local(left);
                put_back(scene, kept)?;
            }
            Ok(format!("applied the transform of {}", names(scene, &ids)))
        }
        SceneOp::SetOrigin { objects, to, point } => {
            let ids = targets(scene, objects.as_ref())?;
            for &id in &ids {
                let kept = children_worlds(scene, id);
                let o = scene.by_id(id).ok_or("gone")?;
                let world = scene.world(o);
                let Some(m) = o.mesh() else { continue };
                let local = match (point, to) {
                    (Some(p), _) => world.inverse().transform_point3((*p).into()),
                    (None, OriginTo::World) => world.inverse().transform_point3(Vec3::ZERO),
                    (None, to) => {
                        let (lo, hi) = mesh::bounds(m, Mat4::IDENTITY).ok_or("the mesh is empty")?;
                        let c = (lo + hi) / 2.0;
                        if *to == OriginTo::Bottom { Vec3::new(c.x, c.y, lo.z) } else { c }
                    }
                };
                let moved = scene.parent_world(o).inverse().transform_point3(world.transform_point3(local));
                let o = get(scene, id)?;
                if let ObjectKind::Mesh(m) = &mut o.kind {
                    mesh::transform(Arc::make_mut(m), Mat4::from_translation(-local));
                }
                o.location = moved;
                put_back(scene, kept)?;
            }
            Ok(format!("moved the origin of {}", names(scene, &ids)))
        }
        SceneOp::DropTo { objects, z } => {
            let ids = targets(scene, objects.as_ref())?;
            for id in roots(scene, &ids) {
                let (lo, _) = world_bounds(scene, &[id]).ok_or("the object is empty")?;
                move_world(scene, id, Mat4::from_translation(Vec3::Z * (*z - lo.z)))?;
            }
            Ok(format!("put {} at height {z}", names(scene, &ids)))
        }
        SceneOp::Rename { object, name } => {
            let id = find(scene, object)?;
            let name = name.trim();
            if name.is_empty() {
                return Err("a name can't be empty".into());
            }
            if name == object {
                return Ok("the name is the same".into());
            }
            let new = scene.unique_name(name);
            for o in &mut scene.objects {
                let aims = o.aim.as_ref().is_some_and(|a| a.at == *object);
                let refers = aims || o.parent.as_ref() == Some(object) || o.modifiers.iter().any(|m| m.kind.target() == Some(object));
                if refers {
                    let o = Arc::make_mut(o);
                    if o.parent.as_ref() == Some(object) {
                        o.parent = Some(new.clone());
                    }
                    let aim = o.aim.as_mut().map(|a| &mut a.at);
                    for t in o.modifiers.iter_mut().filter_map(|m| m.kind.target_mut()).chain(aim).filter(|t| *t == object) {
                        t.clone_from(&new);
                    }
                }
            }
            get(scene, id)?.name.clone_from(&new);
            Ok(format!("\"{object}\" is now \"{new}\""))
        }
        SceneOp::SetVisible { objects, visible } => {
            let ids = targets(scene, objects.as_ref())?;
            for &id in &ids {
                get(scene, id)?.visible = *visible;
            }
            Ok(format!("{} {}", if *visible { "showing" } else { "hid" }, names(scene, &ids)))
        }
        SceneOp::SetParent { objects, parent } => {
            let mut ids = targets(scene, objects.as_ref())?;
            let new = parent.as_deref().map(|p| find(scene, p)).transpose()?;
            ids.retain(|&i| Some(i) != new);
            for &id in &ids {
                let mut at = new;
                for _ in 0..64 {
                    let Some(p) = at else { break };
                    if p == id {
                        return Err(format!("{} is above that parent already", names(scene, &[id])));
                    }
                    if crate::motion::aims_at(scene, p, id) {
                        return Err(format!("{} aims at {}, which so can't move with it", names(scene, &[p]), names(scene, &[id])));
                    }
                    at = scene.by_id(p).and_then(|o| o.parent.as_deref()).and_then(|n| scene.by_name(n)).map(|o| o.id);
                }
                let world = scene.placed(scene.by_id(id).ok_or("gone")?);
                let base = new.and_then(|p| scene.by_id(p)).map_or(Mat4::IDENTITY, |p| scene.world(p));
                let o = get(scene, id)?;
                o.parent.clone_from(parent);
                o.set_local(base.inverse() * world);
            }
            Ok(match parent {
                Some(p) => format!("{} now under \"{p}\"", names(scene, &ids)),
                None => format!("{} has no parent now", names(scene, &ids)),
            })
        }
        SceneOp::Join { objects, into } => {
            let mut ids = targets(scene, objects.as_ref())?;
            let into = match into {
                Some(n) => find(scene, n)?,
                None => scene.active.filter(|a| ids.contains(a)).or(ids.last().copied()).ok_or("nothing to join")?,
            };
            ids.retain(|&i| i != into && scene.by_id(i).is_some_and(|o| o.mesh().is_some()));
            if ids.is_empty() {
                return Err("joining needs at least two mesh objects".into());
            }
            let base = scene.by_id(into).ok_or("gone")?;
            let to_local = scene.world(base).inverse();
            let mut all = vec![(**base.mesh().ok_or("the object to join into has no mesh")?).clone()];
            let mut slots = base.materials.clone();
            for &id in &ids {
                // With its modifiers, as they would be lost.
                let o = scene.by_id(id).ok_or("gone")?;
                let mut m = (*evaluate(scene, id, usize::MAX).ok_or("no mesh")?.mesh).clone();
                mesh::transform(&mut m, to_local * scene.world(o));
                let map: Vec<i32> = o
                    .materials
                    .iter()
                    .map(|n| {
                        slots.iter().position(|s| s == n).unwrap_or_else(|| {
                            slots.push(n.clone());
                            slots.len() - 1
                        }) as i32
                    })
                    .collect();
                let moved = mesh::material_indices(&m).into_iter().map(|i| map.get(ix(i)).copied().unwrap_or(0)).collect();
                mesh::set_material_indices(&mut m, moved);
                all.push(m);
            }
            let mut bm = mesh::to_bmesh(&all[0], SelectMode::Vertex)?;
            for m in &all[1..] {
                bm.from_mesh(m, &bmesh::FromMeshParams::default())?;
            }
            let mut joined = mesh::from_bmesh(&mut bm, &all[0]);
            mesh::clear_selection(&mut joined);
            let o = get(scene, into)?;
            o.kind = ObjectKind::Mesh(Arc::new(joined));
            o.materials = slots;
            let kids: Vec<_> = ids.iter().flat_map(|&i| children_worlds(scene, i)).filter(|(i, _)| !ids.contains(i)).collect();
            scene.objects.retain(|o| !ids.contains(&o.id));
            for (id, _) in &kids {
                get(scene, *id)?.parent = None;
            }
            put_back(scene, kids)?;
            scene.mode = Mode::Object;
            scene.select_only(&[into]);
            Ok(format!("joined {} objects into {}", ids.len() + 1, names(scene, &[into])))
        }
        SceneOp::Shade { objects, smooth, angle } => {
            let ids = targets(scene, objects.as_ref())?;
            for &id in &ids {
                if let ObjectKind::Mesh(m) = &mut get(scene, id)?.kind {
                    let m = Arc::make_mut(m);
                    mesh::set_flat(m, !smooth);
                    mesh::set_sharp_by_angle(m, (*smooth && *angle < 180.0).then_some(*angle));
                }
            }
            Ok(format!("{} is {} now", names(scene, &ids), if *smooth { "smooth" } else { "flat" }))
        }
        SceneOp::Boolean { object, tool, operation, keep_tool } => {
            let id = find(scene, object)?;
            let kind = ModifierKind::Boolean { object: tool.clone(), operation: *operation };
            check_target(scene, id, &kind)?;
            let before = scene.by_id(id).and_then(|o| o.mesh()).map(|m| m.faces_num()).ok_or("the object has no mesh")?;
            let o = get(scene, id)?;
            o.modifiers.push(ModifierSpec { enabled: true, kind });
            apply_modifiers(scene, id, usize::MAX)?;
            let after = scene.by_id(id).and_then(|o| o.mesh()).map_or(0, |m| m.faces_num());
            if !keep_tool {
                scene_op(scene, &SceneOp::Delete { objects: Some(vec![tool.clone()]) })?;
            }
            scene.select_only(&[id]);
            check_mode(scene);
            Ok(format!("\"{object}\" went from {before} to {after} faces"))
        }
        SceneOp::AddModifier { object, kind, settings } => {
            let id = one(scene, object.as_deref())?;
            if scene.by_id(id).is_none_or(|o| o.mesh().is_none()) {
                return Err("only a mesh can have modifiers".into());
            }
            let kind = read_modifier(kind, None, settings)?;
            check_target(scene, id, &kind)?;
            let label = kind.label();
            let o = get(scene, id)?;
            o.modifiers.push(ModifierSpec { enabled: true, kind });
            let index = o.modifiers.len() - 1;
            check_errors(scene, id, index)?;
            Ok(format!("{label} is modifier {index} of {}", names(scene, &[id])))
        }
        SceneOp::SetModifier { object, index, settings, enabled } => {
            let id = one(scene, object.as_deref())?;
            let spec = modifier_at(scene, id, *index)?.clone();
            let value = serde_json::to_value(&spec.kind).map_err(|e| e.to_string())?;
            let name = value["type"].as_str().unwrap_or_default().to_owned();
            let kind = read_modifier(&name, Some(&spec.kind), settings)?;
            check_target(scene, id, &kind)?;
            get(scene, id)?.modifiers[*index] = ModifierSpec { enabled: enabled.unwrap_or(spec.enabled), kind };
            check_errors(scene, id, *index)?;
            Ok(format!("changed modifier {index} of {}", names(scene, &[id])))
        }
        SceneOp::MoveModifier { object, index, to } => {
            let id = one(scene, object.as_deref())?;
            modifier_at(scene, id, *index)?;
            modifier_at(scene, id, *to)?;
            let o = get(scene, id)?;
            let m = o.modifiers.remove(*index);
            o.modifiers.insert(*to, m);
            Ok(format!("moved modifier {index} to {to}"))
        }
        SceneOp::RemoveModifier { object, index } => {
            let id = one(scene, object.as_deref())?;
            let label = modifier_at(scene, id, *index)?.kind.label();
            get(scene, id)?.modifiers.remove(*index);
            Ok(format!("removed {label}"))
        }
        SceneOp::ApplyModifiers { object, index } => {
            let id = one(scene, object.as_deref())?;
            if let Some(i) = index {
                modifier_at(scene, id, *i)?;
            }
            let n = apply_modifiers(scene, id, index.map_or(usize::MAX, |i| i + 1))?;
            Ok(format!("applied {n} modifiers of {}", names(scene, &[id])))
        }
        SceneOp::Material {
            name,
            color,
            metallic,
            roughness,
            emission,
            emission_strength,
            subsurface,
            subsurface_radius,
            bump,
            bump_size,
            hair,
            clearcoat,
            clearcoat_roughness,
            transmission,
            ior,
            alpha,
            color_map,
            normal_map,
            normal_strength,
            roughness_map,
            metallic_map,
            ao_map,
            alpha_map,
            emission_map,
            uv_scale,
            uv_offset,
            objects,
        } => {
            let ids = objects.as_ref().map(|l| targets(scene, Some(l))).transpose()?.unwrap_or_default();
            // Auto-load any file paths passed to texture map arguments before taking &mut Material.
            let c_map = color_map.as_deref().map(|s| resolve_image_arg(scene, s, true)).transpose()?;
            let n_map = normal_map.as_deref().map(|s| resolve_image_arg(scene, s, false)).transpose()?;
            let r_map = roughness_map.as_deref().map(|s| resolve_image_arg(scene, s, false)).transpose()?;
            let m_map = metallic_map.as_deref().map(|s| resolve_image_arg(scene, s, false)).transpose()?;
            let a_map = ao_map.as_deref().map(|s| resolve_image_arg(scene, s, false)).transpose()?;
            let al_map = alpha_map.as_deref().map(|s| resolve_image_arg(scene, s, false)).transpose()?;
            let e_map = emission_map.as_deref().map(|s| resolve_image_arg(scene, s, true)).transpose()?;

            let is_new = scene.material(name).is_none();
            if is_new {
                scene.materials.push(Material { name: name.clone(), ..Default::default() });
            }
            let m = scene.materials.iter_mut().find(|m| m.name == *name).ok_or("gone")?;
            if let Some(c) = color {
                m.color = c.linear()?;
            }
            if let Some(v) = metallic {
                m.metallic = v.clamp(0.0, 1.0);
            }
            if let Some(v) = roughness {
                m.roughness = v.clamp(0.0, 1.0);
            }
            if let Some(c) = emission {
                m.emission = c.linear()?;
                if emission_strength.is_none() && m.emission_strength == 0.0 {
                    m.emission_strength = 1.0;
                }
            }
            if let Some(v) = emission_strength {
                m.emission_strength = v.max(0.0);
            }
            if let Some(v) = subsurface {
                m.subsurface = v.clamp(0.0, 1.0);
            }
            if let Some(v) = subsurface_radius {
                m.subsurface_radius = v.clamp(0.0, 1e6);
            }
            if let Some(v) = bump {
                m.bump = v.clamp(0.0, 1.0);
            }
            if let Some(v) = bump_size {
                m.bump_size = v.map(|x| x.clamp(1e-6, 1e6));
            }
            if let Some(v) = hair {
                m.hair = *v;
            }
            if let Some(v) = clearcoat {
                m.clearcoat = v.clamp(0.0, 1.0);
            }
            if let Some(v) = clearcoat_roughness {
                m.clearcoat_roughness = v.clamp(0.01, 1.0);
            }
            if let Some(v) = transmission {
                m.transmission = v.clamp(0.0, 1.0);
            }
            if let Some(v) = ior {
                m.ior = v.clamp(1.0, 3.0);
            }
            if let Some(v) = alpha {
                m.alpha = v.clamp(0.0, 1.0);
            }
            if let Some(v) = normal_strength {
                m.normal_strength = v.clamp(0.0, 4.0);
            }
            if let Some(v) = c_map {
                m.color_map = v;
            }
            if let Some(v) = n_map {
                m.normal_map = v;
            }
            if let Some(v) = r_map {
                m.roughness_map = v;
            }
            if let Some(v) = m_map {
                m.metallic_map = v;
            }
            if let Some(v) = a_map {
                m.ao_map = v;
            }
            if let Some(v) = al_map {
                m.alpha_map = v;
            }
            if let Some(v) = e_map {
                m.emission_map = v;
            }
            if let Some(v) = uv_scale {
                m.uv_scale = v.map(|x| if x.is_finite() && x.abs() > 1e-6 { x } else { 1.0 });
            }
            if let Some(v) = uv_offset {
                m.uv_offset = v.map(|x| if x.is_finite() { x } else { 0.0 });
            }
            for id in &ids {
                give_material(scene, *id, name)?;
            }
            let verb = if is_new { "made" } else { "changed" };
            Ok(if ids.is_empty() {
                format!("{verb} material \"{name}\"")
            } else {
                format!("{verb} material \"{name}\", used by {}", names(scene, &ids))
            })
        }
        SceneOp::DeleteMaterial { name } => {
            need_material(scene, name)?;
            scene.materials.retain(|m| m.name != *name);
            for o in &mut scene.objects {
                if let Some(slot) = o.materials.iter().position(|m| m == name) {
                    let o = Arc::make_mut(o);
                    o.materials.remove(slot);
                    if let ObjectKind::Mesh(m) = &mut o.kind {
                        let slot = slot as i32;
                        let moved = mesh::material_indices(m)
                            .into_iter()
                            .map(|i| if i == slot { 0 } else { i - i32::from(i > slot) })
                            .collect();
                        mesh::set_material_indices(Arc::make_mut(m), moved);
                    }
                }
            }
            Ok(format!("deleted material \"{name}\""))
        }
        SceneOp::RenameMaterial { material, name } => {
            need_material(scene, material)?;
            let name = name.trim();
            if name.is_empty() {
                return Err("a name can't be empty".into());
            }
            if name == material {
                return Ok("the name is the same".into());
            }
            let new = unique(name, |n| scene.materials.iter().any(|m| m.name == n));
            for o in scene.objects.iter_mut().filter(|o| o.materials.contains(material)) {
                for m in Arc::make_mut(o).materials.iter_mut().filter(|m| *m == material) {
                    m.clone_from(&new);
                }
            }
            for m in scene.materials.iter_mut().filter(|m| m.name == *material) {
                m.name.clone_from(&new);
            }
            Ok(format!("material \"{material}\" is now \"{new}\""))
        }
        SceneOp::SetMode { mode, object } => {
            if let Some(n) = object {
                let id = find(scene, n)?;
                scene.select_only(&[id]);
            }
            if matches!(*mode, Mode::Edit | Mode::Sculpt) {
                let o = scene.active().ok_or("no object is active; select a mesh first")?;
                if o.mesh().is_none() {
                    return Err(format!("\"{}\" is not a mesh", o.name));
                }
                let id = o.id;
                if !o.selected {
                    get(scene, id)?.selected = true;
                }
            }
            scene.mode = *mode;
            let label = match mode {
                Mode::Object => "object",
                Mode::Edit => "edit",
                Mode::Sculpt => "sculpt",
            };
            Ok(format!("{label} mode"))
        }
        SceneOp::SetSelectMode { mode } => {
            let old = std::mem::replace(&mut scene.select_mode, *mode);
            if old != *mode
                && let Some(id) = scene.editing().map(|o| o.id)
                && let ObjectKind::Mesh(m) = &mut get(scene, id)?.kind
            {
                let mut sel = Selection::of(m);
                sel.flush(m, *mode);
                sel.store(Arc::make_mut(m));
            }
            Ok(format!("selecting by {}", format!("{mode:?}").to_lowercase()))
        }
        _ => Err("this command has no work here".into()),
    }
}

/// `ends` are the radii at the root and the tip.
fn add_strands(
    scene: &mut Scene,
    name: &str,
    paths: &[Vec<V3>],
    ends: [f32; 2],
    colors: &[Color],
    material: Option<&str>,
) -> Result<String, String> {
    if ends.iter().any(|r| !r.is_finite() || *r < 0.0) || ends == [0.0; 2] {
        return Err("\"radius\" must be above 0".into());
    }
    if !colors.is_empty() && colors.len() != paths.len() {
        return Err(format!("{} paths but {} colors", paths.len(), colors.len()));
    }
    let old = scene.by_name(name).and_then(|o| Some((o.id, o.mesh()?.clone())));
    let mut m = match &old {
        Some((_, m)) if m.faces_num() > 0 || (m.verts_num() > 0 && mesh::radii(m).is_none()) => {
            return Err(format!("\"{name}\" is there already and isn't made of strands; choose another name"));
        }
        Some((_, m)) => (**m).clone(),
        None => MeshData { face_offsets: vec![0], ..Default::default() },
    };
    let mut radii = mesh::radii(&m).unwrap_or_default();
    let mut paint = mesh::colors(&m).unwrap_or_else(|| vec![[0; 4]; m.verts_num()]);
    for (i, path) in paths.iter().enumerate() {
        if path.len() < 2 || path.iter().flatten().any(|x| !x.is_finite()) {
            return Err(format!("path {i} needs 2 or more points with finite places"));
        }
        let first = i32::try_from(m.positions.len()).map_err(|_| "too many vertices")?;
        let color = colors.get(i).map_or(Ok([0; 4]), Color::paint)?;
        let last = path.len() - 1;
        for (k, &p) in path.iter().enumerate() {
            let t = k as f32 / last as f32;
            m.positions.push(p);
            radii.push(ends[0] + (ends[1] - ends[0]) * t);
            paint.push(color);
            if k > 0 {
                m.edges.push([first + k as i32 - 1, first + k as i32]);
            }
        }
    }
    let (n, total) = (paths.len(), m.positions.len());
    // Whatever else there was per element, such as a selection, doesn't fit the new number of them.
    m.attributes = Default::default();
    mesh::set_radii(&mut m, radii);
    mesh::set_colors(&mut m, paint);
    let id = match old {
        Some((id, _)) => {
            get(scene, id)?.kind = ObjectKind::Mesh(Arc::new(m));
            id
        }
        None => scene.add_object(name, ObjectKind::Mesh(Arc::new(m)), Vec3::ZERO),
    };
    if let Some(m) = material {
        give_material(scene, id, m)?;
    }
    scene.mode = Mode::Object;
    scene.select_only(&[id]);
    Ok(format!("{} has {n} more strands, {total} points in all", names(scene, &[id])))
}

fn children_worlds(scene: &Scene, id: u32) -> Vec<(u32, Mat4)> {
    let Some(name) = scene.by_id(id).map(|o| o.name.clone()) else { return Vec::new() };
    scene.objects.iter().filter(|o| o.parent.as_ref() == Some(&name)).map(|o| (o.id, scene.placed(o))).collect()
}

fn put_back(scene: &mut Scene, worlds: Vec<(u32, Mat4)>) -> Result<(), String> {
    for (id, world) in worlds {
        let base = scene.parent_world(scene.by_id(id).ok_or("gone")?);
        get(scene, id)?.set_local(base.inverse() * world);
    }
    Ok(())
}

fn modifier_at(scene: &Scene, id: u32, index: usize) -> Result<&ModifierSpec, String> {
    let o = scene.by_id(id).ok_or("gone")?;
    o.modifiers.get(index).ok_or_else(|| format!("\"{}\" has {} modifiers, numbered from 0", o.name, o.modifiers.len()))
}

/// Refuses a modifier that can't work, so the one who added it hears why.
fn check_errors(scene: &Scene, id: u32, index: usize) -> Result<(), String> {
    let done = evaluate(scene, id, index + 1).ok_or("no mesh")?;
    if done.mesh.faces_num() > 20_000_000 {
        return Err("that would make more than 20 million faces".into());
    }
    match done.errors.get(index) {
        Some(Some(e)) => Err(format!("the modifier can't work here: {e}")),
        _ => Ok(()),
    }
}

fn mesh_op(scene: &mut Scene, object: Option<&str>, on: Option<&crate::query::Query>, op: &MeshOp) -> Result<String, String> {
    let id = one(scene, object)?;
    let o = Arc::clone(scene.by_id(id).ok_or("gone")?);
    let name = o.name.clone();
    let mut m = (**o.mesh().ok_or_else(|| format!("\"{name}\" is not a mesh"))?).clone();
    let mut place = crate::edit::Place { world: scene.world(&o), mode: scene.select_mode };
    let action = if let MeshOp::SelectElements { action } = op { *action } else { Action::Set };
    if let Some(q) = on {
        crate::edit::select_on(&mut m, &mut place, q, action)?;
    } else if matches!(op, MeshOp::SelectElements { .. }) {
        return Err("select_elements needs \"on\"".into());
    }
    if scene.mode == Mode::Edit && scene.active == Some(id) {
        scene.select_mode = place.mode;
    }
    let before = [m.verts_num(), m.edges.len(), m.faces_num()];
    match op {
        MeshOp::Separate { name: new_name } => {
            let sel = Selection::of(&m);
            if !sel.faces.contains(&true) {
                return Err("no faces selected".into());
            }
            if !sel.faces.contains(&false) {
                return Err("all faces are selected, so nothing would be left".into());
            }
            // One gets the selected faces, the other the rest.
            let keep = |selected: bool| -> Result<MeshData, String> {
                let mut part = m.clone();
                let mut s = sel.clone();
                if selected {
                    s.faces.iter_mut().for_each(|f| *f = !*f);
                }
                s.flush(&part, SelectMode::Face);
                s.store(&mut part);
                let at = crate::edit::Place { world: place.world, mode: SelectMode::Face };
                crate::edit::run(&part, &at, &MeshOp::DeleteElements { what: crate::command::DeleteKind::Faces })
            };
            let (part, rest) = (keep(true)?, keep(false)?);
            scene.next_id += 1;
            let mut new = (*o).clone();
            new.id = scene.next_id;
            new.name = scene.unique_name(new_name.as_deref().unwrap_or(&name));
            new.kind = ObjectKind::Mesh(Arc::new(part));
            new.selected = true;
            let said = format!("moved {} faces to \"{}\"", sel.counts()[2], new.name);
            scene.objects.push(Arc::new(new));
            get(scene, id)?.kind = ObjectKind::Mesh(Arc::new(rest));
            return Ok(said);
        }
        MeshOp::AssignMaterial { material } => {
            need_material(scene, material)?;
            let sel = Selection::of(&m);
            if !sel.faces.contains(&true) {
                return Err("no faces selected".into());
            }
            let o = get(scene, id)?;
            if o.materials.is_empty() && sel.faces.contains(&false) {
                // Slot 0 stays what the other faces have now: no material.
                o.materials.push(String::new());
            }
            let slot = slot_of(o, material);
            let mut all = mesh::material_indices(&m);
            all.iter_mut().zip(&sel.faces).filter(|(_, s)| **s).for_each(|(i, _)| *i = slot);
            mesh::set_material_indices(&mut m, all);
            o.kind = ObjectKind::Mesh(Arc::new(m));
            return Ok(format!("{} faces of \"{name}\" are \"{material}\" now", sel.counts()[2]));
        }
        MeshOp::UvUnwrap { method, scale, margin, axis } => {
            let said = crate::uv::unwrap(&mut m, *method, *scale, *margin, *axis)?;
            get(scene, id)?.kind = ObjectKind::Mesh(Arc::new(m));
            return Ok(format!("\"{name}\": {said}"));
        }
        MeshOp::UvTransform { scale, rotate, offset } => {
            let said = crate::uv::transform(&mut m, *scale, *rotate, *offset)?;
            get(scene, id)?.kind = ObjectKind::Mesh(Arc::new(m));
            return Ok(format!("\"{name}\": {said}"));
        }
        MeshOp::PaintTexture { color, points, radius, strength, hardness } => {
            if points.is_empty() {
                return Err("paint_texture needs at least one world point".into());
            }
            if mesh::uvs(&m).is_none() {
                crate::uv::unwrap(&mut m, crate::uv::UvMethod::Smart, 1.0, 0.02, crate::modifier::Axis::Z)?;
                get(scene, id)?.kind = ObjectKind::Mesh(Arc::new(m.clone()));
            }
            let mat_name = ensure_paint_canvas(scene, id)?;
            let canvas_name = scene
                .material(&mat_name)
                .and_then(|mat| mat.color_map.clone())
                .ok_or("paint canvas missing")?;
            let rgba = color.paint()?;
            let to_local = place.world.inverse();
            let mut uv_pts = Vec::with_capacity(points.len());
            for pt in points {
                let local = to_local.transform_point3(finite(*pt, "points")?);
                if let Some(uv) = crate::uv::nearest_uv(&m, local) {
                    uv_pts.push(uv);
                }
            }
            if uv_pts.is_empty() {
                return Err("could not project any brush points onto the mesh UVs".into());
            }
            let canvas = scene.image_mut(&canvas_name).ok_or("paint canvas missing")?;
            let r_uv = radius.clamp(0.002, 0.5);
            for win in uv_pts.windows(2) {
                let a = glam::Vec2::from_array(win[0]);
                let b = glam::Vec2::from_array(win[1]);
                let dist = a.distance(b);
                // Avoid streaking across UV seam jumps
                let steps = if dist > 0.35 { 1 } else { ((dist / (r_uv * 0.35)).ceil() as usize).clamp(1, 64) };
                for s in 0..=steps {
                    let t = s as f32 / steps as f32;
                    let p = a.lerp(b, t);
                    crate::texture::paint_uv_dab(canvas, [p.x, p.y], r_uv, rgba, *strength, *hardness);
                }
            }
            if uv_pts.len() == 1 {
                crate::texture::paint_uv_dab(canvas, uv_pts[0], r_uv, rgba, *strength, *hardness);
            }
            return Ok(format!("painted {} stroke points on \"{name}\" texture \"{canvas_name}\"", uv_pts.len()));
        }
        MeshOp::Sculpt { brush, points, radius, strength, symmetry_x, front_faces_only, stencil, detail_size } => {
            let stencil_img = match stencil.as_deref() {
                Some(s) if !s.trim().is_empty() => {
                    let img_name = resolve_image_arg(scene, s, false)?;
                    img_name.and_then(|n| scene.image(&n).cloned())
                }
                _ => None,
            };
            let params = crate::sculpt::StrokeParams {
                brush: *brush,
                points,
                radius: *radius,
                strength: *strength,
                symmetry_x: *symmetry_x,
                front_faces_only: *front_faces_only,
                stencil: stencil_img.as_deref(),
                detail_size: *detail_size,
            };
            let touched = crate::sculpt::apply_stroke(&mut m, place.world, &params)?;
            get(scene, id)?.kind = ObjectKind::Mesh(Arc::new(m));
            return Ok(format!("sculpted \"{name}\" ({brush:?}, {touched} vertices affected)"));
        }
        MeshOp::ClearSculptMask {} => {
            crate::sculpt::clear_mask(&mut m);
            get(scene, id)?.kind = ObjectKind::Mesh(Arc::new(m));
            return Ok(format!("cleared sculpt mask on \"{name}\""));
        }
        _ => {}
    }
    let m = crate::edit::run(&m, &place, op)?;
    let after = [m.verts_num(), m.edges.len(), m.faces_num()];
    let [v, e, f] = Selection::of(&m).counts();
    get(scene, id)?.kind = ObjectKind::Mesh(Arc::new(m));
    let change = if before == after {
        String::new()
    } else {
        format!("; the mesh went from {}/{}/{} to {}/{}/{} vertices/edges/faces", before[0], before[1], before[2], after[0], after[1], after[2])
    };
    Ok(format!("\"{name}\": {v} vertices, {e} edges, {f} faces selected{change}"))
}
