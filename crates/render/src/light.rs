//! Lights, how the scene looks from them, and from where on them each pass takes its light.

use crate::gpu::{GpuLight, Layer, MAX_LAYERS};
use glam::{Mat4, Vec2, Vec3, Vec4};
use rooter_core::scene::LightKind;
use rooter_core::{ObjectKind, Scene};
use std::f32::consts::{PI, TAU};

/// As many lamps cast shadows, the strongest ones.
const SHADOWED: usize = 4;
/// How many looks at the scene are kept from each lamp, and from the surroundings (`SKY` in the shader). A new
/// one takes the place of the oldest, so that every pass has soft shadows, and few maps have to be drawn.
const LOOKS: u32 = 4;
const SKY_LOOKS: u32 = 8;

pub struct Lamp {
    kind: LightKind,
    /// Its place; for a sun the direction towards it.
    at: Vec3,
    /// Which way it shines.
    aim: Vec3,
    /// What gets to a place at a distance of 1 in front of it.
    color: Vec3,
    /// Half its size; for a sun how far it reaches at a distance of 1.
    half: f32,
    /// Spot cone [cos_outer, cos_inner].
    spot: [f32; 2],
}

/// The lamps of a scene, those first that matter most. One of our own when there are none.
pub fn lamps(scene: &Scene, middle: Vec3) -> (Vec<Lamp>, bool) {
    let mut all: Vec<Lamp> = scene
        .objects
        .iter()
        .filter(|o| scene.is_shown(o))
        .filter_map(|o| {
            let ObjectKind::Light(l) = &o.kind else { return None };
            let world = scene.world(o);
            let aim = world.transform_vector3(Vec3::NEG_Z).normalize_or(Vec3::NEG_Z);
            let at = world.w_axis.truncate();
            let (at, power, half) = match l.kind {
                LightKind::Sun => (-aim, l.power, (l.size.clamp(0.0, 170.0).to_radians() / 2.0).tan()),
                LightKind::Point => (at, l.power / (4.0 * PI), l.size / 2.0),
                LightKind::Area => (at, l.power / PI, l.size / 2.0),
                LightKind::Spot => (at, l.power / (2.0 * PI), l.size / 2.0),
            };
            let outer_rad = (l.spot_angle.clamp(1.0, 175.0) * 0.5).to_radians();
            let inner_rad = outer_rad * (1.0 - l.spot_blend.clamp(0.0, 0.99));
            Some(Lamp {
                kind: l.kind,
                at,
                aim,
                color: Vec3::from(l.color) * power,
                half,
                spot: [outer_rad.cos(), inner_rad.cos()],
            })
        })
        .collect();
    let strength = |l: &Lamp| match l.kind {
        LightKind::Sun => l.color.max_element(),
        _ => l.color.max_element() / l.at.distance_squared(middle).max(1e-4),
    };
    all.sort_by(|a, b| strength(b).total_cmp(&strength(a)));
    let own = all.is_empty();
    if own {
        let at = Vec3::new(-0.45, -0.6, 0.85).normalize();
        all.push(Lamp {
            kind: LightKind::Sun,
            at,
            aim: -at,
            color: Vec3::new(3.0, 2.9, 2.75),
            half: 0.06,
            spot: [-1.0, -1.0],
        });
    }
    (all, !own)
}

/// A ball around what there is to light.
#[derive(Clone, Copy)]
pub struct Ball {
    pub middle: Vec3,
    pub radius: f32,
    pub lo: Vec3,
    pub hi: Vec3,
}

/// The shadow maps a set of lamps needs.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Plan {
    /// For each lamp its first map, and how many one look at the scene has.
    pub maps: Vec<[u32; 2]>,
    /// How many looks there are from each lamp.
    pub looks: u32,
    /// The first map of the surroundings and how many there are.
    pub sky: [u32; 2],
    pub layers: u32,
}

impl Plan {
    pub fn of(lamps: &[Lamp], ball: Option<Ball>) -> Self {
        let mut sides = vec![0; lamps.len()];
        let Some(ball) = ball else {
            return Self { maps: vec![[0, 0]; lamps.len()], looks: 1, sky: [0, 0], layers: 1 };
        };
        let mut cube = false;
        for (n, l) in sides.iter_mut().zip(lamps).take(SHADOWED) {
            // Six maps are a lot, so only one lamp may have them.
            *n = match l.is_cube(ball) {
                false => 1,
                true if !cube => 6,
                true => 0,
            };
            cube |= *n == 6;
        }
        let all: u32 = sides.iter().sum();
        let mut looks = LOOKS;
        while looks > 1 && all * looks + SKY_LOOKS > MAX_LAYERS as u32 {
            looks -= 1;
        }
        let mut first = 0;
        let maps = sides
            .iter()
            .map(|&n| {
                let at = [first, n];
                first += n * looks;
                at
            })
            .collect();
        Self { maps, looks, sky: [first, SKY_LOOKS], layers: first + SKY_LOOKS }
    }

