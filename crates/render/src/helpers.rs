//! Lines that stand for what has no surface: lights, cameras and empties.

use glam::{Mat4, Vec3};
use rooter_core::camera::View;
use rooter_core::draw::DrawEdge;
use rooter_core::scene::LightKind;
use rooter_core::{ObjectKind, Scene};

const DARK: u32 = 5 << 4;
const SELECTED: u32 = 6 << 4;

/// `height` is that of the view in points, by which lights keep their size on the screen.
pub fn lines(scene: &Scene, view: &View, height: f32) -> Vec<DrawEdge> {
    let mut out = Vec::new();
    for o in scene.objects.iter().filter(|o| scene.is_shown(o)) {
        let world = scene.world(o);
        let flags = if o.selected { SELECTED } else { DARK };
        let mut line = |m: &Mat4, a: Vec3, b: Vec3| {
            out.push(DrawEdge { a: m.transform_point3(a).into(), flags, b: m.transform_point3(b).into() });
        };
        match &o.kind {
            ObjectKind::Mesh(_) => {}
            ObjectKind::Armature(arm) => {
                // Draw each bone as a crisp Blender-style octahedral bone stick!
                for (head, tail) in arm.posed_segments() {
                    let axis = tail - head;
                    let len = axis.length();
                    if len < 1e-5 {
                        continue;
                    }
                    let dir = axis / len;
                    let ref_v = if dir.z.abs() > 0.92 { Vec3::X } else { Vec3::Z };
                    let rx = dir.cross(ref_v).normalize_or(Vec3::X) * (len * 0.10);
                    let ry = dir.cross(rx).normalize_or(Vec3::Y) * (len * 0.10);
                    let mid = head + dir * (len * 0.20);
                    let ring = [mid + rx, mid + ry, mid - rx, mid - ry];
                    for k in 0..4 {
                        line(&world, head, ring[k]);
                        line(&world, ring[k], tail);
                        line(&world, ring[k], ring[(k + 1) % 4]);
                    }
                }
            }
            ObjectKind::Empty => {
                for a in [Vec3::X, Vec3::Y, Vec3::Z] {
                    line(&world, -a, a);
                }
            }
            ObjectKind::Light(l) => {
                let at = world.w_axis.truncate();
                let s = view.pixel_size(at, height) * 9.0;
                let m = Mat4::from_scale_rotation_translation(Vec3::splat(s), view.rotation(), at);
                let spot = |i: usize, n: usize, r: f32| {
                    let a = i as f32 / n as f32 * std::f32::consts::TAU;
                    Vec3::new(a.cos() * r, a.sin() * r, 0.0)
                };
                for i in 0..20 {
                    line(&m, spot(i, 20, 0.7), spot(i + 1, 20, 0.7));
                }
                for i in 0..8 {
                    line(&m, spot(i, 8, 1.05), spot(i, 8, 1.5));
                }
                if l.kind != LightKind::Point {
                    let dir = world.transform_vector3(Vec3::NEG_Z).normalize_or(Vec3::NEG_Z);
                    line(&Mat4::IDENTITY, at, at + dir * s * 8.0);
                }
                if l.kind == LightKind::Area {
                    // The panel itself, in its true size.
                    let m = Mat4::from_rotation_translation(world.to_scale_rotation_translation().1, at);
                    for i in 0..32 {
                        line(&m, spot(i, 32, l.size / 2.0), spot(i + 1, 32, l.size / 2.0));
                    }
                }
                if l.kind == LightKind::Spot {
                    let cone_len = s * 10.0;
                    let cone_r = cone_len * (l.spot_angle.clamp(1.0, 170.0) * 0.5).to_radians().tan();
                    let m = Mat4::from_rotation_translation(world.to_scale_rotation_translation().1, at);
                    for i in 0..24 {
                        let a = spot(i, 24, cone_r) - Vec3::Z * cone_len;
                        let b = spot(i + 1, 24, cone_r) - Vec3::Z * cone_len;
                        line(&m, a, b);
                        if i % 6 == 0 {
                            line(&m, Vec3::ZERO, a);
                        }
                    }
                }
            }
            ObjectKind::Camera { fov } => {
                if view.through.is_some_and(|t| t.abs_diff_eq(world, 1e-4)) {
                    continue;
                }
                let h = (fov.to_radians() / 2.0).tan();
                let c = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                    .map(|(x, y): (f32, f32)| Vec3::new(x * h * 16.0 / 9.0, y * h, -1.0));
                for i in 0..4 {
                    line(&world, Vec3::ZERO, c[i]);
                    line(&world, c[i], c[(i + 1) % 4]);
                }
                // Which way is up.
                let top = Vec3::new(0.0, h * 1.6, -1.0);
                line(&world, c[2] * Vec3::new(0.4, 1.1, 1.0), top);
                line(&world, c[3] * Vec3::new(0.4, 1.1, 1.0), top);
                line(&world, c[2] * Vec3::new(0.4, 1.1, 1.0), c[3] * Vec3::new(0.4, 1.1, 1.0));
            }
        }
    }
    out
}
