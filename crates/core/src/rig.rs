//! Armature skeletons, automatic capsule-heat skinning weights, Linear Blend Skinning (LBS) deformation,
//! analytical 2-bone Inverse Kinematics (IK), and humanoid rig preset.

use crate::scene::euler_quat;
use blenkernel::attribute_storage::{AttrData, AttrDomain, AttrValues, Attribute};
use bmesh::MeshData;
use glam::{Mat4, Quat, Vec3};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;

/// Per-vertex skinning attributes stored on a bound mesh (up to 4 bones per vertex).
pub const SKIN_BONES: &str = ".skin_bones";
pub const SKIN_WEIGHTS: &str = ".skin_weights";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Bone {
    pub name: String,
    #[serde(default)]
    pub parent: Option<String>,
    /// Rest head (joint pivot) in armature local space.
    pub head: [f32; 3],
    /// Rest tail (end tip) in armature local space.
    pub tail: [f32; 3],
    /// Pose rotation in degrees (local X, Y, Z around head).
    #[serde(default)]
    pub pose_rotation: [f32; 3],
    /// Pose translation offset in armature space.
    #[serde(default)]
    pub pose_location: [f32; 3],
    /// Pose scale around head (default [1, 1, 1]).
    #[serde(default = "ones")]
    pub pose_scale: [f32; 3],
}

fn ones() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

impl Bone {
    #[must_use]
    pub fn new(name: &str, parent: Option<&str>, head: [f32; 3], tail: [f32; 3]) -> Self {
        Self {
            name: name.into(),
            parent: parent.map(str::to_owned),
            head,
            tail,
            pose_rotation: [0.0; 3],
            pose_location: [0.0; 3],
            pose_scale: [1.0; 3],
        }
    }

