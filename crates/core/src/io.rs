//! Other programs' files: OBJ, STL, glTF (GLB) in and out, Blender's .blend in.
//!
//! Files with Y up are turned to our Z up when read and back when written.

use crate::command::{to_linear, to_srgb};
use crate::draw;
use crate::mesh::{self, ix};
use crate::modifier::evaluate;
use crate::scene::{Material, Object, ObjectKind, Scene, unique};
use bmesh::MeshData;
use glam::{Mat4, Vec3};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

pub const IMPORTS: [&str; 5] = ["obj", "stl", "glb", "gltf", "blend"];
pub const EXPORTS: [&str; 3] = ["glb", "obj", "stl"];

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn stem(path: &Path) -> String {
    path.file_stem().map_or_else(|| "Imported".into(), |s| s.to_string_lossy().into_owned())
}

/// (x, y, z) with Y up as Z up.
fn from_y_up() -> Mat4 {
    Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)
}

/// Adds what is in a file to a scene and selects it. What was left out is said.
pub fn import(scene: &mut Scene, path: &Path) -> Result<String, String> {
    let before = scene.objects.len();
    let read = || std::fs::read(path).map_err(|e| format!("can't read {}: {e}", path.display()));
    let note = match extension(path).as_str() {
        "obj" => import_obj(scene, &String::from_utf8_lossy(&read()?), path)?,
        "stl" => import_stl(scene, &read()?, &stem(path))?,
        "glb" | "gltf" => import_gltf(scene, &read()?, path)?,
        "blend" => import_blend(scene, path)?,
        e => return Err(format!("can't import .{e} files; there are: {}", IMPORTS.join(", "))),
    };
    let new: Vec<u32> = scene.objects[before..].iter().map(|o| o.id).collect();
    if new.is_empty() {
        return Err("there is nothing in the file that can be used".into());
    }
    scene.mode = crate::scene::Mode::Object;
    scene.select_only(&new);
    Ok(format!("imported {} objects{note}", new.len()))
}

fn add_mesh(scene: &mut Scene, name: &str, m: MeshData, world: Mat4, materials: Vec<String>) {
    let id = scene.add_object(name, ObjectKind::Mesh(Arc::new(m)), Vec3::ZERO);
    if let Some(o) = scene.by_id_mut(id) {
        o.set_local(world);
        o.materials = materials;
    }
}

/// Adds a material under a free name, and gives that name.
fn add_material(scene: &mut Scene, mut m: Material) -> String {
    m.name = unique(&m.name, |n| scene.material(n).is_some());
    scene.materials.push(m.clone());
    m.name
}

