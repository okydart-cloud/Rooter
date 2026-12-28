//! Our own file: `.rooter`. Eight bytes of name and version, then, compressed with zstd, a JSON
//! description of the scene and after it the arrays of the meshes one after another.

use crate::anim::{Channel, Clock};
use crate::modifier::ModifierSpec;
use crate::rig::ArmatureData;
use crate::scene::{Aim, Light, Material, Object, ObjectKind, Scene, World};
use crate::texture::{HdriData, ImageData};
use blenkernel::attribute_storage::{AttrData, AttrDomain, AttrType, AttrValues, Attribute};
use bmesh::MeshData;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;

const MAGIC: &[u8; 8] = b"ROOTER01";
pub const EXTENSION: &str = "rooter";

#[derive(Serialize, Deserialize)]
struct Header {
    materials: Vec<Material>,
    #[serde(default)]
    world: World,
    #[serde(default)]
    clock: Clock,
    objects: Vec<ObjectEntry>,
    meshes: Vec<MeshEntry>,
    active: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    images: Vec<ImageEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hdri: Option<HdriEntry>,
}

#[derive(Serialize, Deserialize)]
struct ImageEntry {
    name: String,
    width: u32,
    height: u32,
    srgb: bool,
    png_bytes: usize,
}

#[derive(Serialize, Deserialize)]
struct HdriEntry {
    name: String,
    width: u32,
    height: u32,
}