    /// The side of the maps: fewer may be larger.
    pub fn size(&self) -> u32 {
        if self.layers <= 12 { 1536 } else { 1024 }
    }
}

/// The numbers a pass is made with, each from 0 to 1.
#[derive(Clone, Copy, Debug)]
pub struct Dice {
    pub pixel: Vec2,
    pub lamp: Vec2,
    pub sky: Vec2,
    pub soak: Vec2,
    pub turn: f32,
    pub chance: f32,
}

/// The bits of `x` mixed so that each depends only on those before it (Laine and Karras, with the numbers
/// of Vegdahl), and the other way round: places in a row of halves of halves are swapped, but stay together.
fn swapped(x: u32, seed: u32) -> u32 {
    let mut x = x.reverse_bits();
    x ^= x.wrapping_mul(0x3d20_adea);
    x = x.wrapping_add(seed);
    x = x.wrapping_mul((seed >> 16) | 1);
    x ^= x.wrapping_mul(0x0552_6c56);
    x ^= x.wrapping_mul(0x53a2_2864);
    x.reverse_bits()
}

/// Point `i` of an endless row of them in a square. However many one takes, they lie evenly, and so do
/// those of every part of the row (Sobol's points, swapped after Burley).
fn point(i: u32, seed: u32) -> Vec2 {
    let mixed = |n: u32| (seed.wrapping_add(n)).wrapping_mul(0x9E37_79B9) ^ 0x2545_F491;
    let i = swapped(i, mixed(1));
    let x = i.reverse_bits();
    let (mut y, mut v, mut k) = (0u32, 1u32 << 31, i);
    while k != 0 {
        if k & 1 != 0 {
            y ^= v;
        }
        k >>= 1;
        v ^= v >> 1;
    }
    let part = |b: u32| (b >> 8) as f32 / 16_777_216.0;
    Vec2::new(part(swapped(x, mixed(2))), part(swapped(y, mixed(3))))
}

impl Dice {
    /// Those of pass `i`.
    #[must_use]
    pub fn of(i: u32) -> Self {
        Self {
            pixel: point(i, 11),
            lamp: point(i, 223),
            sky: point(i, 3301),
            soak: point(i, 47_017),
            turn: point(i, 990_001).x,
            chance: (i as f32 * 0.618_034).fract(),
        }
    }
}

/// A point of a round disc, spread evenly.
fn on_disc(u: Vec2) -> Vec2 {
    let (s, c) = (u.y * TAU).sin_cos();
    Vec2::new(c, s) * u.x.sqrt()
}

fn sideways(d: Vec3) -> (Vec3, Vec3) {
    let right = d.cross(if d.z.abs() > 0.95 { Vec3::X } else { Vec3::Z }).normalize();
    (right, right.cross(d))
}

impl Lamp {
    /// Whether it is so close that one map can't take in everything around it.
    fn is_cube(&self, ball: Ball) -> bool {
        self.kind == LightKind::Point && self.at.distance(ball.middle) < ball.radius * 1.08
    }

    /// The lamp as one pass sees it: from another point of it each time.
    fn moved(&self, middle: Vec3, u: Vec2) -> Vec3 {
        let p = on_disc(u) * self.half;
        let face = match self.kind {
            LightKind::Sun => self.at,
            LightKind::Point => (middle - self.at).normalize_or(Vec3::X),
            LightKind::Area | LightKind::Spot => self.aim,
        };
        let (right, up) = sideways(face);
        let at = self.at + right * p.x + up * p.y;
        if self.kind == LightKind::Sun { at.normalize() } else { at }
    }

    fn layers(&self, at: Vec3, ball: Ball, dice: &Dice, size: u32) -> Vec<Layer> {
        let turn = dice.turn * TAU;
        if self.kind == LightKind::Sun {
            return vec![parallel(at, ball, turn, size)];
        }
        if self.kind == LightKind::Spot {
            let half = ((1.0 - self.spot[0] * self.spot[0]).max(0.0).sqrt() / self.spot[0].max(0.05)).clamp(0.08, 4.0);
            let to = ball.middle - at;
            let d = to.length();
            return vec![spreading(at, self.aim, half, [(d - ball.radius).max(0.05), d + ball.radius], turn, size)];
        }
        if self.is_cube(ball) {
            return cube(at, ball, size);
        }
        let to = ball.middle - at;
        let d = to.length();
        if d > ball.radius * 1.05 {
            let wide = (ball.radius / d).min(0.98);
            let half = wide / (1.0 - wide * wide).sqrt();
            return vec![spreading(at, to / d, half, [(d - ball.radius).max(d * 0.01), d + ball.radius], turn, size)];
        }
        // An area in the middle of things lights only what is before it.
        vec![spreading(at, self.aim, 3.2, [ball.radius * 0.004, d + ball.radius], turn, size)]
    }
}