fn import_obj(scene: &mut Scene, text: &str, path: &Path) -> Result<String, String> {
    struct Part {
        name: String,
        faces: Vec<Vec<u32>>,
        face_uvs: Vec<Vec<[f32; 2]>>,
        slots: Vec<i32>,
        materials: Vec<String>,
        smooth: bool,
    }
    let new_part = |name: String| Part {
        name,
        faces: vec![],
        face_uvs: vec![],
        slots: vec![],
        materials: vec![],
        smooth: false,
    };
    let mut verts: Vec<[f32; 3]> = Vec::new();
    let mut texcoords: Vec<[f32; 2]> = Vec::new();
    let mut parts = vec![new_part(stem(path))];
    let mut library: HashMap<String, Material> = HashMap::new();
    let mut material = String::new();
    let mut skipped = 0;
    for (n, line) in text.lines().enumerate() {
        let mut words = line.split_whitespace();
        let bad = || format!("line {} can't be read: {line}", n + 1);
        match words.next() {
            Some("v") => {
                let mut p = [0.0; 3];
                for x in &mut p {
                    *x = words.next().and_then(|w| w.parse().ok()).ok_or_else(bad)?;
                }
                verts.push(p);
            }
            Some("vt") => {
                let u: f32 = words.next().and_then(|w| w.parse().ok()).unwrap_or(0.0);
                let v: f32 = words.next().and_then(|w| w.parse().ok()).unwrap_or(0.0);
                texcoords.push([u, v]);
            }
            Some("o" | "g") => {
                let name = line.trim()[1..].trim();
                let name = if name.is_empty() { "Object".to_owned() } else { name.to_owned() };
                match parts.last_mut() {
                    Some(p) if p.faces.is_empty() => p.name = name,
                    _ => parts.push(new_part(name)),
                }
            }
            Some("s") => {
                if let Some(p) = parts.last_mut() {
                    p.smooth = !matches!(words.next(), Some("off" | "0") | None);
                }
            }
            Some("usemtl") => material = line.trim()[6..].trim().to_owned(),
            Some("mtllib") => {
                let file = path.with_file_name(line.trim()[6..].trim());
                if let Ok(text) = std::fs::read_to_string(&file) {
                    read_mtl(scene, &text, &file, &mut library);
                }
            }
            Some("f") => {
                let mut face = Vec::new();
                let mut fuvs = Vec::new();
                for w in words {
                    let mut segs = w.split('/');
                    let i: i64 = segs.next().and_then(|i| i.parse().ok()).ok_or_else(bad)?;
                    let i = if i < 0 { verts.len() as i64 + i } else { i - 1 };
                    face.push(u32::try_from(i).ok().filter(|&i| (i as usize) < verts.len()).ok_or_else(bad)?);
                    let uv = segs
                        .next()
                        .and_then(|s| s.parse::<i64>().ok())
                        .and_then(|ti| {
                            let idx = if ti < 0 { texcoords.len() as i64 + ti } else { ti - 1 };
                            u32::try_from(idx).ok().and_then(|u| texcoords.get(u as usize).copied())
                        })
                        .unwrap_or([0.0, 0.0]);
                    fuvs.push(uv);
                }
                let mut sorted = face.clone();
                sorted.sort_unstable();
                sorted.dedup();
                if face.len() < 3 || sorted.len() != face.len() {
                    skipped += 1;
                    continue;
                }
                let Some(p) = parts.last_mut() else { continue };
                let slot = p.materials.iter().position(|m| *m == material).unwrap_or_else(|| {
                    p.materials.push(material.clone());
                    p.materials.len() - 1
                });
                p.slots.push(slot as i32);
                p.faces.push(face);
                p.face_uvs.push(fuvs);
            }
            _ => {}
        }
    }
    let mut names: HashMap<String, String> = HashMap::from([(String::new(), String::new())]);
    for mut p in parts.into_iter().filter(|p| !p.faces.is_empty()) {
        // Only the vertices this part uses.
        let mut map: HashMap<u32, u32> = HashMap::new();
        let mut own = Vec::new();
        for v in p.faces.iter_mut().flatten() {
            *v = *map.entry(*v).or_insert_with(|| {
                own.push(verts[*v as usize]);
                own.len() as u32 - 1
            });
        }
        let mut m = mesh::from_faces(own, &p.faces)?;
        if !texcoords.is_empty() {
            let flat_uvs: Vec<[f32; 2]> = p.face_uvs.into_iter().flatten().collect();
            crate::uv::set_uvs(&mut m, flat_uvs);
        }
        mesh::set_material_indices(&mut m, p.slots);
        mesh::set_flat(&mut m, !p.smooth);
        let mut slots = Vec::new();
        for want in &p.materials {
            if !names.contains_key(want) {
                let made = library.remove(want).unwrap_or(Material { name: want.clone(), ..Default::default() });
                let name = add_material(scene, made);
                names.insert(want.clone(), name);
            }
            slots.push(names[want].clone());
        }
        if slots.iter().all(String::is_empty) {
            slots.clear();
        }
        add_mesh(scene, &p.name, m, from_y_up(), slots);
    }
    Ok(if skipped > 0 { format!("; left out {skipped} faces with repeated corners") } else { String::new() })
}

fn read_mtl(scene: &mut Scene, text: &str, mtl_path: &Path, out: &mut HashMap<String, Material>) {
    let mut at = Material::default();
    let mut keep = |m: &Material| {
        if m.name != "Material" {
            out.insert(m.name.clone(), m.clone());
        }
    };
    let load_rel = |scene: &mut Scene, rest: &str, srgb: bool| -> Option<String> {
        let rel = rest.split_whitespace().last()?;
        let file = mtl_path.with_file_name(rel);
        let img = crate::texture::load_image(&file, None, srgb).ok()?;
        Some(scene.put_image(img))
    };
    for line in text.lines() {
        let mut w = line.split_whitespace();
        let key = w.next().unwrap_or_default();
        let rest = line.trim().strip_prefix(key).unwrap_or("").trim();
        let nums: Vec<f32> = w.filter_map(|x| x.parse().ok()).collect();
        match (key, nums.as_slice()) {
            ("newmtl", _) => {
                keep(&at);
                at = Material { name: rest.into(), ..Default::default() };
            }
            ("Kd", [r, g, b, ..]) => at.color = [*r, *g, *b].map(to_linear),
            ("Pm", [m, ..]) => at.metallic = *m,
            ("Pr", [r, ..]) => at.roughness = *r,
            ("d", [a, ..]) => at.alpha = a.clamp(0.0, 1.0),
            ("Ns", [s, ..]) => at.roughness = 1.0 - (s / 1000.0).clamp(0.0, 1.0).sqrt(),
            ("Ke", [r, g, b, ..]) if r + g + b > 0.0 => {
                at.emission = [*r, *g, *b];
                at.emission_strength = 1.0;
            }
            ("map_Kd", _) => at.color_map = load_rel(scene, rest, true),
            ("map_Bump" | "bump" | "norm", _) => at.normal_map = load_rel(scene, rest, false),
            ("map_Pr" | "map_Ns", _) => at.roughness_map = load_rel(scene, rest, false),
            ("map_Pm", _) => at.metallic_map = load_rel(scene, rest, false),
            ("map_d", _) => at.alpha_map = load_rel(scene, rest, false),
            ("map_Ke", _) => at.emission_map = load_rel(scene, rest, true),
            _ => {}
        }
    }
    keep(&at);
}