    #[must_use]
    pub fn length(&self) -> f32 {
        Vec3::from_array(self.head).distance(Vec3::from_array(self.tail)).max(1e-4)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ArmatureData {
    pub bones: Vec<Bone>,
}

impl ArmatureData {
    /// Builds a clean 19-bone humanoid skeleton fitted to a figure of height `h` standing on `Z = 0` facing `-Y`.
    #[must_use]
    pub fn humanoid(height: f32) -> Self {
        let s = (height / 1.70).clamp(0.1, 10.0);
        let p = |x: f32, y: f32, z: f32| [x * s, y * s, z * s];
        let bones = vec![
            Bone::new("Hips", None, p(0.0, 0.0, 0.90), p(0.0, 0.0, 1.04)),
            Bone::new("Spine", Some("Hips"), p(0.0, 0.0, 1.04), p(0.0, 0.0, 1.24)),
            Bone::new("Chest", Some("Spine"), p(0.0, 0.0, 1.24), p(0.0, 0.0, 1.44)),
            Bone::new("Neck", Some("Chest"), p(0.0, 0.0, 1.44), p(0.0, 0.0, 1.53)),
            Bone::new("Head", Some("Neck"), p(0.0, 0.0, 1.53), p(0.0, 0.0, 1.72)),
            // Right arm (+X)
            Bone::new("ShoulderR", Some("Chest"), p(0.04, 0.0, 1.40), p(0.18, 0.0, 1.40)),
            Bone::new("UpperArmR", Some("ShoulderR"), p(0.18, 0.0, 1.40), p(0.42, 0.02, 1.20)),
            Bone::new("ForearmR", Some("UpperArmR"), p(0.42, 0.02, 1.20), p(0.62, -0.02, 1.00)),
            Bone::new("HandR", Some("ForearmR"), p(0.62, -0.02, 1.00), p(0.74, -0.04, 0.92)),
            // Left arm (-X)
            Bone::new("ShoulderL", Some("Chest"), p(-0.04, 0.0, 1.40), p(-0.18, 0.0, 1.40)),
            Bone::new("UpperArmL", Some("ShoulderL"), p(-0.18, 0.0, 1.40), p(-0.42, 0.02, 1.20)),
            Bone::new("ForearmL", Some("UpperArmL"), p(-0.42, 0.02, 1.20), p(-0.62, -0.02, 1.00)),
            Bone::new("HandL", Some("ForearmL"), p(-0.62, -0.02, 1.00), p(-0.74, -0.04, 0.92)),
            // Right leg (+X)
            Bone::new("ThighR", Some("Hips"), p(0.10, 0.0, 0.88), p(0.11, -0.01, 0.48)),
            Bone::new("ShinR", Some("ThighR"), p(0.11, -0.01, 0.48), p(0.11, 0.01, 0.08)),
            Bone::new("FootR", Some("ShinR"), p(0.11, 0.01, 0.08), p(0.11, -0.18, 0.02)),
            // Left leg (-X)
            Bone::new("ThighL", Some("Hips"), p(-0.10, 0.0, 0.88), p(-0.11, -0.01, 0.48)),
            Bone::new("ShinL", Some("ThighL"), p(-0.11, -0.01, 0.48), p(-0.11, 0.01, 0.08)),
            Bone::new("FootL", Some("ShinL"), p(-0.11, 0.01, 0.08), p(-0.11, -0.18, 0.02)),
        ];
        Self { bones }
    }

    #[must_use]
    pub fn bone(&self, name: &str) -> Option<&Bone> {
        self.bones.iter().find(|b| b.name == name)
    }

    pub fn bone_mut(&mut self, name: &str) -> Option<&mut Bone> {
        self.bones.iter_mut().find(|b| b.name == name)
    }

    /// Computes each bone's skinning deformation matrix `M_pose * M_rest^-1` in armature local space.
    #[must_use]
    pub fn skin_matrices(&self) -> Vec<Mat4> {
        let index: HashMap<&str, usize> = self.bones.iter().enumerate().map(|(i, b)| (b.name.as_str(), i)).collect();
        let n = self.bones.len();
        let mut cache: Vec<Option<Mat4>> = vec![None; n];
        fn eval(i: usize, bones: &[Bone], index: &HashMap<&str, usize>, cache: &mut [Option<Mat4>], depth: u32) -> Mat4 {
            if let Some(m) = cache[i] {
                return m;
            }
            if depth > 64 {
                return Mat4::IDENTITY;
            }
            let b = &bones[i];
            let parent_m = b
                .parent
                .as_deref()
                .and_then(|p| index.get(p).copied())
                .filter(|&pi| pi != i)
                .map_or(Mat4::IDENTITY, |pi| eval(pi, bones, index, cache, depth + 1));
            let h = Vec3::from_array(b.head);
            let q = euler_quat(Vec3::from_array(b.pose_rotation));
            let sc = Vec3::from_array(b.pose_scale);
            let tr = Vec3::from_array(b.pose_location);
            // Local deformation pivoting cleanly around bone rest `head`!
            let local_def = Mat4::from_translation(h + tr)
                * Mat4::from_scale_rotation_translation(sc, q, Vec3::ZERO)
                * Mat4::from_translation(-h);
            let m = parent_m * local_def;
            cache[i] = Some(m);
            m
        }
        for i in 0..n {
            eval(i, &self.bones, &index, &mut cache, 0);
        }
        cache.into_iter().map(|m| m.unwrap_or(Mat4::IDENTITY)).collect()
    }

    /// Returns posed `(head, tail)` endpoints for every bone in armature local space (for viewport drawing & IK).
    #[must_use]
    pub fn posed_segments(&self) -> Vec<(Vec3, Vec3)> {
        let mats = self.skin_matrices();
        self.bones
            .iter()
            .zip(mats)
            .map(|(b, m)| (m.transform_point3(Vec3::from_array(b.head)), m.transform_point3(Vec3::from_array(b.tail))))
            .collect()
    }

    /// Analytical 2-bone IK solver: rotates `end_bone`'s parent (upper) and `end_bone` (lower) so the
    /// lower bone's tail reaches `target_local` cleanly in armature space!
    pub fn solve_two_bone_ik(&mut self, lower_bone_name: &str, target_local: Vec3, pole_local: Option<Vec3>) -> Result<String, String> {
        let lower_idx = self
            .bones
            .iter()
            .position(|b| b.name == lower_bone_name)
            .ok_or_else(|| format!("there is no bone \"{lower_bone_name}\""))?;
        let upper_name = self.bones[lower_idx]
            .parent
            .clone()
            .ok_or_else(|| format!("bone \"{lower_bone_name}\" has no parent for 2-bone IK"))?;
        let upper_idx = self
            .bones
            .iter()
            .position(|b| b.name == upper_name)
            .ok_or_else(|| format!("parent bone \"{upper_name}\" is missing"))?;

        // Reset both bones' pose rotations to compute clean rest-space chain with grandparent transforms intact.
        self.bones[upper_idx].pose_rotation = [0.0; 3];
        self.bones[lower_idx].pose_rotation = [0.0; 3];
        let mats = self.skin_matrices();
        let grand_m = self.bones[upper_idx]
            .parent
            .as_deref()
            .and_then(|pn| self.bones.iter().position(|b| b.name == pn))
            .map_or(Mat4::IDENTITY, |gi| mats[gi]);
        let inv_grand = grand_m.inverse();

        let a = Vec3::from_array(self.bones[upper_idx].head);
        let b = Vec3::from_array(self.bones[upper_idx].tail);
        let c = Vec3::from_array(self.bones[lower_idx].tail);
        let t = inv_grand.transform_point3(target_local);

        let l1 = a.distance(b).max(1e-4);
        let l2 = b.distance(c).max(1e-4);
        let to_t = t - a;
        let d = to_t.length().clamp((l1 - l2).abs() + 1e-4, l1 + l2 - 1e-4);
        let dir = to_t.normalize_or(Vec3::NEG_Z);

        // Law of cosines for interior angles at shoulder/hip (`alpha`) and elbow/knee (`beta`).
        let cos_alpha = ((l1 * l1 + d * d - l2 * l2) / (2.0 * l1 * d)).clamp(-1.0, 1.0);
        let alpha = cos_alpha.acos();

        // Bend plane normal from optional pole vector (or default natural bend axis).
        let pole_dir = pole_local
            .map(|p| (inv_grand.transform_point3(p) - a).normalize_or(Vec3::NEG_Y))
            .unwrap_or_else(|| {
                let rest_bend = (b - a).cross(c - b);
                if rest_bend.length_squared() > 1e-6 {
                    dir.cross(rest_bend.normalize())
                } else {
                    Vec3::NEG_Y
                }
            });
        let bend_side = (pole_dir - dir * pole_dir.dot(dir)).normalize_or(Vec3::NEG_Y);
        let bend_axis = dir.cross(bend_side).normalize_or(Vec3::X);

        let desired_upper_dir = Quat::from_axis_angle(bend_axis, alpha) * dir;
        let rest_upper_dir = (b - a).normalize_or(Vec3::NEG_Z);
        let q_upper = Quat::from_rotation_arc(rest_upper_dir, desired_upper_dir);

        let new_b = a + desired_upper_dir * l1;
        let desired_lower_dir = (t - new_b).normalize_or(dir);
        let rest_lower_after_upper = q_upper * (c - b).normalize_or(Vec3::NEG_Z);
        let q_lower_world = Quat::from_rotation_arc(rest_lower_after_upper, desired_lower_dir);
        // Convert lower rotation into upper's local frame.
        let q_lower_local = q_upper.inverse() * q_lower_world * q_upper;

        self.bones[upper_idx].pose_rotation = crate::scene::quat_euler(q_upper).to_array();
        self.bones[lower_idx].pose_rotation = crate::scene::quat_euler(q_lower_local).to_array();
        Ok(format!("solved 2-bone IK on \"{upper_name}\" -> \"{lower_bone_name}\""))
    }
}

/// Automatically computes smooth capsule-distance skinning weights (top 4 bones per vertex)
/// and stores them on `mesh` as `.skin_bones` and `.skin_weights`.
pub fn bind_automatic_weights(
    mesh: &mut MeshData,
    mesh_world: Mat4,
    armature: &ArmatureData,
    arm_world: Mat4,
    falloff_power: f32,
) -> Result<usize, String> {
    if armature.bones.is_empty() {
        return Err("armature has no bones".into());
    }
    if armature.bones.len() > 255 {
        return Err("at most 255 bones are supported for skinning".into());
    }
    let to_arm = arm_world.inverse() * mesh_world;
    let segments: Vec<(Vec3, Vec3, f32)> = armature
        .bones
        .iter()
        .map(|b| (Vec3::from_array(b.head), Vec3::from_array(b.tail), b.length()))
        .collect();
    let power = falloff_power.clamp(1.0, 8.0);

    let per_vert: Vec<([u8; 4], [f32; 4])> = mesh
        .positions
        .par_iter()
        .map(|&pos| {
            let p = to_arm.transform_point3(Vec3::from_array(pos));
            let mut scores: Vec<(usize, f32)> = segments
                .iter()
                .enumerate()
                .map(|(bi, &(h, t, len))| {
                    let ht = t - h;
                    let u = ((p - h).dot(ht) / ht.length_squared().max(1e-8)).clamp(0.0, 1.0);
                    let q = h + ht * u;
                    let d = p.distance(q);
                    // Smooth capsule falloff scaled gently by bone length so tiny finger/neck bones don't overwhelm limbs.
                    let w = 1.0 / (d / (len * 0.5 + 0.04) + 0.03).powf(power);
                    (bi, w)
                })
                .collect();
            scores.sort_by(|a, b| b.1.total_cmp(&a.1));
            let mut ids = [0u8; 4];
            let mut wts = [0.0f32; 4];
            let mut sum = 0.0f32;
            for (slot, &(bi, w)) in scores.iter().take(4).enumerate() {
                ids[slot] = bi as u8;
                wts[slot] = w;
                sum += w;
            }
            if sum > 1e-8 {
                for w in &mut wts {
                    *w /= sum;
                }
            } else {
                wts[0] = 1.0;
            }
            (ids, wts)
        })
        .collect();

    let n = per_vert.len();
    let bones_packed: Vec<i32> = per_vert
        .iter()
        .map(|(ids, _)| i32::from_le_bytes(*ids))
        .collect();
    let weights_packed: Vec<[f32; 4]> = per_vert.iter().map(|(_, w)| *w).collect();

    mesh.attributes.remove(SKIN_BONES);
    mesh.attributes.remove(SKIN_WEIGHTS);
    mesh.attributes.add(Attribute {
        name: SKIN_BONES.into(),
        domain: AttrDomain::Point,
        data: AttrData::Array(AttrValues::Int32(Cow::Owned(bones_packed))),
    });
    mesh.attributes.add(Attribute {
        name: SKIN_WEIGHTS.into(),
        domain: AttrDomain::Point,
        data: AttrData::Array(AttrValues::ColorFloat(Cow::Owned(weights_packed))),
    });
    Ok(n)
}

/// Deforms a mesh in place using Linear Blend Skinning from `armature`.
pub fn deform_mesh(mesh: &mut MeshData, mesh_world: Mat4, armature: &ArmatureData, arm_world: Mat4) {
    let bones_attr = match mesh.attributes.lookup(SKIN_BONES).map(|a| &a.data) {
        Some(AttrData::Array(AttrValues::Int32(v))) if v.len() == mesh.verts_num() => v.to_vec(),
        _ => return,
    };
    let weights_attr = match mesh.attributes.lookup(SKIN_WEIGHTS).map(|a| &a.data) {
        Some(AttrData::Array(AttrValues::ColorFloat(v))) if v.len() == mesh.verts_num() => v.to_vec(),
        _ => return,
    };
    let skin_mats = armature.skin_matrices();
    if skin_mats.is_empty() {
        return;
    }
    let to_arm = arm_world.inverse() * mesh_world;
    let to_mesh = to_arm.inverse();

    mesh.positions
        .par_iter_mut()
        .enumerate()
        .for_each(|(vi, pos)| {
            let p_arm = to_arm.transform_point3(Vec3::from_array(*pos));
            let ids = bones_attr[vi].to_le_bytes();
            let wts = weights_attr[vi];
            let mut blended = Vec3::ZERO;
            let mut w_sum = 0.0f32;
            for k in 0..4 {
                let w = wts[k];
                if w > 1e-5 {
                    if let Some(mat) = skin_mats.get(ids[k] as usize) {
                        blended += mat.transform_point3(p_arm) * w;
                        w_sum += w;
                    }
                }
            }
            if w_sum > 1e-5 {
                let p_out = to_mesh.transform_point3(blended / w_sum);
                *pos = p_out.to_array();
            }
        });
}
