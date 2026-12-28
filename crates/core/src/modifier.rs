//! Modifiers: non-destructive steps between an object's mesh and what is shown. The settings are
//! ours, small and readable; the work is done by the kernel's port of Blender's modifiers.

use crate::guard::guarded;
use crate::scene::Scene;
use crate::shapes;
use bmesh::MeshData;
use glam::Mat4;
use modifiers::dna_modifier_types as t;
use modifiers::{Modifier, ModifierEvalContext};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoolOp {
    #[default]
    Difference,
    Union,
    Intersect,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    X,
    Y,
    #[default]
    Z,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeformMode {
    #[default]
    Twist,
    Bend,
    Taper,
    Stretch,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CastShape {
    #[default]
    Sphere,
    Cylinder,
    Cuboid,
}

fn yes() -> bool {
    true
}
fn f<const N: i32>() -> f32 {
    N as f32 / 1000.0
}
fn n<const N: u32>() -> u32 {
    N
}

/// The kinds and their settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ModifierKind {
    /// Smooths by Catmull-Clark subdivision.
    Subdivision {
        /// 1 to 6; each level has four times the faces.
        #[serde(default = "n::<2>")]
        levels: u32,
        /// Only cuts, without smoothing.
        #[serde(default)]
        simple: bool,
    },
    /// Mirrors over the object's own axes.
    Mirror {
        #[serde(default = "yes")]
        x: bool,
        #[serde(default)]
        y: bool,
        #[serde(default)]
        z: bool,
        /// Joins vertices that meet at the mirror plane.
        #[serde(default = "yes")]
        merge: bool,
        /// Cuts away what is on the other side first.
        #[serde(default)]
        bisect: bool,
        /// Mirror around this object instead.
        #[serde(default)]
        around: Option<String>,
    },
    /// Copies in a row.
    Array {
        #[serde(default = "n::<2>")]
        count: u32,
        /// Step as a multiple of the object's size.
        #[serde(default)]
        relative: Option<[f32; 3]>,
        /// Step in units, in the object's space.
        #[serde(default)]
        constant: Option<[f32; 3]>,
        /// Each copy also gets this object's transform (for circles of copies).
        #[serde(default)]
        offset_object: Option<String>,
        #[serde(default)]
        merge: bool,
    },
    /// Gives a surface thickness.
    Solidify {
        #[serde(default = "f::<100>")]
        thickness: f32,
        /// -1 inwards, 0 centred, 1 outwards.
        #[serde(default = "f::<{ -1000 }>")]
        offset: f32,
        #[serde(default = "yes")]
        even: bool,
    },
    /// Rounds or chamfers edges sharper than an angle.
    Bevel {
        #[serde(default = "f::<100>")]
        width: f32,
        #[serde(default = "n::<1>")]
        segments: u32,
        /// Degrees; 0 bevels every edge.
        #[serde(default = "f::<30000>")]
        angle: f32,
    },
    /// Cuts with, joins with or keeps the overlap with another object.
    Boolean {
        object: String,
        #[serde(default)]
        operation: BoolOp,
    },
    /// Fewer faces.
    Decimate {
        /// Share of faces to keep, 0 to 1.
        #[serde(default = "f::<500>")]
        ratio: f32,
    },
    /// Turns a profile around an axis: lathe, spring, screw.
    Screw {
        /// Degrees.
        #[serde(default = "f::<360000>")]
        angle: f32,
        #[serde(default = "n::<32>")]
        steps: u32,
        /// Rise along the axis per turn.
        #[serde(default)]
        rise: f32,
        #[serde(default = "n::<1>")]
        turns: u32,
        #[serde(default)]
        axis: Axis,
        #[serde(default = "yes")]
        merge: bool,
    },
    /// Twist, bend, taper or stretch.
    Deform {
        #[serde(default)]
        mode: DeformMode,
        /// Degrees for twist and bend, a factor for taper and stretch.
        #[serde(default = "f::<45000>")]
        amount: f32,
        #[serde(default)]
        axis: Axis,
    },
    /// Moves vertices along their normals.
    Displace {
        #[serde(default = "f::<100>")]
        strength: f32,
    },
    /// Turns edges into struts.
    Wireframe {
        #[serde(default = "f::<20>")]
        thickness: f32,
    },
    /// Merges vertices closer than a distance.
    Weld {
        #[serde(default = "f::<1>")]
        distance: f32,
    },
    Triangulate {},
    /// Relaxes vertices towards their neighbours.
    Smooth {
        #[serde(default = "f::<500>")]
        factor: f32,
        #[serde(default = "n::<1>")]
        repeat: u32,
    },
    /// Pushes the shape towards a sphere, cylinder or box.
    Cast {
        #[serde(default)]
        shape: CastShape,
        #[serde(default = "f::<500>")]
        factor: f32,
    },
    /// Splits sharp edges cleanly for crisp hard-surface shading.
    EdgeSplit {
        /// Degrees above which edges are split (default 30).
        #[serde(default = "f::<30000>")]
        angle: f32,
        #[serde(default = "yes")]
        sharp_edges: bool,
    },
    /// Volume-preserving Laplacian smoothing (great for organic sculpt cleanup).
    LaplacianSmooth {
        #[serde(default = "f::<500>")]
        factor: f32,
        #[serde(default = "n::<2>")]
        repeat: u32,
    },
    /// Animated ripple waves across the mesh surface.
    Wave {
        #[serde(default = "f::<200>")]
        height: f32,
        #[serde(default = "f::<1500>")]
        width: f32,
        #[serde(default = "f::<250>")]
        speed: f32,
        #[serde(default = "yes")]
        x: bool,
        #[serde(default = "yes")]
        y: bool,
    },
    /// Conforms the mesh live onto another object's exact surface (clothes, armor, decals, trim).
    Shrinkwrap {
        target: String,
        /// Distance offset along target surface normal (metres).
        #[serde(default)]
        offset: f32,
        /// Blend strength 0..1 (default 1.0).
        #[serde(default = "f::<1000>")]
        strength: f32,
    },
    /// Deforms the mesh live using a posed Armature skeleton.
    Armature {
        armature: String,
    },
}

impl ModifierKind {
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::Subdivision { .. } => "Subdivision",
            Self::Mirror { .. } => "Mirror",
            Self::Array { .. } => "Array",
            Self::Solidify { .. } => "Solidify",
            Self::Bevel { .. } => "Bevel",
            Self::Boolean { .. } => "Boolean",
            Self::Decimate { .. } => "Decimate",
            Self::Screw { .. } => "Screw",
            Self::Deform { .. } => "Deform",
            Self::Displace { .. } => "Displace",
            Self::Wireframe { .. } => "Wireframe",
            Self::Weld { .. } => "Weld",
            Self::Triangulate {} => "Triangulate",
            Self::Smooth { .. } => "Smooth",
            Self::Cast { .. } => "Cast",
            Self::EdgeSplit { .. } => "Edge Split",
            Self::LaplacianSmooth { .. } => "Laplacian Smooth",
            Self::Wave { .. } => "Wave",
            Self::Shrinkwrap { .. } => "Shrinkwrap",
            Self::Armature { .. } => "Armature",
        }
    }

    /// The other object it reads, if any.
    #[must_use]
    pub fn target(&self) -> Option<&str> {
        match self {
            Self::Boolean { object, .. } => Some(object),
            Self::Mirror { around, .. } => around.as_deref(),
            Self::Array { offset_object, .. } => offset_object.as_deref(),
            Self::Shrinkwrap { target, .. } => Some(target),
            Self::Armature { armature } => Some(armature),
            _ => None,
        }
    }

    pub fn target_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::Boolean { object, .. } => Some(object),
            Self::Mirror { around, .. } => around.as_mut(),
            Self::Array { offset_object, .. } => offset_object.as_mut(),
            Self::Shrinkwrap { target, .. } => Some(target),
            Self::Armature { armature } => Some(armature),
            _ => None,
        }
    }

    /// The names of all kinds, for menus.
    pub const ALL: [&'static str; 20] = [
        "subdivision", "mirror", "array", "solidify", "bevel", "boolean", "decimate", "screw", "deform", "displace",
        "wireframe", "weld", "triangulate", "smooth", "cast", "edge_split", "laplacian_smooth", "wave", "shrinkwrap",
        "armature",
    ];
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModifierSpec {
    pub enabled: bool,
    #[serde(flatten)]
    pub kind: ModifierKind,
}