/// Joins vertices at the very same place, and makes a mesh of the triangles.
fn weld(tris: &[[[f32; 3]; 3]]) -> Result<MeshData, String> {
    let mut map: HashMap<[u32; 3], u32> = HashMap::new();
    let mut verts = Vec::new();
    let mut faces = Vec::with_capacity(tris.len());
    for t in tris {
        let f = t.map(|p| {
            // Adding 0 makes -0 and 0 the same.
            *map.entry(p.map(|x| (x + 0.0).to_bits())).or_insert_with(|| {
                verts.push(p);
                verts.len() as u32 - 1
            })
        });
        if f[0] != f[1] && f[1] != f[2] && f[0] != f[2] {
            faces.push(f.to_vec());
        }
    }
    mesh::from_faces(verts, &faces)
}

fn import_stl(scene: &mut Scene, bytes: &[u8], name: &str) -> Result<String, String> {
    let count = bytes.get(80..84).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let mut tris = Vec::new();
    if bytes.len() >= 84 && bytes.len() - 84 == count * 50 {
        for t in bytes[84..].chunks_exact(50) {
            let f = |i: usize| f32::from_le_bytes([t[i], t[i + 1], t[i + 2], t[i + 3]]);
            tris.push([0, 1, 2].map(|v| [0, 1, 2].map(|a| f(12 + v * 12 + a * 4))));
        }
    } else {
        let text = String::from_utf8_lossy(bytes);
        let mut points = Vec::new();
        for line in text.lines() {
            if let Some(rest) = line.trim().strip_prefix("vertex") {
                let p: Vec<f32> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                points.push(<[f32; 3]>::try_from(p).map_err(|_| format!("can't read: {line}"))?);
            }
        }
        tris.extend(points.chunks_exact(3).map(|p| [p[0], p[1], p[2]]));
    }
    if tris.is_empty() {
        return Err("there are no triangles in the file".into());
    }
    add_mesh(scene, name, weld(&tris)?, Mat4::IDENTITY, Vec::new());
    Ok(String::new())
}