/// The lamps for the GPU. There are `looks` from each of them in the maps.
pub fn shine(lamps: &[Lamp], plan: &Plan, looks: u32) -> Vec<GpuLight> {
    let kind = |l: &Lamp| match l.kind {
        LightKind::Point => 0.0,
        LightKind::Sun => 1.0,
        LightKind::Area => 2.0,
        LightKind::Spot => 3.0,
    };
    lamps
        .iter()
        .zip(&plan.maps)
        .map(|(l, &[first, n])| GpuLight {
            place: l.at.extend(kind(l)).into(),
            color: l.color.extend(0.0).into(),
            aim: l.aim.extend(l.half).into(),
            spot: [l.spot[0], l.spot[1], 0.0, 0.0],
            shadow: [first, n, looks, 0],
        })
        .collect()
}

/// A new look from each lamp, the `k`th of those that are kept: the maps to draw and what is seen in them.
pub fn looks(lamps: &[Lamp], plan: &Plan, ball: Ball, k: u32, dice: &Dice, size: u32) -> Vec<(u32, Layer)> {
    let mut all = Vec::new();
    for (l, &[first, n]) in lamps.iter().zip(&plan.maps).filter(|(_, m)| m[1] > 0) {
        let layers = l.layers(l.moved(ball.middle, dice.lamp), ball, dice, size);
        all.extend(layers.into_iter().enumerate().map(|(i, y)| (first + k * n + i as u32, y)));
    }
    all
}

/// A direction, all of them equally likely.
pub fn direction(u: Vec2) -> Vec3 {
    let z = 1.0 - 2.0 * u.x;
    let r = (1.0 - z * z).max(0.0).sqrt();
    let (s, c) = (u.y * TAU).sin_cos();
    Vec3::new(r * c, r * s, z)
}

/// The map for the light of the surroundings that comes from `d`. `light` is over how likely that is.
pub fn sky(d: Vec3, light: Vec3, ball: Ball, dice: &Dice, size: u32) -> Layer {
    Layer { light: light.extend(0.0).into(), ..parallel(d, ball, dice.turn * TAU, size) }
}

/// Rays that come from one direction. `at` points towards the light.
fn parallel(at: Vec3, ball: Ball, turn: f32, size: u32) -> Layer {
    let (r, u) = sideways(at);
    let (s, c) = turn.sin_cos();
    let (right, up) = (r * c + u * s, u * c - r * s);
    let radius = ball.radius.max(1e-4);
    let eye = ball.middle + at * radius;
    let row = |d: Vec3, k: f32| (d * k).extend(-d.dot(eye) * k);
    let m = Mat4::from_cols(row(right, 1.0 / radius), row(up, 1.0 / radius), row(-at, 0.5 / radius), Vec4::W).transpose();
    let info = [2.0 * radius / size as f32, 0.0, 0.0, 2.0 * radius];
    Layer { matrix: m, eye: at.extend(1.0).into(), info, light: [0.0; 4] }
}

/// Rays from a point. `half` is how far the map reaches to its sides at a distance of 1.
fn spreading(at: Vec3, forward: Vec3, half: f32, [near, far]: [f32; 2], turn: f32, size: u32) -> Layer {
    let (r, u) = sideways(forward);
    let (s, c) = turn.sin_cos();
    along(at, r * c + u * s, u * c - r * s, forward, half, [near, far], size)
}

fn along(at: Vec3, right: Vec3, up: Vec3, forward: Vec3, half: f32, [near, far]: [f32; 2], size: u32) -> Layer {
    let a = far / (far - near);
    let row = |d: Vec3, k: f32, add: f32| (d * k).extend(-d.dot(at) * k + add);
    let m = Mat4::from_cols(
        row(right, 1.0 / half, 0.0),
        row(up, 1.0 / half, 0.0),
        row(forward, a, -a * near),
        row(forward, 1.0, 0.0),
    )
    .transpose();
    let info = [2.0 * half / size as f32, 1.0, near, far];
    Layer { matrix: m, eye: at.extend(0.0).into(), info, light: [0.0; 4] }
}

fn cube(at: Vec3, ball: Ball, size: u32) -> Vec<Layer> {
    let far = (at - ball.lo).abs().max((at - ball.hi).abs()).length().max(0.1) * 1.01;
    // A little more than a quarter turn, so that the soft edges have something beyond the border.
    [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z]
        .map(|d| {
            let (right, up) = sideways(d);
            along(at, right, up, d, 1.02, [far * 0.002, far], size)
        })
        .to_vec()
}