fn sat16(v: u32) -> i16 {
    i16::try_from(v).unwrap_or(i16::MAX)
}

/// The stand-in for a pointer to the object with this id.
fn ptr(id: u32) -> dna::Ptr {
    dna::Ptr(0x1000 + u64::from(id))
}

fn new(kind: i32) -> Modifier {
    Modifier::new(kind).expect("the kernel has every kind listed here")
}

/// Our settings as the kernel's (returns `None` for native Rooter modifiers like Shrinkwrap & Armature).
fn to_kernel(kind: &ModifierKind, scene: &Scene) -> Option<Modifier> {
    let object = |name: &str| scene.by_name(name).map_or(dna::Ptr(0), |o| ptr(o.id));
    let axis = |a: Axis| a as u8;
    let mut m = match kind {
        ModifierKind::Subdivision { .. } => new(t::eModifierType_Subsurf),
        ModifierKind::Mirror { .. } => new(t::eModifierType_Mirror),
        ModifierKind::Array { .. } => new(t::eModifierType_Array),
        ModifierKind::Solidify { .. } => new(t::eModifierType_Solidify),
        ModifierKind::Bevel { .. } => new(t::eModifierType_Bevel),
        ModifierKind::Boolean { .. } => new(t::eModifierType_Boolean),
        ModifierKind::Decimate { .. } => new(t::eModifierType_Decimate),
        ModifierKind::Screw { .. } => new(t::eModifierType_Screw),
        ModifierKind::Deform { .. } => new(t::eModifierType_SimpleDeform),
        ModifierKind::Displace { .. } => new(t::eModifierType_Displace),
        ModifierKind::Wireframe { .. } => new(t::eModifierType_Wireframe),
        ModifierKind::Weld { .. } => new(t::eModifierType_Weld),
        ModifierKind::Triangulate {} => new(t::eModifierType_Triangulate),
        ModifierKind::Smooth { .. } => new(t::eModifierType_Smooth),
        ModifierKind::Cast { .. } => new(t::eModifierType_Cast),
        ModifierKind::EdgeSplit { .. } => new(t::eModifierType_EdgeSplit),
        ModifierKind::LaplacianSmooth { .. } => new(t::eModifierType_LaplacianSmooth),
        ModifierKind::Wave { .. } => new(t::eModifierType_Wave),
        ModifierKind::Shrinkwrap { .. } | ModifierKind::Armature { .. } => return None,
    };
    match (kind, &mut m) {
        (ModifierKind::Subdivision { levels, simple }, Modifier::Subsurf(d)) => {
            d.levels = sat16((*levels).min(6));
            d.renderLevels = d.levels;
            d.subdivType = i16::from(*simple);
        }
        (ModifierKind::Mirror { x, y, z, merge, bisect, around }, Modifier::Mirror(d)) => {
            let bit = |on: bool, v: i16| if on { v } else { 0 };
            d.flag = bit(*x, t::MOD_MIR_AXIS_X)
                | bit(*y, t::MOD_MIR_AXIS_Y)
                | bit(*z, t::MOD_MIR_AXIS_Z)
                | bit(!*merge, t::MOD_MIR_NO_MERGE)
                | bit(*x && *bisect, t::MOD_MIR_BISECT_AXIS_X)
                | bit(*y && *bisect, t::MOD_MIR_BISECT_AXIS_Y)
                | bit(*z && *bisect, t::MOD_MIR_BISECT_AXIS_Z);
            d.mirror_ob = around.as_deref().map_or(dna::Ptr(0), object);
        }
        (ModifierKind::Array { count, relative, constant, offset_object, merge }, Modifier::Array(d)) => {
            d.count = i32::try_from((*count).clamp(1, 10_000)).unwrap_or(1);
            d.fit_type = t::MOD_ARR_FIXEDCOUNT;
            d.offset_type = 0;
            if let Some(v) = constant {
                d.offset_type |= t::MOD_ARR_OFF_CONST;
                d.offset = *v;
            }
            if let Some(o) = offset_object {
                d.offset_type |= t::MOD_ARR_OFF_OBJ;
                d.offset_ob = object(o);
            }
            if relative.is_some() || d.offset_type == 0 {
                d.offset_type |= t::MOD_ARR_OFF_RELATIVE;
                d.scale = relative.unwrap_or([1.0, 0.0, 0.0]);
            }
            d.flags = if *merge { t::MOD_ARR_MERGE } else { 0 };
        }
        (ModifierKind::Solidify { thickness, offset, even }, Modifier::Solidify(d)) => {
            d.offset = *thickness;
            d.offset_fac = *offset;
            d.flag = t::MOD_SOLIDIFY_RIM | if *even { t::MOD_SOLIDIFY_EVEN } else { 0 };
        }
        (ModifierKind::Bevel { width, segments, angle }, Modifier::Bevel(d)) => {
            d.value = *width;
            d.res = i32::try_from((*segments).clamp(1, 100)).unwrap_or(1);
            d.lim_flags = if *angle > 0.0 { t::MOD_BEVEL_ANGLE } else { 0 };
            d.bevel_angle = angle.to_radians();
        }
        (ModifierKind::Boolean { object: o, operation }, Modifier::Boolean(d)) => {
            d.object = object(o);
            d.flag = t::eBooleanModifierFlag_Object;
            d.solver = t::eBooleanModifierSolver_Mesh_Arr;
            d.operation = match operation {
                BoolOp::Difference => t::eBooleanModifierOp_Difference,
                BoolOp::Union => t::eBooleanModifierOp_Union,
                BoolOp::Intersect => t::eBooleanModifierOp_Intersect,
            };
        }
        (ModifierKind::Decimate { ratio }, Modifier::Decimate(d)) => d.percent = ratio.clamp(0.0, 1.0),
        (ModifierKind::Screw { angle, steps, rise, turns, axis: a, merge }, Modifier::Screw(d)) => {
            d.angle = angle.to_radians();
            d.steps = (*steps).clamp(2, 1024);
            d.render_steps = d.steps;
            d.screw_ofs = *rise;
            d.iter = (*turns).clamp(1, 1000);
            d.axis = axis(*a);
            d.merge_dist = 0.001;
            d.flag = t::MOD_SCREW_NORMAL_CALC | if *merge { t::MOD_SCREW_MERGE } else { 0 };
        }
        (ModifierKind::Deform { mode, amount, axis: a }, Modifier::SimpleDeform(d)) => {
            let (m, factor) = match mode {
                DeformMode::Twist => (t::MOD_SIMPLEDEFORM_MODE_TWIST, amount.to_radians()),
                DeformMode::Bend => (t::MOD_SIMPLEDEFORM_MODE_BEND, amount.to_radians()),
                DeformMode::Taper => (t::MOD_SIMPLEDEFORM_MODE_TAPER, *amount),
                DeformMode::Stretch => (t::MOD_SIMPLEDEFORM_MODE_STRETCH, *amount),
            };
            d.mode = m;
            d.factor = factor;
            d.deform_axis = axis(*a);
        }
        (ModifierKind::Displace { strength }, Modifier::Displace(d)) => {
            d.strength = *strength;
            d.midlevel = 0.0;
        }
        (ModifierKind::Wireframe { thickness }, Modifier::Wireframe(d)) => d.offset = *thickness,
        (ModifierKind::Weld { distance }, Modifier::Weld(d)) => d.merge_dist = *distance,
        (ModifierKind::Smooth { factor, repeat }, Modifier::Smooth(d)) => {
            d.fac = *factor;
            d.repeat = sat16((*repeat).min(1000));
        }
        (ModifierKind::Cast { shape, factor }, Modifier::Cast(d)) => {
            d.r#type = *shape as i16;
            d.fac = *factor;
        }
        (ModifierKind::EdgeSplit { angle, sharp_edges }, Modifier::EdgeSplit(d)) => {
            d.split_angle = angle.clamp(0.0, 180.0).to_radians();
            d.flags = t::MOD_EDGESPLIT_FROMANGLE | if *sharp_edges { t::MOD_EDGESPLIT_FROMFLAG } else { 0 };
        }
        (ModifierKind::LaplacianSmooth { factor, repeat }, Modifier::LaplacianSmooth(d)) => {
            d.lambda = *factor;
            d.lambda_border = *factor * 0.5;
            d.repeat = sat16((*repeat).min(200));
            d.flag = t::MOD_LAPLACIANSMOOTH_X
                | t::MOD_LAPLACIANSMOOTH_Y
                | t::MOD_LAPLACIANSMOOTH_Z
                | t::MOD_LAPLACIANSMOOTH_NORMALIZED;
        }
        (ModifierKind::Wave { height, width, speed, x, y }, Modifier::Wave(d)) => {
            d.height = *height;
            d.width = (*width).max(0.05);
            d.speed = *speed;
            d.narrow = 1.5;
            d.flag = t::MOD_WAVE_CYCL
                | if *x { t::MOD_WAVE_X } else { 0 }
                | if *y { t::MOD_WAVE_Y } else { 0 };
        }
        _ => {}
    }
    Some(m)
}