fn import_gltf(scene: &mut Scene, bytes: &[u8], path: &Path) -> Result<String, String> {
    let gltf = gltf::Gltf::from_slice(bytes).map_err(|e| format!("can't read the glTF: {e}"))?;
    let mut blob = gltf.blob.clone();
    let mut buffers = Vec::new();
    for b in gltf.buffers() {
        buffers.push(match b.source() {
            gltf::buffer::Source::Bin => blob.take().ok_or("the file has no binary part")?,
            gltf::buffer::Source::Uri(u) if u.starts_with("data:") => {
                decode_base64(u.split_once(',').map_or("", |(_, d)| d)).ok_or("bad base64 data")?
            }
            gltf::buffer::Source::Uri(u) => {
                // Only files beside this one: a model must not make us read others.
                let name = u.replace("%20", " ");
                if name.contains("..") || name.contains(':') || name.starts_with(['/', '\\']) {
                    return Err(format!("the glTF points outside its folder: {u}"));
                }
                std::fs::read(path.with_file_name(name)).map_err(|e| format!("can't read {u}: {e}"))?
            }
        });
    }

    // Decode all embedded or relative images from the glTF!
    let mut raw_images: Vec<Option<(String, Vec<u8>)>> = Vec::new();
    for (idx, img) in gltf.images().enumerate() {
        let label = img.name().map(str::to_owned).unwrap_or_else(|| format!("{}_tex_{idx}", stem(path)));
        let data = match img.source() {
            gltf::image::Source::View { view, .. } => buffers
                .get(view.buffer().index())
                .and_then(|b| b.get(view.offset()..view.offset() + view.length()))
                .map(|s| s.to_vec()),
            gltf::image::Source::Uri { uri, .. } if uri.starts_with("data:") => {
                decode_base64(uri.split_once(',').map_or("", |(_, d)| d))
            }
            gltf::image::Source::Uri { uri, .. } => {
                let name = uri.replace("%20", " ");
                if !name.contains("..") && !name.contains(':') && !name.starts_with(['/', '\\']) {
                    std::fs::read(path.with_file_name(name)).ok()
                } else {
                    None
                }
            }
        };
        raw_images.push(data.map(|b| (label, b)));
    }

    let load_tex = |scene: &mut Scene, tex_idx: usize, srgb: bool, suffix: &str| -> Option<String> {
        let (label, bytes) = raw_images.get(tex_idx)?.as_ref()?;
        let name = if suffix.is_empty() { label.clone() } else { format!("{label}_{suffix}") };
        if scene.image(&name).is_some() {
            return Some(name);
        }
        let img = crate::texture::load_image_bytes(&name, bytes, srgb).ok()?;
        Some(scene.put_image(img))
    };

    let mut loaded_tex_count = 0usize;
    let materials: Vec<String> = gltf
        .materials()
        .map(|m| {
            let pbr = m.pbr_metallic_roughness();
            let [r, g, b, a] = pbr.base_color_factor();
            let e = m.emissive_factor();
            let color_map = pbr
                .base_color_texture()
                .and_then(|info| load_tex(scene, info.texture().source().index(), true, ""));
            let normal_map = m
                .normal_texture()
                .and_then(|info| load_tex(scene, info.texture().source().index(), false, "nrm"));
            let normal_strength = m.normal_texture().map_or(1.0, |n| n.scale());
            // glTF packs roughness in Green (ch 1) and metallic in Blue (ch 2) of metallicRoughnessTexture.
            let (mut roughness_map, mut metallic_map) = (None, None);
            if let Some(info) = pbr.metallic_roughness_texture() {
                if let Some((label, bytes)) = raw_images.get(info.texture().source().index()).and_then(Option::as_ref) {
                    if let Ok(mr) = crate::texture::load_image_bytes(label, bytes, false) {
                        let r_img = crate::texture::extract_channel(&mr, 1, &format!("{label}_rough"));
                        let m_img = crate::texture::extract_channel(&mr, 2, &format!("{label}_metal"));
                        roughness_map = Some(scene.put_image(r_img));
                        metallic_map = Some(scene.put_image(m_img));
                    }
                }
            }
            let ao_map = m
                .occlusion_texture()
                .and_then(|info| load_tex(scene, info.texture().source().index(), false, "ao"));
            let emission_map = m
                .emissive_texture()
                .and_then(|info| load_tex(scene, info.texture().source().index(), true, "em"));
            let alpha_map = if m.alpha_mode() != gltf::material::AlphaMode::Opaque {
                pbr.base_color_texture().and_then(|info| {
                    let (label, bytes) = raw_images.get(info.texture().source().index())?.as_ref()?;
                    let base = crate::texture::load_image_bytes(label, bytes, false).ok()?;
                    let a_img = crate::texture::extract_channel(&base, 3, &format!("{label}_alpha"));
                    Some(scene.put_image(a_img))
                })
            } else {
                None
            };
            if color_map.is_some() || normal_map.is_some() || roughness_map.is_some() {
                loaded_tex_count += 1;
            }
            let made = Material {
                name: m.name().unwrap_or("Material").into(),
                color: [r, g, b],
                metallic: pbr.metallic_factor(),
                roughness: pbr.roughness_factor(),
                emission: e,
                emission_strength: if e.iter().sum::<f32>() > 0.0 || emission_map.is_some() { 1.0 } else { 0.0 },
                alpha: if m.alpha_mode() == gltf::material::AlphaMode::Opaque { 1.0 } else { a },
                color_map,
                normal_map,
                normal_strength,
                roughness_map,
                metallic_map,
                ao_map,
                alpha_map,
                emission_map,
                ..Default::default()
            };
            add_material(scene, made)
        })
        .collect();

    let Some(root) = gltf.default_scene().or_else(|| gltf.scenes().next()) else {
        return Err("the glTF has no scene".into());
    };
    let mut queue: Vec<_> = root.nodes().map(|n| (n, from_y_up())).collect();
    let turn = from_y_up();
    while let Some((node, parent)) = queue.pop() {
        let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
        queue.extend(node.children().map(|c| (c, world)));
        let Some(gm) = node.mesh() else { continue };
        let mut tris: Vec<[[f32; 3]; 3]> = Vec::new();
        let mut tri_uvs: Vec<[[f32; 2]; 3]> = Vec::new();
        let mut has_uv = false;
        let mut slots = Vec::new();
        let mut used: Vec<String> = Vec::new();
        for p in gm.primitives().filter(|p| p.mode() == gltf::mesh::Mode::Triangles) {
            let r = p.reader(|b| buffers.get(b.index()).map(Vec::as_slice));
            let Some(pos) = r.read_positions() else { continue };
            let pos: Vec<[f32; 3]> = pos.map(|p| turn.transform_point3(p.into()).to_array()).collect();
            let uvs_raw: Vec<[f32; 2]> = r
                .read_tex_coords(0)
                .map(|tc| tc.into_f32().map(|[u, v]| [u, 1.0 - v]).collect())
                .unwrap_or_default();
            if !uvs_raw.is_empty() {
                has_uv = true;
            }
            let index: Vec<u32> =
                r.read_indices().map_or_else(|| (0..pos.len() as u32).collect(), |i| i.into_u32().collect());
            let name = p.material().index().and_then(|i| materials.get(i)).cloned().unwrap_or_default();
            let slot = used.iter().position(|u| *u == name).unwrap_or_else(|| {
                used.push(name);
                used.len() - 1
            });
            for t in index.chunks_exact(3) {
                let corner = |i: u32| pos.get(i as usize).copied().ok_or("an index is out of range");
                let tp = [corner(t[0])?, corner(t[1])?, corner(t[2])?];
                if tp[0] != tp[1] && tp[1] != tp[2] && tp[0] != tp[2] {
                    tris.push(tp);
                    tri_uvs.push([
                        uvs_raw.get(t[0] as usize).copied().unwrap_or([0.0; 2]),
                        uvs_raw.get(t[1] as usize).copied().unwrap_or([0.0; 2]),
                        uvs_raw.get(t[2] as usize).copied().unwrap_or([0.0; 2]),
                    ]);
                    slots.push(slot as i32);
                }
            }
        }
        if tris.is_empty() {
            continue;
        }
        let mut m = weld(&tris)?;
        if has_uv {
            let flat_uvs: Vec<[f32; 2]> = tri_uvs.into_iter().flatten().collect();
            if flat_uvs.len() == m.corner_verts.len() {
                crate::uv::set_uvs(&mut m, flat_uvs);
            }
        }
        mesh::set_material_indices(&mut m, slots);
        mesh::set_flat(&mut m, false);
        mesh::set_sharp_by_angle(&mut m, Some(30.0));
        if used.iter().all(String::is_empty) {
            used.clear();
        }
        let name = node.name().or(gm.name()).unwrap_or("Object").to_owned();
        add_mesh(scene, &name, m, world * turn.inverse(), used);
    }
    Ok(if loaded_tex_count > 0 { format!(" with PBR textures on {loaded_tex_count} materials") } else { String::new() })
}

