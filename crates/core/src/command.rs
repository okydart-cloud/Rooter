//! Every way to change a scene. One list for the mouse, the keyboard, files and agents.
//!
//! A command is JSON: `{"op": "add", "shape": "cube", "size": 2}`. The doc comments here are what
//! agents read as help, so they are written for them.

use crate::anim::KeyAt;
use crate::modifier::{Axis, BoolOp};
use crate::query::{Action, Query, Side};
use crate::rig::Bone;
use crate::scene::{LightKind, Mode, SelectMode};
use crate::sculpt::SculptBrush;
use crate::uv::UvMethod;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub type V3 = [f32; 3];

/// A colour: "#rrggbb" as on a web page, or linear [r, g, b] from 0 to 1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Color {
    Hex(String),
    Linear(V3),
}

impl Color {
    pub fn linear(&self) -> Result<V3, String> {
        match self {
            Self::Linear(c) => Ok(*c),
            Self::Hex(s) => {
                let h = s.strip_prefix('#').unwrap_or(s);
                let bad = || format!("\"{s}\" is not a colour; use \"#rrggbb\"");
                if h.len() != 6 || !h.is_ascii() {
                    return Err(bad());
                }
                let mut out = [0.0; 3];
                for (i, o) in out.iter_mut().enumerate() {
                    let v = u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).map_err(|_| bad())?;
                    *o = to_linear(f32::from(v) / 255.0);
                }
                Ok(out)
            }
        }
    }
}

impl Color {
    /// As paint: sRGB bytes that cover all of what is under them.
    pub fn paint(&self) -> Result<[u8; 4], String> {
        let c = self.linear()?.map(|x| (to_srgb(x.clamp(0.0, 1.0)) * 255.0).round() as u8);
        Ok([c[0], c[1], c[2], 255])
    }
}

#[must_use]
pub fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