fn corners(m: &Mat4, (lo, hi): (Vec3, Vec3)) -> [Vec4; 8] {
    std::array::from_fn(|i| {
        let pick = |bit: usize, a: f32, b: f32| if i >> bit & 1 == 0 { a } else { b };
        *m * Vec4::new(pick(0, lo.x, hi.x), pick(1, lo.y, hi.y), pick(2, lo.z, hi.z), 1.0)
    })
}

/// The box around a box that was moved.
pub fn moved(b: (Vec3, Vec3), m: Mat4) -> (Vec3, Vec3) {
    let c = corners(&m, b).map(Vec4::truncate);
    (c.iter().fold(Vec3::MAX, |a, p| a.min(*p)), c.iter().fold(Vec3::MIN, |a, p| a.max(*p)))
}

/// Whether a box may be in sight of a matrix. Says yes too often, never no wrongly.
pub fn may_see(m: &Mat4, b: (Vec3, Vec3)) -> bool {
    let corners = corners(m, b);
    let all = |f: &dyn Fn(&Vec4) -> bool| corners.iter().all(f);
    !(all(&|c| c.x > c.w) || all(&|c| c.x < -c.w) || all(&|c| c.y > c.w) || all(&|c| c.y < -c.w))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ball() -> Ball {
        Ball { middle: Vec3::new(1.0, 2.0, 3.0), radius: 2.0, lo: Vec3::new(0.0, 1.0, 2.0), hi: Vec3::new(2.0, 3.0, 4.0) }
    }

    /// Everything in the ball is in every map that has to take it in, nearer things with less depth.
    #[test]
    fn maps_take_in_the_scene() {
        let b = ball();
        let at = b.middle + Vec3::new(3.0, -4.0, 5.0);
        let to = (b.middle - at).normalize();
        let d = at.distance(b.middle);
        let wide = b.radius / d;
        for turn in [0.0, 1.0, 4.0] {
            let half = wide / (1.0 - wide * wide).sqrt();
            for l in [parallel(-to, b, turn, 1024), spreading(at, to, half, [d - b.radius, d + b.radius], turn, 1024)] {
                let see = |p: Vec3| l.matrix.project_point3(p);
                for i in 0..200 {
                    let u = Vec2::new((i as f32 + 0.5) / 200.0, (i as f32 * 0.618).fract());
                    let z = 1.0 - 2.0 * u.x;
                    let r = (1.0 - z * z).sqrt();
                    let p = b.middle + Vec3::new(r * (u.y * TAU).cos(), r * (u.y * TAU).sin(), z) * b.radius * 0.999;
                    let s = see(p);
                    assert!(s.x.abs() <= 1.001 && s.y.abs() <= 1.001 && (-0.001..=1.001).contains(&s.z), "{s}");
                }
                assert!(see(b.middle - to).z < see(b.middle + to).z);
            }
        }
    }

    #[test]
    fn points_lie_evenly_wherever_one_begins() {
        for seed in [11, 223, 3301, 47_017] {
            for (first, n) in [(0u32, 16usize), (16, 16), (64, 64), (448, 64)] {
                let all: Vec<Vec2> = (first..first + n as u32).map(|i| point(i, seed)).collect();
                // One in each column, each row and each square.
                let side = (n as f32).sqrt() as usize;
                for f in [
                    &|p: &Vec2| (p.x * n as f32) as usize,
                    &|p: &Vec2| (p.y * n as f32) as usize,
                    &|p: &Vec2| (p.x * side as f32) as usize * side + (p.y * side as f32) as usize,
                ] as [&dyn Fn(&Vec2) -> usize; 3]
                {
                    let mut seen: Vec<usize> = all.iter().map(f).collect();
                    seen.sort_unstable();
                    seen.dedup();
                    assert_eq!(seen.len(), n, "{seed} from {first}");
                }
            }
        }
    }

    #[test]
    fn dice_cover_everything_evenly() {
        let all: Vec<Dice> = (0..64).map(Dice::of).collect();
        let mean = |f: fn(&Dice) -> f32| all.iter().map(f).sum::<f32>() / 64.0;
        for m in [mean(|d| d.pixel.x), mean(|d| d.lamp.y), mean(|d| d.sky.x), mean(|d| d.soak.y), mean(|d| d.turn)] {
            assert!((m - 0.5).abs() < 0.02, "{m}");
        }
        // Two of the numbers of a pass have nothing to do with each other.
        let together = all.iter().map(|d| (d.lamp.x - 0.5) * (d.soak.x - 0.5)).sum::<f32>() / 64.0;
        assert!(together.abs() < 0.03, "{together}");
    }
}