fn to_f44(m: Mat4) -> blenlib::math_matrix::Float4x4 {
    blenlib::math_matrix::Float4x4(m.to_cols_array_2d())
}

/// What an object's modifiers make of its mesh, and what each had to say.
#[derive(Clone, Debug)]
pub struct Evaluated {
    pub mesh: Arc<MeshData>,
    /// By modifier; `None` when it went well.
    pub errors: Vec<Option<String>>,
}

/// Runs the stack of an object. `upto` stops after that many modifiers.
#[must_use]
pub fn evaluate(scene: &Scene, id: u32, upto: usize) -> Option<Evaluated> {
    evaluate_at(scene, id, upto, 0)
}

fn evaluate_at(scene: &Scene, id: u32, upto: usize, depth: usize) -> Option<Evaluated> {
    let o = scene.by_id(id)?;
    let base = o.mesh()?;
    let specs = o.modifiers.get(..upto.min(o.modifiers.len()))?;
    let idle = specs.iter().all(|m| !m.enabled);
    let mesh = &match shapes::posed(base, &o.shapes) {
        Some(m) => Arc::new(m),
        // The modifiers would work on every shape too, for nothing.
        None if !idle && shapes::names(base).next().is_some() => Arc::new(shapes::bare(base)),
        None => Arc::clone(base),
    };
    if idle {
        return Some(Evaluated { mesh: Arc::clone(mesh), errors: vec![None; specs.len()] });
    }
    let mut errors = vec![None; specs.len()];
    let mut current = (**mesh).clone();
    let mesh_world = scene.world(o);

    // Evaluate each modifier in exact stack order, seamlessly mixing native Rooter & RustBlender modifiers.
    for (i, spec) in specs.iter().enumerate() {
        if !spec.enabled {
            continue;
        }
        match &spec.kind {
            ModifierKind::Shrinkwrap { target, offset, strength } => {
                let Some(other) = scene.by_name(target) else {
                    errors[i] = Some(format!("there is no object called \"{target}\""));
                    continue;
                };
                if other.id == id || depth > 8 {
                    errors[i] = Some("an object can't shrinkwrap onto itself".into());
                    continue;
                }
                let Some(t_eval) = evaluate_at(scene, other.id, usize::MAX, depth + 1) else {
                    errors[i] = Some(format!("\"{target}\" has no mesh"));
                    continue;
                };
                crate::shrinkwrap::shrinkwrap_mesh(
                    &mut current,
                    mesh_world,
                    &t_eval.mesh,
                    scene.world(other),
                    *offset,
                    None,
                    *strength,
                    false,
                );
            }
            ModifierKind::Armature { armature } => {
                let Some(other) = scene.by_name(armature) else {
                    errors[i] = Some(format!("there is no armature called \"{armature}\""));
                    continue;
                };
                let Some(arm) = other.armature() else {
                    errors[i] = Some(format!("\"{armature}\" is not an armature"));
                    continue;
                };
                crate::rig::deform_mesh(&mut current, mesh_world, arm, scene.world(other));
            }
            _ => {
                let Some(km) = to_kernel(&spec.kind, scene) else { continue };
                let mut objects = HashMap::new();
                if let Some(name) = spec.kind.target() {
                    let Some(other) = scene.by_name(name) else {
                        errors[i] = Some(format!("there is no object called \"{name}\""));
                        continue;
                    };
                    if other.id == id || depth > 8 {
                        errors[i] = Some("an object can't use itself".into());
                        continue;
                    }
                    let needs_mesh = matches!(spec.kind, ModifierKind::Boolean { .. });
                    let m_other = if needs_mesh { evaluate_at(scene, other.id, usize::MAX, depth + 1) } else { None };
                    if needs_mesh && m_other.is_none() {
                        errors[i] = Some(format!("\"{name}\" has no mesh"));
                        continue;
                    }
                    objects.insert(
                        ptr(other.id),
                        modifiers::Object {
                            object_to_world: to_f44(scene.world(other)),
                            mesh: m_other.map(|m| m.mesh),
                            ..Default::default()
                        },
                    );
                }
                let cur_arc = Arc::new(current.clone());
                let object = modifiers::Object {
                    object_to_world: to_f44(mesh_world),
                    totcol: i32::try_from(o.materials.len()).unwrap_or(0),
                    materials: vec![None; o.materials.len()],
                    mesh: Some(cur_arc),
                    ..Default::default()
                };
                let mut ctx = ModifierEvalContext::new(&object, &objects);
                ctx.ctime = scene.clock.frame;
                match guarded(|| Ok(modifiers::mesh_calc_modifiers(&[km], &ctx, current.clone()))) {
                    Ok((done, errs)) => {
                        current = done;
                        if let Some(Some(e)) = errs.into_iter().next() {
                            errors[i] = Some(e.into_owned());
                        }
                    }
                    Err(fault) => {
                        errors[i] = Some(fault);
                    }
                }
            }
        }
    }
    Some(Evaluated { mesh: Arc::new(current), errors })
}