#[must_use]
pub fn to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    Cube,
    Plane,
    Grid,
    Circle,
    UvSphere,
    IcoSphere,
    Cylinder,
    Cone,
    Torus,
    Monkey,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Pivot {
    /// The middle of what is moved.
    #[default]
    Center,
    /// Each object or face region around its own middle.
    Individual,
    /// The world origin.
    World,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeleteKind {
    Vertices,
    Edges,
    #[default]
    Faces,
    /// Only the faces; their edges stay.
    OnlyFaces,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OriginTo {
    /// The middle of the box around the mesh.
    #[default]
    Center,
    /// The middle of the bottom of that box.
    Bottom,
    World,
}

fn one() -> f32 {
    1.0
}
fn two() -> f32 {
    2.0
}
fn half() -> f32 {
    0.5
}
fn n1() -> u32 {
    1
}
fn yes() -> bool {
    true
}

/// Commands on the scene and its objects. `objects` are names; without it, the selected ones.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum SceneOp {
    /// Adds a mesh object and selects it. `size` is the full width; for round shapes the diameter.
    Add {
        shape: Shape,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        location: V3,
        /// Degrees around X, Y, Z.
        #[serde(default)]
        rotation: V3,
        #[serde(default = "two")]
        size: f32,
        /// Full box size [x, y, z]; overrides `size` and `height`. No scale is left on the object.
        #[serde(default)]
        dimensions: Option<V3>,
        /// Cylinder and cone. Same as `size` unless given.
        #[serde(default)]
        height: Option<f32>,
        /// Sides of round shapes; cuts per side of a grid.
        #[serde(default)]
        segments: Option<u32>,
        /// Rings of a sphere, sides of a torus tube, subdivisions of an ico sphere (1 to 7).
        #[serde(default)]
        rings: Option<u32>,
        /// Cone: diameter of the top. Torus: diameter of the tube.
        #[serde(default)]
        size2: Option<f32>,
        #[serde(default)]
        smooth: bool,
        /// An existing material to use.
        #[serde(default)]
        material: Option<String>,
    },
    /// Adds a mesh from raw data. Faces list 0-based vertex numbers, counter-clockwise from outside.
    AddMesh {
        name: String,
        vertices: Vec<V3>,
        #[serde(default)]
        faces: Vec<Vec<u32>>,
        /// Loose edges, for outlines and paths.
        #[serde(default)]
        edges: Vec<[u32; 2]>,
        /// Paint, one colour per vertex.
        #[serde(default)]
        colors: Vec<Color>,
        /// Optional UV coordinates, either one per corner or one per vertex.
        #[serde(default)]
        uvs: Vec<[f32; 2]>,
        #[serde(default)]
        location: V3,
        #[serde(default)]
        material: Option<String>,
    },
    /// Adds strands: hair, fur, grass, wires. Each path is a list of points from root to tip, in the
    /// object's space. They are edges with a thickness, so mesh commands work on them too.
    AddStrands {
        /// When there is an object of strands with this name, they are added to it.
        name: String,
        paths: Vec<Vec<V3>>,
        /// Half the thickness at the root.
        #[serde(default = "thin")]
        radius: f32,
        /// Half the thickness at the tip; the same as at the root unless given.
        #[serde(default)]
        tip: Option<f32>,
        /// One colour for each path. Without it that of the material.
        #[serde(default)]
        colors: Vec<Color>,
        #[serde(default)]
        material: Option<String>,
    },
    /// Adds a light: a point, a sun (1 to 10 W/m2), an area softbox, or a spot cone light.
    AddLight {
        kind: LightKind,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        location: V3,
        /// Suns, areas and spots shine along their local -Z.
        #[serde(default)]
        rotation: V3,
        /// Aims it at a point, in place of `rotation`.
        #[serde(default)]
        look_at: Option<V3>,
        #[serde(default)]
        power: Option<f32>,
        #[serde(default)]
        color: Option<Color>,
        /// The diameter, for a sun the angle in degrees. Larger lights cast softer shadows.
        #[serde(default)]
        size: Option<f32>,
        /// Spot light full cone angle in degrees (default 45).
        #[serde(default)]
        spot_angle: Option<f32>,
        /// Spot light edge softness 0 to 1 (default 0.25).
        #[serde(default)]
        spot_blend: Option<f32>,
    },
    /// Changes a light.
    SetLight {
        object: String,
        #[serde(default)]
        power: Option<f32>,
        #[serde(default)]
        color: Option<Color>,
        #[serde(default)]
        size: Option<f32>,
        #[serde(default)]
        spot_angle: Option<f32>,
        #[serde(default)]
        spot_blend: Option<f32>,
        #[serde(default)]
        look_at: Option<V3>,
    },
    /// Changes what is around the scene in rendered shading (sky, HDRI rotation, exposure).
    SetWorld {
        #[serde(default)]
        background: Option<Color>,
        /// How strong the light from all around is; 1 unless changed, 0 for none.
        #[serde(default)]
        light: Option<f32>,
        /// Optional path to a `.hdr` (or panoramic PNG/JPG) HDRI environment file; empty string clears it.
        #[serde(default)]
        hdri: Option<String>,
        /// Environment rotation in degrees around Z.
        #[serde(default)]
        rotation: Option<f32>,
        /// Show the HDRI image directly as the background behind the scene.
        #[serde(default)]
        show_hdri: Option<bool>,
        /// AgX exposure multiplier (default 1.0).
        #[serde(default)]
        exposure: Option<f32>,
    },
    /// Loads a PNG or JPEG image into the scene's image library for PBR materials or decals.
    LoadImage {
        path: String,
        #[serde(default)]
        name: Option<String>,
        /// True for colour/emission images (sRGB), false for normal/roughness/metallic/AO maps.
        #[serde(default = "yes")]
        srgb: bool,
    },
    /// Loads a Radiance `.hdr` (or panoramic PNG/JPG) environment map for photorealistic IBL lighting & reflections.
    LoadHdri {
        path: String,
        #[serde(default)]
        rotation: Option<f32>,
        #[serde(default)]
        strength: Option<f32>,
        #[serde(default)]
        show_background: Option<bool>,
    },
    /// Generates seamless PBR skin maps (albedo + pore normal + roughness) and attaches them to a material.
    CreateSkinPbr {
        material: String,
        #[serde(default)]
        color: Option<Color>,
        /// Texture resolution (default 512, up to 1024).
        #[serde(default)]
        size: Option<u32>,
    },
    /// Stamps a decal image (logo, plate, scar, tattoo) onto a mesh's colour texture at a world point or UV.
    ProjectDecal {
        object: String,
        /// Image name already in the scene, or an absolute file path to a PNG/JPEG decal.
        image: String,
        /// World point on the surface to stamp at (uses mesh UVs automatically).
        #[serde(default)]
        at: Option<V3>,
        /// Explicit UV [u, v] in 0..1 (overrides `at`).
        #[serde(default)]
        uv: Option<[f32; 2]>,
        /// Size in UV space [width, height], default [0.25, 0.25].
        #[serde(default)]
        size: Option<[f32; 2]>,
        /// Rotation in degrees.
        #[serde(default)]
        rotate: f32,
        /// Opacity 0 to 1 (default 1).
        #[serde(default = "one")]
        opacity: f32,
    },
    /// Adds a camera. `look_at` aims it.
    AddCamera {
        #[serde(default)]
        name: Option<String>,
        location: V3,
        #[serde(default)]
        rotation: V3,
        #[serde(default)]
        look_at: Option<V3>,
        /// Vertical field of view in degrees.
        #[serde(default)]
        fov: Option<f32>,
    },
    /// Changes a camera's field of view, or aims it at a point.
    SetCamera {
        object: String,
        #[serde(default)]
        fov: Option<f32>,
        #[serde(default)]
        look_at: Option<V3>,
    },
    /// Downloads & applies a free CC0 asset from Poly Haven (`hdri`, `texture`, or `model`) directly into the scene!
    FetchAsset {
        /// "hdri", "texture", or "model".
        kind: String,
        /// Poly Haven asset ID (discover with the `library` tool, e.g. "studio_small_09", "leather_red_02", "armchair_01").
        id: String,
        /// Resolution such as "1k" or "2k" (default "1k").
        #[serde(default)]
        resolution: Option<String>,
        /// For "texture": material name to create/update.
        #[serde(default)]
        material: Option<String>,
        /// For "texture": objects to assign the new PBR material to.
        #[serde(default)]
        objects: Option<Vec<String>>,
        /// For "hdri": rotation in degrees around Z.
        #[serde(default)]
        rotation: Option<f32>,
        /// For "hdri": environment light strength.
        #[serde(default)]
        strength: Option<f32>,
        /// For "hdri": show the HDRI directly behind the scene.
        #[serde(default)]
        show_background: Option<bool>,
        /// For "texture": UV tiling [u, v].
        #[serde(default)]
        uv_scale: Option<[f32; 2]>,
    },
    /// Sweeps a circular or custom 2D profile cleanly along a smooth Catmull-Rom 3D curve (tubes, trim, cables, pipes, moldings).
    AddCurve {
        #[serde(default)]
        name: Option<String>,
        /// Control points [[x, y, z], ...] in object/world space (at least 2).
        points: Vec<V3>,
        /// Optional custom 2D cross-section polygon [[x, y], ...]; uses a circle of `radius` when omitted.
        #[serde(default)]
        profile: Option<Vec<[f32; 2]>>,
        /// Tube radius when `profile` is omitted (default 0.05).
        #[serde(default = "curve_radius")]
        radius: f32,
        /// Cross-section sides (default 16).
        #[serde(default = "curve_sides")]
        sides: u32,
        /// Smooth spline subdivisions per segment (default 8).
        #[serde(default = "curve_subdiv")]
        subdivisions: u32,
        /// Connects the last point smoothly back to the first into a closed loop.
        #[serde(default)]
        closed: bool,
        /// Radius multiplier at the end of the curve (default 1.0; e.g. 0.1 for a tapered horn or branch).
        #[serde(default = "one")]
        taper: f32,
        /// Cap the start and end of an open curve (default true).
        #[serde(default = "yes")]
        cap: bool,
        #[serde(default)]
        material: Option<String>,
    },
    /// Lofts a clean all-quad mesh with UVs across a sequence of 3D cross-section rings.
    AddLoft {
        #[serde(default)]
        name: Option<String>,
        /// List of cross-section rings, each a list of 3D points [[x, y, z], ...].
        profiles: Vec<Vec<V3>>,
        #[serde(default)]
        closed: bool,
        #[serde(default = "yes")]
        cap: bool,
        #[serde(default)]
        material: Option<String>,
    },
    /// Conforms a mesh's vertices precisely onto another object's surface (clothes, trim, headlights, decals).
    Shrinkwrap {
        object: String,
        target: String,
        /// Offset along the target surface normal in metres (default 0.002).
        #[serde(default)]
        offset: f32,
        /// Optional world projection direction [x, y, z]; uses closest surface point when omitted.
        #[serde(default)]
        direction: Option<V3>,
        /// Blend strength 0 to 1 (default 1.0).
        #[serde(default = "one")]
        strength: f32,
    },
    /// Creates an Armature skeleton (`preset: "humanoid"` auto-fits a 19-bone rig, or provide custom `bones`).
    AddArmature {
        #[serde(default)]
        name: Option<String>,
        /// Optional built-in preset: "humanoid".
        #[serde(default)]
        preset: Option<String>,
        /// Target height in metres for preset (default 1.70; or auto-matched to `fit_object`).
        #[serde(default)]
        height: Option<f32>,
        /// Optional mesh object name to auto-fit the humanoid skeleton's location and height to.
        #[serde(default)]
        fit_object: Option<String>,
        /// Custom bones when `preset` is not used.
        #[serde(default)]
        bones: Vec<Bone>,
        #[serde(default)]
        location: V3,
    },
    /// Binds a mesh to an Armature with automatic smooth skinning weights and adds a live Armature modifier.
    BindArmature {
        object: String,
        armature: String,
        /// Falloff sharpness for automatic weights (default 3.5; higher = stiffer joints).
        #[serde(default = "skin_falloff")]
        falloff: f32,
    },
    /// Poses a bone (or resets all bones with `reset: true`) in an Armature; bound meshes deform live!
    PoseBone {
        armature: String,
        /// Bone name (ignored when `reset` is true).
        #[serde(default)]
        bone: String,
        /// Rotation in degrees [x, y, z] around the bone's head.
        #[serde(default)]
        rotation: Option<V3>,
        /// Translation offset [x, y, z].
        #[serde(default)]
        location: Option<V3>,
        /// Scale [x, y, z].
        #[serde(default)]
        scale: Option<V3>,
        /// Resets all bones in the armature to their rest pose.
        #[serde(default)]
        reset: bool,
    },
    /// Solves exact 2-bone Inverse Kinematics so a limb's end bone (e.g. "ForearmL", "ShinR") reaches a world `target`.
    SolveIk {
        armature: String,
        /// Lower bone of the 2-bone chain (e.g. "ForearmL", "ForearmR", "ShinL", "ShinR").
        bone: String,
        /// World point the bone's tip should reach.
        target: V3,
        /// Optional world pole point controlling elbow/knee bend direction.
        #[serde(default)]
        pole: Option<V3>,
    },
    /// Adds an empty: a point to parent things to or to use as a pivot.
    AddEmpty {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        location: V3,
    },
    /// Selects objects. Without `objects`: all of them.
    Select {
        #[serde(default)]
        objects: Option<Vec<String>>,
        #[serde(default)]
        action: Action,
    },
    /// Deselects every object.
    SelectNone {},
    Delete {
        #[serde(default)]
        objects: Option<Vec<String>>,
    },
    /// Copies objects, moved by `offset`, and selects the copies.
    Duplicate {
        #[serde(default)]
        objects: Option<Vec<String>>,
        #[serde(default)]
        offset: V3,
        /// How many copies, each moved by `offset` from the one before.
        #[serde(default = "n1")]
        count: u32,
    },
    /// Moves, turns and scales objects from where they are.
    Transform {
        #[serde(default)]
        objects: Option<Vec<String>>,
        #[serde(default)]
        translate: V3,
        /// Degrees around the world's X, Y, Z.
        #[serde(default)]
        rotate: V3,
        #[serde(default = "ones")]
        scale: V3,
        #[serde(default)]
        pivot: Pivot,
    },
    /// Sets an object's place outright.
    SetTransform {
        object: String,
        #[serde(default)]
        location: Option<V3>,
        #[serde(default)]
        rotation: Option<V3>,
        #[serde(default)]
        scale: Option<V3>,
        /// Scales it to this size in its own axes, modifiers included.
        #[serde(default)]
        dimensions: Option<V3>,
    },
    /// Bakes the transform into the mesh.
    ApplyTransform {
        #[serde(default)]
        objects: Option<Vec<String>>,
        #[serde(default = "yes")]
        location: bool,
        #[serde(default = "yes")]
        rotation: bool,
        #[serde(default = "yes")]
        scale: bool,
    },
    /// Moves an object's origin without moving its mesh.
    SetOrigin {
        #[serde(default)]
        objects: Option<Vec<String>>,
        #[serde(default)]
        to: OriginTo,
        /// A world point; overrides `to`.
        #[serde(default)]
        point: Option<V3>,
    },
    /// Puts objects down so that their lowest point is at this height.
    DropTo {
        #[serde(default)]
        objects: Option<Vec<String>>,
        #[serde(default)]
        z: f32,
    },
    Rename {
        object: String,
        name: String,
    },
    SetVisible {
        #[serde(default)]
        objects: Option<Vec<String>>,
        visible: bool,
    },
    /// Parents objects, keeping them where they are. No `parent` unparents.
    SetParent {
        #[serde(default)]
        objects: Option<Vec<String>>,
        #[serde(default)]
        parent: Option<String>,
    },
    /// Joins objects into the active one, or into `into`.
    Join {
        #[serde(default)]
        objects: Option<Vec<String>>,
        #[serde(default)]
        into: Option<String>,
    },
    /// Smooth or flat shading. Edges sharper than `angle` degrees stay sharp when smooth.
    Shade {
        #[serde(default)]
        objects: Option<Vec<String>>,
        smooth: bool,
        #[serde(default = "deg30")]
        angle: f32,
    },
    /// Cuts, joins or intersects at once, and removes the tool. For a live version add a boolean modifier.
    Boolean {
        object: String,
        tool: String,
        #[serde(default)]
        operation: BoolOp,
        #[serde(default)]
        keep_tool: bool,
    },
    /// Adds a modifier. Settings go in `settings`; ask help for "modifiers" to see them.
    AddModifier {
        #[serde(default)]
        object: Option<String>,
        /// subdivision, mirror, array, solidify, bevel, boolean, decimate, screw, deform, displace, wireframe, weld, triangulate, smooth, cast
        #[serde(rename = "type")]
        kind: String,
        #[serde(default)]
        settings: serde_json::Map<String, Value>,
    },
    /// Changes some settings of a modifier, or switches it on or off.
    SetModifier {
        #[serde(default)]
        object: Option<String>,
        /// From 0, top first.
        index: usize,
        #[serde(default)]
        settings: serde_json::Map<String, Value>,
        #[serde(default)]
        enabled: Option<bool>,
    },
    MoveModifier {
        #[serde(default)]
        object: Option<String>,
        index: usize,
        to: usize,
    },
    RemoveModifier {
        #[serde(default)]
        object: Option<String>,
        index: usize,
    },
    /// Bakes modifiers into the mesh: all of them, or up to and including `index`.
    ApplyModifiers {
        #[serde(default)]
        object: Option<String>,
        #[serde(default)]
        index: Option<usize>,
    },
    /// Makes or changes a material, and gives it to `objects` when named.
    Material {
        name: String,
        #[serde(default)]
        color: Option<Color>,
        /// 0 or 1 for real materials.
        #[serde(default)]
        metallic: Option<f32>,
        /// 0 mirror-like, 1 matt.
        #[serde(default)]
        roughness: Option<f32>,
        #[serde(default)]
        emission: Option<Color>,
        #[serde(default)]
        emission_strength: Option<f32>,
        /// 0 to 1: how much of the light goes into the surface and comes out beside, as in skin, wax and milk.
        #[serde(default)]
        subsurface: Option<f32>,
        /// How far the light goes in there, in units: for skin about 0.4 cm.
        #[serde(default)]
        subsurface_radius: Option<f32>,
        /// 0 to 1: a fine relief, such as pores.
        #[serde(default)]
        bump: Option<f32>,
        /// How large its grains are along X, Y and Z.
        #[serde(default)]
        bump_size: Option<V3>,
        /// Shines along strands, as hair does.
        #[serde(default)]
        hair: Option<bool>,
        /// Glossy clearcoat layer (car paint, lacquer, wet eyes): 0 to 1.
        #[serde(default)]
        clearcoat: Option<f32>,
        /// Clearcoat roughness (default 0.06).
        #[serde(default)]
        clearcoat_roughness: Option<f32>,
        /// Glass / water transmission: 0 opaque to 1 clear glass.
        #[serde(default)]
        transmission: Option<f32>,
        /// Index of refraction (1.5 glass, 1.33 water).
        #[serde(default)]
        ior: Option<f32>,
        /// Surface opacity (1 opaque, < 1 transparent).
        #[serde(default)]
        alpha: Option<f32>,
        /// Image name or file path for Base Colour (albedo) texture; "" clears it.
        #[serde(default)]
        color_map: Option<String>,
        /// Image name or file path for tangent-space Normal Map; "" clears it.
        #[serde(default)]
        normal_map: Option<String>,
        /// Strength of normal map (default 1.0).
        #[serde(default)]
        normal_strength: Option<f32>,
        /// Image name or file path for Roughness texture; "" clears it.
        #[serde(default)]
        roughness_map: Option<String>,
        /// Image name or file path for Metallic texture; "" clears it.
        #[serde(default)]
        metallic_map: Option<String>,
        /// Image name or file path for Ambient Occlusion texture; "" clears it.
        #[serde(default)]
        ao_map: Option<String>,
        /// Image name or file path for Alpha/Opacity mask texture; "" clears it.
        #[serde(default)]
        alpha_map: Option<String>,
        /// Image name or file path for Emission texture; "" clears it.
        #[serde(default)]
        emission_map: Option<String>,
        /// UV tiling scale [u, v] (default [1, 1]).
        #[serde(default)]
        uv_scale: Option<[f32; 2]>,
        /// UV offset [u, v] (default [0, 0]).
        #[serde(default)]
        uv_offset: Option<[f32; 2]>,
        /// Objects that get this material on all their faces.
        #[serde(default)]
        objects: Option<Vec<String>>,
    },
    DeleteMaterial {
        name: String,
    },
    RenameMaterial {
        material: String,
        name: String,
    },
    /// Edit mode shows and changes the vertices, edges and faces of the active mesh.
    SetMode {
        mode: Mode,
        #[serde(default)]
        object: Option<String>,
    },
    SetSelectMode {
        mode: SelectMode,
    },
    /// Turns shapes (expressions) on or off: 0 is off, 1 fully on. Everything of the same figure, that is
    /// parents and children, goes along where it has a shape of that name: lashes with the lids.
    Pose {
        #[serde(default)]
        objects: Option<Vec<String>>,
        /// Such as {"Smile": 0.6, "Blink": 1}.
        shapes: BTreeMap<String, f32>,
        /// Turns all the other shapes off.
        #[serde(default)]
        only: bool,
    },
    /// Stores a shape of a mesh, such as a smile: how far vertices move when it is fully on, in the object's
    /// space. begin_shape makes one with other commands instead.
    SetShape {
        object: String,
        name: String,
        /// The others don't move. Without it `offsets` are for all vertices in their order.
        #[serde(default)]
        vertices: Vec<u32>,
        offsets: Vec<V3>,
        /// How far they have moved when the shape is half on, for what doesn't go straight: an eyelid goes
        /// around the eye and not through it.
        #[serde(default)]
        half: Vec<V3>,
    },
    /// Begins to make a shape by changing the mesh: what moves until end_shape is the shape, and the mesh
    /// then goes back to what it was. With the name of a shape that is there, that one is changed.
    BeginShape {
        #[serde(default)]
        object: Option<String>,
        name: String,
    },
    EndShape {
        #[serde(default)]
        object: Option<String>,
        /// Without it the shape stays what it was before.
        #[serde(default = "yes")]
        keep: bool,
    },
    RenameShape {
        #[serde(default)]
        object: Option<String>,
        shape: String,
        name: String,
    },
    DeleteShape {
        #[serde(default)]
        object: Option<String>,
        name: String,
    },
    /// Animates: sets keys, the values that something has at certain frames; between them it goes smoothly.
    /// For shapes everything of the same figure goes along, as with pose.
    Animate {
        #[serde(default)]
        objects: Option<Vec<String>>,
        /// location, rotation, scale, visible (0 or 1), of a light power, color, size, of a camera fov, or "shape:Smile".
        what: String,
        /// Such as [{"frame": 0, "value": [0, 0, 3]}, {"frame": 15, "value": [0, 0, 0], "ease": "linear"}].
        keys: Vec<KeyAt>,
        /// Removes the keys it had before.
        #[serde(default)]
        replace: bool,
    },
    /// Makes keys at the present frame of the values as they are now. Something that has keys gets
    /// one by itself whenever a command changes it.
    Key {
        #[serde(default)]
        objects: Option<Vec<String>>,
        /// As in animate. Without it the place, the shapes, and what a light or camera has.
        #[serde(default)]
        what: Vec<String>,
    },
    /// Removes keys: all, or those between two frames.
    DeleteKeys {
        #[serde(default)]
        objects: Option<Vec<String>>,
        /// Of everything when left out.
        #[serde(default)]
        what: Vec<String>,
        #[serde(default)]
        from: Option<f32>,
        #[serde(default)]
        to: Option<f32>,
    },
    /// Moves keys in time, all or those between two frames.
    MoveKeys {
        #[serde(default)]
        objects: Option<Vec<String>>,
        #[serde(default)]
        what: Vec<String>,
        #[serde(default)]
        from: Option<f32>,
        #[serde(default)]
        to: Option<f32>,
        /// Frames.
        #[serde(default)]
        by: f32,
        /// 2 makes it take twice as long, counted from the first of these keys.
        #[serde(default = "one")]
        stretch: f32,
        /// Copies them there and leaves the old ones.
        #[serde(default)]
        copy: bool,
    },
    /// Goes to a frame, or sets where playing starts and ends and how many frames a second has (30).
    SetTime {
        #[serde(default)]
        frame: Option<f32>,
        #[serde(default)]
        start: Option<f32>,
        #[serde(default)]
        end: Option<f32>,
        #[serde(default)]
        fps: Option<f32>,
    },
    /// Keeps objects turned towards another one wherever it goes, as eyes that follow something. Their front
    /// (-Y) turns to it, and of lights and cameras the side they look at.
    AimAt {
        #[serde(default)]
        objects: Option<Vec<String>>,
        /// Without it they aim at nothing any more.
        #[serde(default)]
        target: Option<String>,
        /// How many degrees they turn at most from their own rotation. For eyes about 30.
        #[serde(default = "deg180")]
        limit: f32,
    },
}

fn deg180() -> f32 {
    180.0
}

fn ones() -> V3 {
    [1.0; 3]
}
fn deg30() -> f32 {
    30.0
}

/// Commands on a mesh. Each also takes `object` (default: the active one) and `on`, a choice of
/// elements that is selected first; without `on` they work on what is selected.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum MeshOp {
    /// Changes the selection by `on`.
    SelectElements {
        #[serde(default)]
        action: Action,
    },
    DeselectElements {},
    InvertElements {},
    /// Grows (or shrinks) the selection by one step.
    GrowElements {
        #[serde(default)]
        shrink: bool,
    },
    /// Moves, turns and scales the selected elements, in world space.
    MoveElements {
        #[serde(default)]
        translate: V3,
        #[serde(default)]
        rotate: V3,
        #[serde(default = "ones")]
        scale: V3,
        /// A world point to turn and scale around; the middle of the selection unless given.
        #[serde(default)]
        around: Option<V3>,
    },
    /// Moves the selected elements along their normals.
    Inflate {
        distance: f32,
    },
    /// Sets vertex positions, in the object's space.
    SetVertices {
        vertices: Vec<u32>,
        positions: Vec<V3>,
    },
    /// Pulls the selection out: by `distance` along its normal, or by `offset`. Negative goes inwards.
    Extrude {
        #[serde(default)]
        distance: f32,
        #[serde(default)]
        offset: Option<V3>,
        /// Each face on its own.
        #[serde(default)]
        individual: bool,
    },
    /// New faces inside the selected ones, `thickness` from their border, sunk or raised by `depth`.
    Inset {
        thickness: f32,
        #[serde(default)]
        depth: f32,
        #[serde(default)]
        individual: bool,
    },
    /// Rounds (`segments` over 1) or chamfers the selected edges, or corners with `vertices`.
    Bevel {
        width: f32,
        #[serde(default = "n1")]
        segments: u32,
        /// 0.5 is round, 1 keeps the corner, under 0.25 is concave.
        #[serde(default = "half")]
        profile: f32,
        #[serde(default)]
        vertices: bool,
    },
    Subdivide {
        #[serde(default = "n1")]
        cuts: u32,
        /// 1 bulges like a sphere.
        #[serde(default)]
        smooth: f32,
    },
    /// Cuts a loop across the ring of quads through `edge` (default: the selected edge).
    LoopCut {
        #[serde(default)]
        edge: Option<u32>,
        #[serde(default = "n1")]
        cuts: u32,
        /// For one cut: -1 at one end of the edge, 0 in the middle, 1 at the other.
        #[serde(default)]
        slide: f32,
    },
    /// Deletes the selected elements and what depends on them.
    DeleteElements {
        #[serde(default)]
        what: DeleteKind,
    },
    /// Removes the selected elements but keeps the surface closed.
    Dissolve {},
    /// Merges the selected vertices at their middle, or those closer than `distance` to each other.
    Merge {
        #[serde(default)]
        distance: Option<f32>,
    },
    /// Makes an edge or a face from the selected vertices, or fills a selected border.
    Fill {},
    /// Fills a selected closed border of an even number of edges with quads.
    GridFill {},
    /// Joins two selected edge loops, or two face regions, with a tube of faces.
    Bridge {
        #[serde(default)]
        twist: i32,
    },
    /// Turns the selected faces around.
    FlipNormals {},
    /// Makes the selected faces all face outwards.
    RecalcNormals {},
    Triangulate {},
    /// Joins pairs of triangles into quads.
    TrisToQuads {},
    /// A vertex in the middle of each selected face, joined to its corners.
    Poke {
        #[serde(default)]
        offset: f32,
    },
    /// Cuts the selection with a plane in world space.
    Bisect {
        point: V3,
        normal: V3,
        /// Removes what is on the side the normal points to.
        #[serde(default)]
        clear_outer: bool,
        #[serde(default)]
        clear_inner: bool,
        /// Closes the cut.
        #[serde(default)]
        fill: bool,
    },
    /// Copies one half of the mesh over the other. `from` is the side that is kept, in the object's axes.
    Symmetrize {
        from: Side,
    },
    /// Turns the selection around an axis, leaving a trail of faces: arches, lathe shapes.
    Spin {
        /// Degrees.
        angle: f32,
        #[serde(default = "steps9")]
        steps: u32,
        /// World point on the axis.
        #[serde(default)]
        center: V3,
        #[serde(default)]
        axis: Axis,
        /// Separate copies instead of a trail.
        #[serde(default)]
        copies: bool,
    },
    /// Relaxes the selected vertices.
    SmoothVertices {
        #[serde(default = "half")]
        factor: f32,
        #[serde(default = "n1")]
        repeat: u32,
    },
    /// Copies the selected elements within the mesh and selects the copy.
    DuplicateElements {
        #[serde(default)]
        offset: V3,
    },
    /// Cuts the selected faces loose from the rest.
    Split {},
    /// Moves the selected faces to a new object.
    Separate {
        #[serde(default)]
        name: Option<String>,
    },
    /// Splits faces between the selected vertices.
    Connect {},
    /// Fills every hole of up to `sides` edges (0: any).
    FillHoles {
        #[serde(default)]
        sides: u32,
    },
    /// Gives the selected faces a material.
    AssignMaterial {
        material: String,
    },
    /// Smooth or flat shading of the selected faces.
    ShadeElements {
        smooth: bool,
    },
    /// Paints the surface; paint covers the colour of the material. With `points` like a soft brush that
    /// goes along them, else all of the selected vertices. Paint is kept per vertex, so fine work needs a fine mesh.
    Paint {
        color: Color,
        /// 0 to 1: how much it covers what was there.
        #[serde(default = "one")]
        strength: f32,
        /// World points the brush goes through.
        #[serde(default)]
        points: Vec<V3>,
        /// Of the brush.
        #[serde(default)]
        radius: Option<f32>,
        /// 0 fades from the middle, 1 has a hard edge.
        #[serde(default)]
        hardness: f32,
    },
    /// Sets the paint of vertices one by one. The colours of all vertices when `vertices` is left out.
    SetColors {
        #[serde(default)]
        vertices: Vec<u32>,
        colors: Vec<Color>,
    },
    /// Makes edges without faces round, this far from their middle: wires, hair. 0 makes them plain again.
    SetThickness {
        radius: f32,
    },
    /// Pushes the selected vertices towards a sphere. 1 is a full sphere.
    ToSphere {
        #[serde(default = "one")]
        factor: f32,
    },
    /// Unwraps the mesh to a clean `UVMap` so image textures and decals map without stretching.
    UvUnwrap {
        #[serde(default)]
        method: UvMethod,
        #[serde(default = "one")]
        scale: f32,
        /// Margin between smart-project islands (default 0.02).
        #[serde(default = "uv_margin")]
        margin: f32,
        #[serde(default)]
        axis: Axis,
    },
    /// Scales, rotates (degrees), and offsets the mesh's UV coordinates.
    UvTransform {
        #[serde(default = "uv_ones")]
        scale: [f32; 2],
        #[serde(default)]
        rotate: f32,
        #[serde(default)]
        offset: [f32; 2],
    },
    /// Paints high-resolution strokes directly onto the object's 2D colour texture image (creates a 1024x1024 canvas if needed).
    PaintTexture {
        color: Color,
        /// World-space points the brush travels through.
        points: Vec<V3>,
        /// Brush radius in UV units (default 0.03).
        #[serde(default = "tex_radius")]
        radius: f32,
        #[serde(default = "one")]
        strength: f32,
        #[serde(default)]
        hardness: f32,
    },
    /// Sculpts the mesh with native 3D brushes (grab, draw, clay, clay_strips, inflate, crease, pinch, flatten, smooth, snake_hook, mask).
    Sculpt {
        #[serde(default)]
        brush: SculptBrush,
        /// World-space stroke points (at least 1; grab/snake_hook need 2+).
        points: Vec<V3>,
        /// Brush radius in world units (default 0.08).
        #[serde(default = "sculpt_radius")]
        radius: f32,
        /// Strength -2 to 2 (negative carves/inverts; default 0.5).
        #[serde(default = "half")]
        strength: f32,
        /// Mirror across local X = 0 without double-counting overlap (default true).
        #[serde(default = "yes")]
        symmetry_x: bool,
        /// Ignore back-facing walls (default true; ignored by Grab).
        #[serde(default = "yes")]
        front_faces_only: bool,
        /// Optional grayscale stencil/alpha stamp image (name or file path) for pores, wrinkles, scales, cracks.
        #[serde(default)]
        stencil: Option<String>,
        /// Optional Dyntopo-lite local edge target length: subdivides faces along stroke exceeding this length.
        #[serde(default)]
        detail_size: Option<f32>,
    },
    /// Clears all sculpt mask values on the mesh.
    ClearSculptMask {},
}