fn decode_base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut bits, mut n) = (0u32, 0);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(v);
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    Some(out)
}

/// Blender's own files: meshes, their materials' plain settings and where they are. Read by the
/// kernel's port of Blender's file code.
fn import_blend(scene: &mut Scene, path: &Path) -> Result<String, String> {
    use blenkernel::attribute_storage::AttributeStorage;
    let file = blenloader::BlendFile::open(path).map_err(|e| format!("can't read the .blend: {e}"))?;
    let shown = blenkernel::DisplayScene::read(&file);
    let mut meshes: HashMap<u32, Arc<MeshData>> = HashMap::new();
    let mut materials: HashMap<u32, String> = HashMap::new();
    let mut other = 0;
    let mut modified = 0;
    for o in shown.objects.iter() {
        let world = Mat4::from_cols_array_2d(&o.world.0);
        let is_mesh = shown.mesh_objects().any(|m| m.object == o.object);
        let (true, Some(block)) = (is_mesh, o.data) else {
            other += 1;
            continue;
        };
        let mesh = match meshes.get(&block) {
            Some(m) => Arc::clone(m),
            None => {
                let b = file.block(block).ok_or("a mesh is missing in the file")?;
                let m = blenkernel::Mesh::read(b).map_err(|e| format!("mesh of \"{}\": {}", o.name, e.0))?;
                let sizes = [m.verts_num(), m.edges.len(), m.faces_num(), m.corners_num()];
                let mut attributes = AttributeStorage::default();
                for a in AttributeStorage::read_mesh(b, sizes).iter() {
                    // The shape is in the arrays already.
                    if !matches!(a.name.as_str(), "position" | ".edge_verts" | ".corner_vert" | ".corner_edge") {
                        attributes.add(blenkernel::attribute_storage::Attribute {
                            name: a.name.clone(),
                            domain: a.domain,
                            data: match &a.data {
                                blenkernel::attribute_storage::AttrData::Array(v) => {
                                    blenkernel::attribute_storage::AttrData::Array(v.clone().into_owned())
                                }
                                blenkernel::attribute_storage::AttrData::Single(v) => {
                                    blenkernel::attribute_storage::AttrData::Single(v.clone().into_owned())
                                }
                            },
                        });
                    }
                }
                let flat = m.sharp_faces.clone();
                let slots = m.material_indices.as_ref().map(|v| v.to_vec());
                let mut data = MeshData {
                    positions: m.positions.to_vec(),
                    edges: m.edges.to_vec(),
                    face_offsets: m.face_offsets.to_vec(),
                    corner_verts: m.corner_verts.to_vec(),
                    corner_edges: m.corner_edges.to_vec(),
                    attributes,
                    ..Default::default()
                };
                if let Some(flat) = flat.filter(|f| f.len() == data.faces_num()) {
                    mesh::set_bools(
                        &mut data,
                        mesh::SHARP_FACE,
                        blenkernel::attribute_storage::AttrDomain::Face,
                        &flat,
                    );
                }
                if let Some(s) = slots.filter(|s| s.len() == data.faces_num()) {
                    mesh::set_material_indices(&mut data, s);
                }
                mesh::clear_selection(&mut data);
                mesh::to_bmesh(&data, crate::scene::SelectMode::Vertex)
                    .map_err(|e| format!("mesh of \"{}\" is damaged: {e}", o.name))?;
                let data = Arc::new(data);
                meshes.insert(block, Arc::clone(&data));
                data
            }
        };
        let mut slots = Vec::new();
        for (b, d) in o.material_blocks.iter().zip(&o.materials) {
            slots.push(match b {
                None => String::new(),
                Some(b) => {
                    if !materials.contains_key(b) {
                        let name = file.block(*b).map_or_else(|| "Material".into(), |b| b.id_name());
                        let made = Material {
                            name,
                            color: d.color,
                            metallic: d.metallic,
                            roughness: d.roughness,
                            ..Default::default()
                        };
                        let name = add_material(scene, made);
                        materials.insert(*b, name);
                    }
                    materials[b].clone()
                }
            });
        }
        if slots.iter().all(String::is_empty) {
            slots.clear();
        }
        let has_modifiers = file
            .block(o.object)
            .and_then(|b| b.first())
            .is_some_and(|s| s.list("modifiers").next().is_some());
        modified += usize::from(has_modifiers);
        let id = scene.add_object(&o.name, ObjectKind::Mesh(mesh), Vec3::ZERO);
        if let Some(new) = scene.by_id_mut(id) {
            new.set_local(world);
            new.materials = slots;
        }
    }
    let mut note = String::new();
    if other > 0 {
        let _ = write!(note, "; left out {other} that are not meshes");
    }
    if modified > 0 {
        let _ = write!(note, "; {modified} have modifiers in Blender, which are not read yet");
    }
    Ok(note)
}