#[derive(Serialize, Deserialize)]
struct ObjectEntry {
    name: String,
    location: [f32; 3],
    rotation: [f32; 3],
    scale: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent: Option<String>,
    visible: bool,
    selected: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    modifiers: Vec<ModifierSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    materials: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    shapes: BTreeMap<String, f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    aim: Option<Aim>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    animation: Vec<Channel>,
    #[serde(flatten)]
    data: DataEntry,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum DataEntry {
    /// A number in `meshes`.
    Mesh { mesh: usize },
    Light { light: Light },
    Camera { fov: f32 },
    Armature { armature: ArmatureData },
    Empty,
}

#[derive(Serialize, Deserialize)]
struct MeshEntry {
    verts: usize,
    edges: usize,
    faces: usize,
    corners: usize,
    attributes: Vec<AttributeEntry>,
}

#[derive(Serialize, Deserialize)]
struct AttributeEntry {
    name: String,
    domain: i64,
    /// The kernel's number of the type.
    ty: i64,
    /// One value stands for all.
    single: bool,
    count: usize,
}

fn mesh_entry(m: &MeshData, blob: &mut Vec<u8>) -> MeshEntry {
    blob.extend(bytemuck::cast_slice::<_, u8>(&m.positions));
    blob.extend(bytemuck::cast_slice::<_, u8>(&m.edges));
    let offsets: &[i32] = if m.face_offsets.is_empty() { &[0] } else { &m.face_offsets };
    blob.extend(bytemuck::cast_slice::<_, u8>(offsets));
    blob.extend(bytemuck::cast_slice::<_, u8>(&m.corner_verts));
    blob.extend(bytemuck::cast_slice::<_, u8>(&m.corner_edges));
    let attributes = m
        .attributes
        .iter()
        .map(|a| {
            let v = a.data.values();
            blob.extend(v.as_bytes());
            AttributeEntry {
                name: a.name.clone(),
                domain: a.domain as i64,
                ty: v.kind() as i64,
                single: matches!(a.data, AttrData::Single(_)),
                count: v.len(),
            }
        })
        .collect();
    MeshEntry {
        verts: m.positions.len(),
        edges: m.edges.len(),
        faces: m.faces_num(),
        corners: m.corner_verts.len(),
        attributes,
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Result<&'a [u8], String> {
        if n > self.0.len() {
            return Err("the file is cut short".into());
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }

    fn array<T: bytemuck::AnyBitPattern>(&mut self, n: usize) -> Result<Vec<T>, String> {
        let size = n.checked_mul(size_of::<T>()).ok_or("a size in the file is impossible")?;
        Ok(bytemuck::pod_collect_to_vec_any(self.bytes(size)?))
    }
}

/// `pod_collect_to_vec` for types that are only readable.
mod bytemuck {
    pub use ::bytemuck::{AnyBitPattern, cast_slice};
    pub fn pod_collect_to_vec_any<T: AnyBitPattern>(bytes: &[u8]) -> Vec<T> {
        bytes.chunks_exact(size_of::<T>()).map(::bytemuck::pod_read_unaligned).collect()
    }
}

fn read_mesh(e: &MeshEntry, r: &mut Reader<'_>) -> Result<MeshData, String> {
    let mut m = MeshData {
        positions: r.array(e.verts)?,
        edges: r.array(e.edges)?,
        face_offsets: r.array(e.faces + 1)?,
        corner_verts: r.array(e.corners)?,
        corner_edges: r.array(e.corners)?,
        ..Default::default()
    };
    for a in &e.attributes {
        let kind = AttrType::from_dna(a.ty).ok_or_else(|| format!("unknown attribute type {}", a.ty))?;
        let domain = AttrDomain::from_dna(a.domain).ok_or("unknown attribute domain")?;
        let size = a.count.checked_mul(kind.size()).ok_or("a size in the file is impossible")?;
        // The kernel reads values in place and wants them aligned, which bytes in a stream aren't.
        let words: Vec<u64> = r
            .bytes(size)?
            .chunks(8)
            .map(|c| {
                let mut w = [0; 8];
                w[..c.len()].copy_from_slice(c);
                u64::from_ne_bytes(w)
            })
            .collect();
        let values = AttrValues::from_bytes(kind, bytemuck::cast_slice(&words), a.count)
            .ok_or("an attribute is cut short")?
            .into_owned();
        let data = if a.single { AttrData::Single(values) } else { AttrData::Array(values) };
        m.attributes.add(Attribute { name: a.name.clone(), domain, data });
    }
    // Everything after this trusts the numbers, so a damaged file stops here.
    crate::mesh::to_bmesh(&m, crate::scene::SelectMode::Vertex).map_err(|e| format!("a mesh is damaged: {e}"))?;
    Ok(m)
}

/// A scene as the bytes of a file.
pub fn to_bytes(scene: &Scene) -> Result<Vec<u8>, String> {
    let mut blob = Vec::new();
    let mut meshes = Vec::new();
    let mut seen: HashMap<*const MeshData, usize> = HashMap::new();
    let mut objects = Vec::new();
    for o in &scene.objects {
        let data = match &o.kind {
            ObjectKind::Mesh(m) => DataEntry::Mesh {
                mesh: *seen.entry(Arc::as_ptr(m)).or_insert_with(|| {
                    meshes.push(mesh_entry(m, &mut blob));
                    meshes.len() - 1
                }),
            },
            ObjectKind::Light(l) => DataEntry::Light { light: l.clone() },
            ObjectKind::Camera { fov } => DataEntry::Camera { fov: *fov },
            ObjectKind::Armature(a) => DataEntry::Armature { armature: (**a).clone() },
            ObjectKind::Empty => DataEntry::Empty,
        };
        objects.push(ObjectEntry {
            name: o.name.clone(),
            location: o.location.into(),
            rotation: o.rotation.into(),
            scale: o.scale.into(),
            parent: o.parent.clone(),
            visible: o.visible,
            selected: o.selected,
            modifiers: o.modifiers.clone(),
            materials: o.materials.clone(),
            shapes: o.shapes.clone(),
            aim: o.aim.clone(),
            animation: (*o.anim).clone(),
            data,
        });
    }
    let mut images = Vec::with_capacity(scene.images.len());
    for img in &scene.images {
        let png = crate::texture::encode_png(img)?;
        blob.extend_from_slice(&png);
        images.push(ImageEntry {
            name: img.name.clone(),
            width: img.width,
            height: img.height,
            srgb: img.srgb,
            png_bytes: png.len(),
        });
    }
    let hdri = scene.hdri.as_ref().map(|h| {
        blob.extend(bytemuck::cast_slice::<_, u8>(&h.rgb));
        HdriEntry { name: h.name.clone(), width: h.width, height: h.height }
    });
    let header = Header {
        materials: scene.materials.clone(),
        world: scene.world.clone(),
        clock: scene.clock,
        objects,
        meshes,
        active: scene.active().map(|o| o.name.clone()),
        images,
        hdri,
    };
    let json = serde_json::to_vec(&header).map_err(|e| e.to_string())?;
    let mut plain = Vec::with_capacity(json.len() + blob.len() + 8);
    plain.extend((json.len() as u64).to_le_bytes());
    plain.extend(json);
    plain.extend(blob);
    let mut out = MAGIC.to_vec();
    out.extend(zstd::encode_all(plain.as_slice(), 3).map_err(|e| e.to_string())?);
    Ok(out)
}

pub fn from_bytes(bytes: &[u8]) -> Result<Scene, String> {
    let body = bytes.strip_prefix(MAGIC.as_slice()).ok_or("this is not a Rooter file, or one of a newer version")?;
    let plain = zstd::decode_all(body).map_err(|e| format!("the file is damaged: {e}"))?;
    let mut r = Reader(&plain);
    let len = r.array::<u64>(1)?[0];
    let json = r.bytes(usize::try_from(len).map_err(|_| "a size in the file is impossible")?)?;
    let h: Header = serde_json::from_slice(json).map_err(|e| format!("the file is damaged: {e}"))?;
    let meshes: Vec<Arc<MeshData>> =
        h.meshes.iter().map(|e| read_mesh(e, &mut r).map(Arc::new)).collect::<Result<_, _>>()?;
    let mut images = Vec::with_capacity(h.images.len());
    for e in &h.images {
        let png = r.bytes(e.png_bytes)?;
        let img = crate::texture::load_image_bytes(&e.name, png, e.srgb)?;
        images.push(Arc::new(ImageData {
            name: e.name.clone(),
            width: img.width,
            height: img.height,
            pixels: img.pixels,
            srgb: e.srgb,
        }));
    }
    let hdri = match &h.hdri {
        Some(e) => {
            let count = (e.width as usize).checked_mul(e.height as usize).ok_or("bad HDRI size")?;
            let rgb: Vec<[f32; 3]> = r.array(count)?;
            Some(Arc::new(HdriData { name: e.name.clone(), width: e.width, height: e.height, rgb: Arc::new(rgb) }))
        }
        None => None,
    };
    let mut scene = Scene { materials: h.materials, images, hdri, world: h.world, clock: h.clock, ..Default::default() };
    for e in h.objects {
        let kind = match e.data {
            DataEntry::Mesh { mesh } => ObjectKind::Mesh(Arc::clone(meshes.get(mesh).ok_or("a mesh is missing")?)),
            DataEntry::Light { light } => ObjectKind::Light(light),
            DataEntry::Camera { fov } => ObjectKind::Camera { fov },
            DataEntry::Armature { armature } => ObjectKind::Armature(Arc::new(armature)),
            DataEntry::Empty => ObjectKind::Empty,
        };
        scene.next_id += 1;
        scene.objects.push(Arc::new(Object {
            id: scene.next_id,
            name: e.name,
            kind,
            location: e.location.into(),
            rotation: e.rotation.into(),
            scale: e.scale.into(),
            parent: e.parent,
            visible: e.visible,
            selected: e.selected,
            modifiers: e.modifiers,
            materials: e.materials,
            shapes: e.shapes,
            aim: e.aim,
            // One without keys would have no value.
            anim: Arc::new(e.animation.into_iter().filter(|c| !c.keys.is_empty()).collect()),
        }));
    }
    scene.active = h.active.and_then(|n| scene.by_name(&n).map(|o| o.id));
    Ok(scene)
}

/// Writes a file so that a crash or a full disk can't leave half of one: into a new file first, which
/// then takes the place of the old. The old one is kept as `.rooter1`.
pub fn save(scene: &Scene, path: &Path) -> Result<(), String> {
    write_whole(path, &to_bytes(scene)?, true)
}

/// See [`save`].
pub fn write_whole(path: &Path, bytes: &[u8], backup: bool) -> Result<(), String> {
    let say = |e: std::io::Error| format!("can't write {}: {e}", path.display());
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    std::fs::write(&temp, bytes).map_err(say)?;
    if backup && path.exists() {
        let mut old = path.as_os_str().to_owned();
        old.push("1");
        std::fs::copy(path, old).map_err(say)?;
    }
    std::fs::rename(&temp, path).map_err(say)
}

pub fn open(path: &Path) -> Result<Scene, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    from_bytes(&bytes)
}