fn uv_margin() -> f32 {
    0.02
}
fn uv_ones() -> [f32; 2] {
    [1.0, 1.0]
}
fn tex_radius() -> f32 {
    0.03
}
fn sculpt_radius() -> f32 {
    0.08
}
fn curve_radius() -> f32 {
    0.05
}
fn curve_sides() -> u32 {
    16
}
fn curve_subdiv() -> u32 {
    8
}
fn skin_falloff() -> f32 {
    3.5
}

fn steps9() -> u32 {
    9
}
fn thin() -> f32 {
    0.005
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Scene(SceneOp),
    Mesh { object: Option<String>, on: Option<Query>, op: MeshOp },
}

impl From<SceneOp> for Command {
    fn from(op: SceneOp) -> Self {
        Self::Scene(op)
    }
}

impl From<MeshOp> for Command {
    fn from(op: MeshOp) -> Self {
        Self::Mesh { object: None, on: None, op }
    }
}

impl Command {
    /// Reads a command. The error says what is wrong in words an agent can act on.
    pub fn from_json(v: &Value) -> Result<Self, String> {
        let mut map = v.as_object().cloned().ok_or("a command is an object such as {\"op\": \"add\", ...}")?;
        let name = map.get("op").and_then(Value::as_str).ok_or("the command has no \"op\"")?.to_owned();
        if crate::help::is_mesh_op(&name) {
            let object = match map.shift_remove("object") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s),
                Some(o) => return Err(format!("{name}: \"object\" is a name, not {o}")),
            };
            let on = match map.shift_remove("on") {
                None | Some(Value::Null) => None,
                Some(q) => Some(serde_json::from_value(q).map_err(|e| format!("{name}: \"on\": {e}"))?),
            };
            let op = serde_json::from_value(Value::Object(map)).map_err(|e| format!("{name}: {e}"))?;
            return Ok(Self::Mesh { object, on, op });
        }
        if !crate::help::is_scene_op(&name) {
            let near = crate::help::nearest(&name);
            return Err(format!("there is no command \"{name}\". Closest: {near}"));
        }
        serde_json::from_value(Value::Object(map)).map(Self::Scene).map_err(|e| format!("{name}: {e}"))
    }

    #[must_use]
    pub fn to_json(&self) -> Value {
        let (mut v, object, on) = match self {
            Self::Scene(op) => (serde_json::to_value(op), None, None),
            Self::Mesh { object, on, op } => (serde_json::to_value(op), object.as_ref(), on.as_ref()),
        };
        if let Ok(Value::Object(m)) = &mut v {
            m.retain(|_, v| !v.is_null());
            if let Some(o) = object {
                m.insert("object".into(), o.clone().into());
            }
            if let Some(q) = on {
                m.insert("on".into(), serde_json::to_value(q).unwrap_or_default());
            }
        }
        v.unwrap_or_default()
    }

    /// Its `op`.
    #[must_use]
    pub fn name(&self) -> String {
        self.to_json().get("op").and_then(Value::as_str).unwrap_or_default().to_owned()
    }

    /// For the undo list: "Loop cut".
    #[must_use]
    pub fn label(&self) -> String {
        crate::help::title(&self.name())
    }

    /// The frame it goes to, when it does nothing else.
    #[must_use]
    pub fn goes_to(&self) -> Option<f32> {
        match self {
            Self::Scene(SceneOp::SetTime { frame, start: None, end: None, fps: None }) => frame.filter(|f| f.is_finite()),
            _ => None,
        }
    }

    /// Whether it only changes what is selected, the mode or the frame.
    #[must_use]
    pub fn only_selects(&self) -> bool {
        self.goes_to().is_some()
            || matches!(
            self,
            Self::Scene(
                SceneOp::Select { .. } | SceneOp::SelectNone {} | SceneOp::SetMode { .. } | SceneOp::SetSelectMode { .. }
            ) | Self::Mesh {
                op: MeshOp::SelectElements { .. }
                    | MeshOp::DeselectElements {}
                    | MeshOp::InvertElements {}
                    | MeshOp::GrowElements { .. },
                ..
            }
        )
    }
}