/// What an export writes: shown meshes after their modifiers.
struct Item<'a> {
    object: &'a Object,
    mesh: Arc<MeshData>,
    world: Mat4,
}

fn items<'a>(scene: &'a Scene, only_selected: bool) -> Result<Vec<Item<'a>>, String> {
    let list: Vec<Item<'a>> = scene
        .objects
        .iter()
        .filter(|o| scene.is_shown(o) && (o.selected || !only_selected))
        .filter_map(|o| {
            let e = evaluate(scene, o.id, usize::MAX)?;
            Some(Item { object: o, mesh: e.mesh, world: scene.world(o) })
        })
        .filter(|i| i.mesh.faces_num() > 0)
        .collect();
    if list.is_empty() { Err("there are no meshes to export".into()) } else { Ok(list) }
}

/// Writes the shown meshes, or the selected ones, by the file's ending.
pub fn export(scene: &Scene, path: &Path, only_selected: bool) -> Result<String, String> {
    let list = items(scene, only_selected)?;
    let bytes = match extension(path).as_str() {
        "stl" => export_stl(&list),
        "obj" => {
            let mtl = path.with_extension("mtl");
            let name = mtl.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let (obj, lib) = export_obj(scene, &list, &name);
            crate::file::write_whole(&mtl, lib.as_bytes(), false)?;
            obj.into_bytes()
        }
        "glb" => export_glb(scene, &list)?,
        e => return Err(format!("can't export .{e} files; there are: {}", EXPORTS.join(", "))),
    };
    crate::file::write_whole(path, &bytes, false)?;
    Ok(format!("wrote {} objects to {} ({} KB)", list.len(), path.display(), bytes.len().div_ceil(1024)))
}

