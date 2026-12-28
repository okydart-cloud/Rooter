//! What a scene holds. Cloning one is cheap: objects and meshes are shared until they change, which
//! is what makes undo snapshots small.

use crate::anim::{Channel, Clock};
use crate::modifier::ModifierSpec;
use crate::rig::ArmatureData;
use crate::texture::{HdriData, ImageData};
use bmesh::MeshData;
use glam::{EulerRot, Mat4, Quat, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Object,
    Edit,
    Sculpt,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SelectMode {
    #[default]
    Vertex,
    Edge,
    Face,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LightKind {
    Point,
    Sun,
    /// A round panel that shines to one side, as a softbox does.
    Area,
    /// A focused cone light with controllable outer angle and edge softness.
    Spot,
}

fn default_spot_angle() -> f32 {
    45.0
}
fn default_spot_blend() -> f32 {
    0.25
}
fn one_f32() -> f32 {
    1.0
}
fn default_ior() -> f32 {
    1.5
}
fn default_uv_scale() -> [f32; 2] {
    [1.0, 1.0]
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Light {
    pub kind: LightKind,
    /// Linear.
    pub color: [f32; 3],
    /// Watts for a point, spot or area, W/m2 for a sun, as in Blender.
    pub power: f32,
    /// The diameter, or for a sun the angle in degrees. Larger ones cast softer shadows.
    #[serde(default)]
    pub size: f32,
    /// Full cone angle in degrees (Spot light).
    #[serde(default = "default_spot_angle")]
    pub spot_angle: f32,
    /// Cone edge softness 0..1 (Spot light).
    #[serde(default = "default_spot_blend")]
    pub spot_blend: f32,
}

/// What is around the scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct World {
    /// Linear RGB, seen behind everything in rendered shading when `show_hdri` is false.
    pub background: [f32; 3],
    /// How strong the light from all around is.
    pub light: f32,
    /// Optional HDRI environment name (stored in `Scene::hdri`).
    #[serde(default)]
    pub hdri: Option<String>,
    /// Environment rotation in degrees around Z.
    #[serde(default)]
    pub rotation: f32,
    /// Whether the HDRI panorama is visible directly as the rendered background.
    #[serde(default)]
    pub show_hdri: bool,
    /// Camera exposure multiplier for AgX tone mapping (1.0 default).
    #[serde(default = "one_f32")]
    pub exposure: f32,
}

impl Default for World {
    fn default() -> Self {
        Self {
            background: [0.15, 0.155, 0.17],
            light: 1.0,
            hdri: None,
            rotation: 0.0,
            show_hdri: false,
            exposure: 1.0,
        }
    }
}

#[derive(Clone, Debug)]
pub enum ObjectKind {
    Mesh(Arc<MeshData>),
    Light(Light),
    /// Vertical field of view in degrees.
    Camera { fov: f32 },
    Armature(Arc<ArmatureData>),
    Empty,
}

/// What an object stays turned towards.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Aim {
    /// The name of another object.
    pub at: String,
    /// It turns this many degrees away from its own rotation at most.
    pub limit: f32,
}

#[derive(Clone, Debug)]
pub struct Object {
    /// Never used twice in a session; names can change, this does not.
    pub id: u32,
    /// Unique in the scene.
    pub name: String,
    pub kind: ObjectKind,
    pub location: Vec3,
    /// Degrees, applied X then Y then Z.
    pub rotation: Vec3,
    pub scale: Vec3,
    pub parent: Option<String>,
    pub visible: bool,
    pub selected: bool,
    pub modifiers: Vec<ModifierSpec>,
    /// Material names by slot; a face's `material_index` picks one.
    pub materials: Vec<String>,
    /// How much each shape of its mesh is on. Those that are off aren't in it.
    pub shapes: BTreeMap<String, f32>,
    pub aim: Option<Aim>,
    pub anim: Arc<Vec<Channel>>,
}

impl Object {
    /// How much a shape is on.
    #[must_use]
    pub fn shape(&self, name: &str) -> f32 {
        self.shapes.get(name).copied().unwrap_or(0.0)
    }

    pub fn set_shape(&mut self, name: &str, value: f32) {
        if value == 0.0 {
            self.shapes.remove(name);
        } else {
            self.shapes.insert(name.to_owned(), value);
        }
    }

    #[must_use]
    pub fn mesh(&self) -> Option<&Arc<MeshData>> {
        if let ObjectKind::Mesh(m) = &self.kind { Some(m) } else { None }
    }

    #[must_use]
    pub fn armature(&self) -> Option<&Arc<ArmatureData>> {
        if let ObjectKind::Armature(a) = &self.kind { Some(a) } else { None }
    }

    #[must_use]
    pub fn local(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, euler_quat(self.rotation), self.location)
    }

    pub fn set_local(&mut self, m: Mat4) {
        let (s, r, t) = m.to_scale_rotation_translation();
        self.scale = clean(s);
        // Many angles say the same. The nearest are taken, so that what goes from the old to the new
        // doesn't spin, and none change when nothing was turned.
        if euler_quat(self.rotation).dot(r).abs() < 0.999_999_9 {
            self.rotation = clean(near_euler(quat_euler(r), self.rotation));
        }
        self.location = clean(t);
    }

    /// Its own matrix when it turns towards `at`, a point in the space of its parent.
    fn local_towards(&self, at: Vec3, limit: f32) -> Mat4 {
        let own = euler_quat(self.rotation);
        let Some(to) = (at - self.location).try_normalize() else { return self.local() };
        let looks = matches!(self.kind, ObjectKind::Camera { .. } | ObjectKind::Light(_));
        let front = own * if looks { Vec3::NEG_Z } else { Vec3::NEG_Y };
        let turned = if looks {
            euler_quat(crate::exec::aim(self.location, at))
        } else {
            Quat::from_rotation_arc(front, to) * own
        };
        let angle = front.angle_between(to).to_degrees();
        let turned = if angle > limit { own.slerp(turned, limit / angle) } else { turned };
        Mat4::from_scale_rotation_translation(self.scale, turned.normalize(), self.location)
    }

    #[must_use]
    pub fn kind_name(&self) -> &'static str {
        match &self.kind {
            ObjectKind::Mesh(_) => "mesh",
            ObjectKind::Light(_) => "light",
            ObjectKind::Camera { .. } => "camera",
            ObjectKind::Armature(_) => "armature",
            ObjectKind::Empty => "empty",
        }
    }
}

