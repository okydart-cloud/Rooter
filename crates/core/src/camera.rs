//! Where a view is looked at from.

use crate::scene::Scene;
use glam::{Mat4, Quat, Vec2, Vec3};

/// A view that turns around a point, Z up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub target: Vec3,
    pub distance: f32,
    /// Degrees around Z. 0 looks from the front (-Y), 90 from the right (+X).
    pub azimuth: f32,
    /// Degrees above the horizon.
    pub elevation: f32,
    /// Vertical, in degrees.
    pub fov: f32,
    pub ortho: bool,
    /// Looks through a camera instead: its world matrix.
    pub through: Option<Mat4>,
}

impl Default for View {
    fn default() -> Self {
        Self { target: Vec3::ZERO, distance: 11.0, azimuth: 38.0, elevation: 26.0, fov: 38.0, ortho: false, through: None }
    }
}

/// A point on the screen as a line in the world.
#[derive(Clone, Copy, Debug)]
pub struct Ray {
    pub from: Vec3,
    pub dir: Vec3,
}

impl View {
    #[must_use]
    pub fn rotation(&self) -> Quat {
        match self.through {
            Some(m) => m.to_scale_rotation_translation().1,
            None => {
                Quat::from_rotation_z(self.azimuth.to_radians())
                    * Quat::from_rotation_x((90.0 - self.elevation).to_radians())
            }
        }
    }

    #[must_use]
    pub fn eye(&self) -> Vec3 {
        match self.through {
            Some(m) => m.w_axis.truncate(),
            None => self.target + self.rotation() * Vec3::Z * self.distance,
        }
    }

    #[must_use]
    pub fn forward(&self) -> Vec3 {
        self.rotation() * Vec3::NEG_Z
    }
    #[must_use]
    pub fn right(&self) -> Vec3 {
        self.rotation() * Vec3::X
    }
    #[must_use]
    pub fn up(&self) -> Vec3 {
        self.rotation() * Vec3::Y
    }

    #[must_use]
    pub fn view_matrix(&self) -> Mat4 {
        Mat4::from_rotation_translation(self.rotation(), self.eye()).inverse()
    }

    fn is_ortho(&self) -> bool {
        self.ortho && self.through.is_none()
    }

    /// Clip space with reversed depth: 1 near, 0 far.
    #[must_use]
    pub fn projection(&self, aspect: f32) -> Mat4 {
        let near = if self.through.is_some() { 0.05 } else { (self.distance * 0.005).clamp(0.0005, 10.0) };
        if self.is_ortho() {
            let h = self.distance * (self.fov.to_radians() / 2.0).tan();
            // Sees as far behind the eye as before it: from `far` ahead (0) to `far` behind (1).
            let far = self.distance * 50.0 + 200.0;
            return Mat4::from_cols_array_2d(&[
                [1.0 / (h * aspect), 0.0, 0.0, 0.0],
                [0.0, 1.0 / h, 0.0, 0.0],
                [0.0, 0.0, 0.5 / far, 0.0],
                [0.0, 0.0, 0.5, 1.0],
            ]);
        }
        // Without a far end: depth is near / distance.
        let f = 1.0 / (self.fov.to_radians() / 2.0).tan();
        Mat4::from_cols_array_2d(&[
            [f / aspect.max(0.01), 0.0, 0.0, 0.0],
            [0.0, f, 0.0, 0.0],
            [0.0, 0.0, 0.0, -1.0],
            [0.0, 0.0, near, 0.0],
        ])
    }

    #[must_use]
    pub fn matrix(&self, aspect: f32) -> Mat4 {
        self.projection(aspect) * self.view_matrix()
    }

    /// A world point in pixels from the top left; `None` behind the eye.
    #[must_use]
    pub fn project(&self, p: Vec3, size: Vec2) -> Option<Vec2> {
        project(self.matrix(size.x / size.y), p, size)
    }

    #[must_use]
    pub fn ray(&self, at: Vec2, size: Vec2) -> Ray {
        let aspect = size.x / size.y;
        let x = at.x / size.x * 2.0 - 1.0;
        let y = 1.0 - at.y / size.y * 2.0;
        let h = (self.fov.to_radians() / 2.0).tan();
        let side = self.right() * x * h * aspect + self.up() * y * h;
        if self.is_ortho() {
            let from = self.eye() + side * self.distance - self.forward() * 2500.0;
            return Ray { from, dir: self.forward() };
        }
        Ray { from: self.eye(), dir: (self.forward() + side).normalize() }
    }

    /// How large a pixel is in the world, at a point.
    #[must_use]
    pub fn pixel_size(&self, p: Vec3, height: f32) -> f32 {
        let depth = if self.is_ortho() { self.distance } else { (p - self.eye()).dot(self.forward()).max(1e-4) };
        2.0 * depth * (self.fov.to_radians() / 2.0).tan() / height
    }

    /// Moves so that a box fills the view.
    pub fn frame(&mut self, lo: Vec3, hi: Vec3, aspect: f32) {
        self.through = None;
        self.target = (lo + hi) / 2.0;
        // The corners of the box, not a ball around it, so long things fill the view too.
        let (right, up, fwd) = (self.right(), self.up(), self.forward());
        let t = (self.fov.to_radians() / 2.0).tan();
        let mut need = 0.0f32;
        for i in 0..8 {
            let c = Vec3::new(
                if i & 1 == 0 { lo.x } else { hi.x },
                if i & 2 == 0 { lo.y } else { hi.y },
                if i & 4 == 0 { lo.z } else { hi.z },
            ) - self.target;
            let depth = if self.is_ortho() { 0.0 } else { c.dot(fwd) };
            need = need.max(c.dot(up).abs() / t - depth).max(c.dot(right).abs() / (t * aspect) - depth);
        }
        self.distance = (need * 1.15).max(0.05);
    }

    /// Azimuth and elevation of a named view.
    #[must_use]
    pub fn named(name: &str) -> Option<(f32, f32)> {
        Some(match name {
            "front" => (0.0, 0.0),
            "back" => (180.0, 0.0),
            "right" => (90.0, 0.0),
            "left" => (-90.0, 0.0),
            "top" => (0.0, 90.0),
            "bottom" => (0.0, -90.0),
            "iso" | "perspective" => (38.0, 26.0),
            _ => return None,
        })
    }

    /// Through a camera of the scene.
    #[must_use]
    pub fn camera(scene: &Scene, name: Option<&str>) -> Option<Self> {
        let is_camera = |o: &crate::Object| matches!(o.kind, crate::ObjectKind::Camera { .. });
        let o = match name {
            Some(n) => scene.by_name(n).filter(|o| is_camera(o))?,
            None => scene.active().filter(|o| is_camera(o)).or_else(|| scene.objects.iter().find(|o| is_camera(o)))?,
        };
        let crate::ObjectKind::Camera { fov } = o.kind else { return None };
        Some(Self { through: Some(scene.world(o)), fov, ..Self::default() })
    }
}

#[must_use]
pub fn project(m: Mat4, p: Vec3, size: Vec2) -> Option<Vec2> {
    let c = m * p.extend(1.0);
    (c.w > 1e-6).then(|| Vec2::new((c.x / c.w + 1.0) * 0.5 * size.x, (1.0 - c.y / c.w) * 0.5 * size.y))
}