fn export_stl(list: &[Item<'_>]) -> Vec<u8> {
    let mut out = vec![0u8; 84];
    let mut n = 0u32;
    for i in list {
        let flip = i.world.determinant() < 0.0;
        let s = draw::surface(&i.mesh, false);
        for t in s.triangles.chunks_exact(3) {
            let mut p = [0, 1, 2].map(|k| i.world.transform_point3(s.corners[t[k] as usize].pos.into()));
            if flip {
                p.swap(1, 2);
            }
            let normal = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero();
            for v in [normal, p[0], p[1], p[2]] {
                v.to_array().iter().for_each(|x| out.extend(x.to_le_bytes()));
            }
            out.extend([0, 0]);
            n += 1;
        }
    }
    out[80..84].copy_from_slice(&n.to_le_bytes());
    out
}

fn export_obj(scene: &Scene, list: &[Item<'_>], mtl_name: &str) -> (String, String) {
    let mut out = format!("# Rooter\nmtllib {mtl_name}\n");
    let mut lib = String::from("# Rooter\n");
    for m in &scene.materials {
        let c = m.color.map(to_srgb);
        let _ = write!(
            lib,
            "\nnewmtl {}\nKd {} {} {}\nPm {}\nPr {}\n",
            m.name, c[0], c[1], c[2], m.metallic, m.roughness
        );
        if m.emission_strength > 0.0 {
            let e = m.emission.map(|x| x * m.emission_strength);
            let _ = writeln!(lib, "Ke {} {} {}", e[0], e[1], e[2]);
        }
    }
    let to_y_up = from_y_up().inverse();
    let mut base = 1;
    for i in list {
        let _ = writeln!(out, "o {}", i.object.name);
        let world = to_y_up * i.world;
        for p in &i.mesh.positions {
            let p = world.transform_point3((*p).into());
            let _ = writeln!(out, "v {} {} {}", p.x, p.y, p.z);
        }
        let slots = mesh::material_indices(&i.mesh);
        let flat = mesh::bools(&i.mesh, mesh::SHARP_FACE, i.mesh.faces_num());
        let flip = i.world.determinant() < 0.0;
        let mut now: Option<(i32, bool)> = None;
        for f in 0..i.mesh.faces_num() {
            if now != Some((slots[f], flat[f])) {
                now = Some((slots[f], flat[f]));
                if let Some(m) = i.object.materials.get(ix(slots[f])).filter(|m| !m.is_empty()) {
                    let _ = writeln!(out, "usemtl {m}");
                }
                let _ = writeln!(out, "s {}", if flat[f] { "off" } else { "1" });
            }
            out.push('f');
            let mut corners: Vec<usize> = i.mesh.face(f).collect();
            if flip {
                corners.reverse();
            }
            for c in corners {
                let _ = write!(out, " {}", ix(i.mesh.corner_verts[c]) + base);
            }
            out.push('\n');
        }
        base += i.mesh.verts_num();
    }
    (out, lib)
}

fn export_glb(scene: &Scene, list: &[Item<'_>]) -> Result<Vec<u8>, String> {
    let to_y_up = from_y_up().inverse();
    let mut bin: Vec<u8> = Vec::new();
    let (mut views, mut accessors, mut meshes, mut nodes) = (vec![], vec![], vec![], vec![]);
    let mut used: Vec<&str> = Vec::new();
    for i in list {
        // Vertices are written in Y up, and the matrix is that of Y up spaces on both sides.
        let world = to_y_up * i.world * to_y_up.inverse();
        let s = draw::surface(&i.mesh, false);
        let mut primitives = Vec::new();
        for part in &s.parts {
            let mut map: HashMap<u32, u32> = HashMap::new();
            let (mut pos, mut normal, mut uv_out, mut index) =
                (Vec::<Vec3>::new(), Vec::<Vec3>::new(), Vec::<[f32; 2]>::new(), Vec::<u32>::new());
            for &c in &s.triangles[part.first as usize..(part.first + part.count) as usize] {
                index.push(*map.entry(c).or_insert_with(|| {
                    let v = &s.corners[c as usize];
                    pos.push(to_y_up.transform_point3(v.pos.into()));
                    normal.push(to_y_up.transform_vector3(draw::unfold(v.normal)));
                    // Flip V back to glTF top-left origin convention
                    uv_out.push([v.uv[0], 1.0 - v.uv[1]]);
                    pos.len() as u32 - 1
                }));
            }
            let mut put = |bytes: Vec<u8>, target: u32, info: Value| {
                views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len(), "target": target}));
                bin.extend(bytes);
                let mut a = info;
                a["bufferView"] = (views.len() - 1).into();
                accessors.push(a);
                accessors.len() - 1
            };
            let bytes = |v: &[Vec3]| v.iter().flat_map(|p| p.to_array()).flat_map(f32::to_le_bytes).collect::<Vec<u8>>();
            let uv_bytes: Vec<u8> = uv_out.iter().flat_map(|p| *p).flat_map(f32::to_le_bytes).collect();
            let lo = pos.iter().copied().fold(Vec3::MAX, Vec3::min);
            let hi = pos.iter().copied().fold(Vec3::MIN, Vec3::max);
            let p = put(
                bytes(&pos),
                34962,
                json!({"componentType": 5126, "count": pos.len(), "type": "VEC3", "min": lo.to_array(), "max": hi.to_array()}),
            );
            let n = put(bytes(&normal), 34962, json!({"componentType": 5126, "count": pos.len(), "type": "VEC3"}));
            let t = put(uv_bytes, 34962, json!({"componentType": 5126, "count": uv_out.len(), "type": "VEC2"}));
            let e = put(
                index.iter().flat_map(|i| i.to_le_bytes()).collect(),
                34963,
                json!({"componentType": 5125, "count": index.len(), "type": "SCALAR"}),
            );
            let mut prim = json!({"attributes": {"POSITION": p, "NORMAL": n, "TEXCOORD_0": t}, "indices": e});
            if let Some(name) = i.object.materials.get(part.slot as usize).filter(|m| scene.material(m).is_some()) {
                let at = used.iter().position(|u| u == name).unwrap_or_else(|| {
                    used.push(name);
                    used.len() - 1
                });
                prim["material"] = at.into();
            }
            primitives.push(prim);
        }
        meshes.push(json!({"name": i.object.name, "primitives": primitives}));
        nodes.push(json!({"name": i.object.name, "mesh": meshes.len() - 1, "matrix": world.to_cols_array()}));
    }
    let mut strong = false;
    let mut glb_images: Vec<Value> = Vec::new();
    let mut glb_textures: Vec<Value> = Vec::new();
    let mut img_cache: HashMap<String, usize> = HashMap::new();
    let mut embed_image = |name: &str| -> Option<usize> {
        if let Some(&idx) = img_cache.get(name) {
            return Some(idx);
        }
        let img = scene.image(name)?;
        let png_bytes = crate::texture::encode_png(img).ok()?;
        let pad = bin.len().next_multiple_of(4) - bin.len();
        bin.resize(bin.len() + pad, 0);
        let offset = bin.len();
        bin.extend_from_slice(&png_bytes);
        views.push(json!({"buffer": 0, "byteOffset": offset, "byteLength": png_bytes.len()}));
        let bv = views.len() - 1;
        glb_images.push(json!({"bufferView": bv, "mimeType": "image/png", "name": name}));
        let idx = glb_textures.len();
        glb_textures.push(json!({"source": glb_images.len() - 1}));
        img_cache.insert(name.to_owned(), idx);
        Some(idx)
    };
    let materials: Vec<Value> = used
        .iter()
        .filter_map(|n| scene.material(n))
        .map(|m| {
            let [r, g, b] = m.color;
            let mut pbr = json!({
                "baseColorFactor": [r, g, b, m.alpha], "metallicFactor": m.metallic, "roughnessFactor": m.roughness
            });
            if let Some(t) = m.color_map.as_deref().and_then(&mut embed_image) {
                pbr["baseColorTexture"] = json!({"index": t});
            }
            let mut v = json!({"name": m.name, "pbrMetallicRoughness": pbr});
            if let Some(t) = m.normal_map.as_deref().and_then(&mut embed_image) {
                v["normalTexture"] = json!({"index": t, "scale": m.normal_strength});
            }
            if let Some(t) = m.ao_map.as_deref().and_then(&mut embed_image) {
                v["occlusionTexture"] = json!({"index": t});
            }
            if m.alpha < 0.999 || m.alpha_map.is_some() {
                v["alphaMode"] = json!("BLEND");
            }
            if m.emission_strength > 0.0 {
                v["emissiveFactor"] = json!(m.emission.map(|x| (x * m.emission_strength.min(1.0)).clamp(0.0, 1.0)));
                if let Some(t) = m.emission_map.as_deref().and_then(&mut embed_image) {
                    v["emissiveTexture"] = json!({"index": t});
                }
                if m.emission_strength > 1.0 {
                    strong = true;
                    v["extensions"] = json!({"KHR_materials_emissive_strength": {"emissiveStrength": m.emission_strength}});
                }
            }
            v
        })
        .collect();
    let mut root = json!({
        "asset": {"version": "2.0", "generator": "Rooter"},
        "scene": 0,
        "scenes": [{"nodes": (0..nodes.len()).collect::<Vec<_>>()}],
        "nodes": nodes, "meshes": meshes, "accessors": accessors, "bufferViews": views,
        "buffers": [{"byteLength": bin.len()}],
    });
    if !glb_images.is_empty() {
        root["images"] = glb_images.into();
        root["textures"] = glb_textures.into();
    }
    if !materials.is_empty() {
        root["materials"] = materials.into();
    }
    if strong {
        root["extensionsUsed"] = json!(["KHR_materials_emissive_strength"]);
    }
    let mut text = serde_json::to_vec(&root).map_err(|e| e.to_string())?;
    text.resize(text.len().next_multiple_of(4), b' ');
    bin.resize(bin.len().next_multiple_of(4), 0);
    let total = 12 + 8 + text.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    let word = |n: usize| u32::try_from(n).map(u32::to_le_bytes).map_err(|_| "the file would be over 4 GB".to_owned());
    out.extend(b"glTF");
    out.extend(2u32.to_le_bytes());
    out.extend(word(total)?);
    out.extend(word(text.len())?);
    out.extend(b"JSON");
    out.extend(text);
    out.extend(word(bin.len())?);
    out.extend(b"BIN\0");
    out.extend(bin);
    Ok(out)
}