/// Rounds away the dust of matrix decomposition, so a panel shows 90 and not 89.99999.
fn clean(v: Vec3) -> Vec3 {
    Vec3::from_array(v.to_array().map(|x| {
        let r = (x * 1e4).round() / 1e4;
        if (x - r).abs() < 2e-5 { r + 0.0 } else { x }
    }))
}

#[must_use]
pub fn euler_quat(deg: Vec3) -> Quat {
    Quat::from_euler(EulerRot::ZYX, deg.z.to_radians(), deg.y.to_radians(), deg.x.to_radians())
}

#[must_use]
pub fn quat_euler(q: Quat) -> Vec3 {
    let (z, y, x) = q.to_euler(EulerRot::ZYX);
    Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())
}

/// The angles that turn the same way as `new` and are nearest to `old`.
fn near_euler(new: Vec3, old: Vec3) -> Vec3 {
    let near = |v: Vec3| v - ((v - old) / 360.0).round() * 360.0;
    let (a, b) = (near(new), near(Vec3::new(new.x + 180.0, 180.0 - new.y, new.z + 180.0)));
    let far = |v: Vec3| (v - old).abs().element_sum();
    if far(b) < far(a) - 1e-3 { b } else { a }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Material {
    pub name: String,
    /// Linear RGB.
    pub color: [f32; 3],
    pub metallic: f32,
    pub roughness: f32,
    /// Linear RGB, times `emission_strength`.
    pub emission: [f32; 3],
    pub emission_strength: f32,
    /// How much of the light goes into the surface and comes out beside, as in skin and wax.
    pub subsurface: f32,
    /// How far it goes there, in units.
    pub subsurface_radius: f32,
    /// How deep the fine relief is, and how large along X, Y and Z.
    pub bump: f32,
    pub bump_size: [f32; 3],
    /// Shines as hair does, along its strands.
    pub hair: bool,
    /// Glossy clearcoat layer (car paint, lacquer, wet eye cornea): 0 to 1.
    pub clearcoat: f32,
    /// Roughness of the clearcoat layer: 0 to 1.
    pub clearcoat_roughness: f32,
    /// Glass / water transmission: 0 (opaque) to 1 (clear glass).
    pub transmission: f32,
    /// Index of refraction for glass/water (1.5 glass, 1.33 water).
    #[serde(default = "default_ior")]
    pub ior: f32,
    /// Opacity: 1 opaque, < 1 transparent.
    #[serde(default = "one_f32")]
    pub alpha: f32,
    /// PBR image texture map names in `Scene::images`.
    pub color_map: Option<String>,
    pub normal_map: Option<String>,
    #[serde(default = "one_f32")]
    pub normal_strength: f32,
    pub roughness_map: Option<String>,
    pub metallic_map: Option<String>,
    pub ao_map: Option<String>,
    pub alpha_map: Option<String>,
    pub emission_map: Option<String>,
    /// UV tiling multiplier [u, v] and offset [u, v].
    #[serde(default = "default_uv_scale")]
    pub uv_scale: [f32; 2],
    #[serde(default)]
    pub uv_offset: [f32; 2],
}

impl Default for Material {
    fn default() -> Self {
        Self {
            name: "Material".into(),
            color: [0.8; 3],
            metallic: 0.0,
            roughness: 0.5,
            emission: [1.0; 3],
            emission_strength: 0.0,
            subsurface: 0.0,
            subsurface_radius: 0.05,
            bump: 0.0,
            bump_size: [0.02; 3],
            hair: false,
            clearcoat: 0.0,
            clearcoat_roughness: 0.06,
            transmission: 0.0,
            ior: 1.5,
            alpha: 1.0,
            color_map: None,
            normal_map: None,
            normal_strength: 1.0,
            roughness_map: None,
            metallic_map: None,
            ao_map: None,
            alpha_map: None,
            emission_map: None,
            uv_scale: [1.0, 1.0],
            uv_offset: [0.0, 0.0],
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub objects: Vec<Arc<Object>>,
    pub materials: Vec<Material>,
    pub images: Vec<Arc<ImageData>>,
    pub hdri: Option<Arc<HdriData>>,
    pub world: World,
    pub clock: Clock,
    pub active: Option<u32>,
    pub mode: Mode,
    pub select_mode: SelectMode,
    pub next_id: u32,
}

impl Scene {
    /// What a new file starts with: a cube, a light and a camera, as in Blender.
    #[must_use]
    pub fn starter() -> Self {
        let mut s = Self::default();
        let cube = s.add_object("Cube", ObjectKind::Mesh(Arc::new(crate::mesh::cube(2.0))), Vec3::ZERO);
        let light = Light {
            kind: LightKind::Point,
            color: [1.0; 3],
            power: 1000.0,
            size: 0.2,
            spot_angle: 45.0,
            spot_blend: 0.25,
        };
        s.add_object("Light", ObjectKind::Light(light), Vec3::new(4.08, 1.0, 5.9));
        let cam = s.add_object("Camera", ObjectKind::Camera { fov: 39.6 }, Vec3::new(7.36, -6.93, 4.96));
        if let Some(o) = s.by_id_mut(cam) {
            o.rotation = Vec3::new(63.6, 0.0, 46.7);
        }
        s.select_only(&[cube]);
        s
    }

    #[must_use]
    pub fn unique_name(&self, base: &str) -> String {
        let taken = |n: &str| self.objects.iter().any(|o| o.name == n);
        unique(base, taken)
    }

    /// Adds an object and returns its id. It isn't selected.
    pub fn add_object(&mut self, name: &str, kind: ObjectKind, location: Vec3) -> u32 {
        self.next_id += 1;
        let id = self.next_id;
        let name = self.unique_name(name);
        self.objects.push(Arc::new(Object {
            id,
            name,
            kind,
            location,
            rotation: Vec3::ZERO,
            scale: Vec3::ONE,
            parent: None,
            visible: true,
            selected: false,
            modifiers: Vec::new(),
            materials: Vec::new(),
            shapes: BTreeMap::new(),
            aim: None,
            anim: Arc::default(),
        }));
        id
    }

    #[must_use]
    pub fn by_id(&self, id: u32) -> Option<&Arc<Object>> {
        self.objects.iter().find(|o| o.id == id)
    }

    pub fn by_id_mut(&mut self, id: u32) -> Option<&mut Object> {
        self.objects.iter_mut().find(|o| o.id == id).map(Arc::make_mut)
    }

    #[must_use]
    pub fn by_name(&self, name: &str) -> Option<&Arc<Object>> {
        self.objects.iter().find(|o| o.name == name)
    }

    #[must_use]
    pub fn active(&self) -> Option<&Arc<Object>> {
        self.by_id(self.active?)
    }

    #[must_use]
    pub fn selected(&self) -> Vec<u32> {
        self.objects.iter().filter(|o| o.selected).map(|o| o.id).collect()
    }

    /// Selects these and nothing else; the last becomes active.
    pub fn select_only(&mut self, ids: &[u32]) {
        for o in &mut self.objects {
            let want = ids.contains(&o.id);
            if o.selected != want {
                Arc::make_mut(o).selected = want;
            }
        }
        if let Some(&last) = ids.last() {
            self.active = Some(last);
        }
    }

    /// Where an object is, with its parents, and turned to what it aims at.
    #[must_use]
    pub fn world(&self, o: &Object) -> Mat4 {
        self.world_at(o, 0)
    }

    /// The commands make no loops of parents or aims; the depth is for damaged files.
    fn world_at(&self, o: &Object, depth: u32) -> Mat4 {
        if depth > 64 {
            return Mat4::IDENTITY;
        }
        let parent = o.parent.as_deref().and_then(|n| self.by_name(n));
        let base = parent.map_or(Mat4::IDENTITY, |p| self.world_at(p, depth + 1));
        let target = o.aim.as_ref().and_then(|a| Some((self.by_name(&a.at).filter(|t| t.id != o.id)?, a.limit)));
        let Some((t, limit)) = target else { return base * o.local() };
        let at = self.world_at(t, depth + 16).w_axis.truncate();
        base * o.local_towards(base.inverse().transform_point3(at), limit)
    }

    /// Where an object would be if it didn't aim at anything.
    #[must_use]
    pub fn placed(&self, o: &Object) -> Mat4 {
        self.parent_world(o) * o.local()
    }

    #[must_use]
    pub fn parent_world(&self, o: &Object) -> Mat4 {
        o.parent.as_deref().and_then(|n| self.by_name(n)).map_or(Mat4::IDENTITY, |p| self.world(p))
    }

    /// The topmost of the parents of an object, or itself.
    #[must_use]
    pub fn root(&self, id: u32) -> u32 {
        let mut at = id;
        for _ in 0..64 {
            let up = self.by_id(at).and_then(|o| o.parent.as_deref()).and_then(|n| self.by_name(n));
            let Some(p) = up else { break };
            at = p.id;
        }
        at
    }

    /// All that belongs to the same figure as one of these: parents, children and theirs.
    #[must_use]
    pub fn family(&self, ids: &[u32]) -> Vec<u32> {
        let roots: Vec<u32> = ids.iter().map(|&i| self.root(i)).collect();
        self.objects.iter().map(|o| o.id).filter(|&i| ids.contains(&i) || roots.contains(&self.root(i))).collect()
    }

    #[must_use]
    pub fn material(&self, name: &str) -> Option<&Material> {
        self.materials.iter().find(|m| m.name == name)
    }

    #[must_use]
    pub fn image(&self, name: &str) -> Option<&Arc<ImageData>> {
        self.images.iter().find(|i| i.name == name)
    }

    pub fn image_mut(&mut self, name: &str) -> Option<&mut ImageData> {
        self.images.iter_mut().find(|i| i.name == name).map(Arc::make_mut)
    }

    /// Adds or replaces an image by name and returns its stored name.
    pub fn put_image(&mut self, img: ImageData) -> String {
        let name = img.name.clone();
        if let Some(slot) = self.images.iter_mut().find(|i| i.name == name) {
            *slot = Arc::new(img);
        } else {
            self.images.push(Arc::new(img));
        }
        name
    }

    /// Whether an object and all its parents are visible.
    #[must_use]
    pub fn is_shown(&self, o: &Object) -> bool {
        let mut at = Some(o);
        for _ in 0..64 {
            let Some(o) = at else { return true };
            if !o.visible {
                return false;
            }
            at = o.parent.as_deref().and_then(|n| self.by_name(n)).map(|p| &**p);
        }
        true
    }

    /// The mesh being edited, when in edit mode.
    #[must_use]
    pub fn editing(&self) -> Option<&Arc<Object>> {
        if self.mode == Mode::Edit { self.active().filter(|o| o.mesh().is_some()) } else { None }
    }
}

/// `base`, or `base.001` and so on when it is taken.
pub fn unique(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_owned();
    }
    let stem = match base.rsplit_once('.') {
        Some((stem, n)) if !stem.is_empty() && n.len() >= 3 && n.bytes().all(|b| b.is_ascii_digit()) => stem,
        _ => base,
    };
    (1..).map(|i| format!("{stem}.{i:03}")).find(|n| !taken(n)).unwrap_or_default()
}
