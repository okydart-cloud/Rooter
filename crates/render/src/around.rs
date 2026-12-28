//! What is around a scene: the light that comes from there, and what shiny things mirror of it.

use glam::{Vec2, Vec3};
use rayon::prelude::*;
use rooter_core::texture::HdriData;
use std::f32::consts::{PI, TAU};

/// The sides of the picture in which directions are chosen.
const WIDE: usize = 128;
const HIGH: usize = 64;
/// Of the light that comes together for each way a surface can face.
const EVEN: [usize; 2] = [64, 32];
/// Of the sharpest picture for mirrors; each level has half of it.
const SHARP: [usize; 2] = [512, 256];
const LEVELS: usize = 8;

/// A picture of all directions: around Z from left to right, from the top down.
pub struct Sphere {
    pub size: [usize; 2],
    pub light: Vec<Vec3>,
}

/// The direction of a place on such a picture, both numbers from 0 to 1. The middle is +X, as in Blender.
#[must_use]
pub fn direction(u: f32, v: f32) -> Vec3 {
    let (s, c) = ((0.5 - u) * TAU).sin_cos();
    let (r, z) = (v * PI).sin_cos();
    Vec3::new(r * c, r * s, z)
}

impl Sphere {
    fn of(size: [usize; 2], f: impl Fn(Vec3) -> Vec3 + Sync) -> Self {
        let [w, h] = size;
        let light = (0..w * h)
            .into_par_iter()
            .with_min_len(256)
            .map(|i| f(direction(((i % w) as f32 + 0.5) / w as f32, ((i / w) as f32 + 0.5) / h as f32)))
            .collect();
        Self { size, light }
    }

    /// How much of all directions a pixel of a row covers.
    fn angle(&self, row: usize) -> f32 {
        let [w, h] = self.size;
        let edge = |y: usize| (y as f32 / h as f32 * PI).cos();
        TAU / w as f32 * (edge(row) - edge(row + 1))
    }
}

/// Bright, blurred by `blur`: a ceiling, two softboxes and a grey floor.
fn studio(d: Vec3, blur: f32) -> Vec3 {
    let step = |a: f32, b: f32, x: f32| {
        let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let up = d.z * 0.5 + 0.5;
    let sky = step(0.15 - blur * 0.3, 0.75 + blur * 0.3, up);
    let edge = 0.04 + blur * 0.55;
    let one = step(0.86 - edge, 0.86 + edge, d.dot(Vec3::new(-0.55, -0.55, 0.65).normalize()));
    let two = step(0.92 - edge, 0.92 + edge, d.dot(Vec3::new(0.85, -0.25, 0.35).normalize()));
    let mix = |a: f32, b: f32| a + (b - a) * blur;
    Vec3::new(0.20, 0.19, 0.18).lerp(Vec3::new(0.62, 0.68, 0.78), sky)
        + Vec3::new(1.0, 0.97, 0.92) * one * mix(3.2, 0.8)
        + Vec3::new(0.75, 0.85, 1.0) * two * mix(2.2, 0.5)
}

pub fn brightness(c: Vec3) -> f32 {
    c.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}

/// Chooses directions, the brighter the more often.
pub struct Pick {
    from: Sphere,
    /// How likely each row is, added up; and in each row each pixel.
    rows: Vec<f32>,
    pixels: Vec<f32>,
}

impl Pick {
    #[must_use]
    pub fn new(from: Sphere) -> Self {
        let [w, h] = from.size;
        let mean = from.light.iter().map(|c| brightness(*c)).sum::<f32>() / (w * h) as f32;
        let (mut rows, mut pixels) = (Vec::with_capacity(h), Vec::with_capacity(w * h));
        let mut all = 0.0;
        for y in 0..h {
            let mut sum = 0.0;
            for c in &from.light[y * w..(y + 1) * w] {
                // Dark parts get a little too, or what they lack in number would weigh too much.
                sum += brightness(*c) + mean * 0.1 + 1e-9;
                pixels.push(sum);
            }
            pixels[y * w..].iter_mut().for_each(|p| *p /= sum);
            all += sum * from.angle(y);
            rows.push(all);
        }
        rows.iter_mut().for_each(|r| *r /= all);
        Self { from, rows, pixels }
    }

    /// The direction that belongs to two numbers from 0 to 1, and its light over how likely it is.
    #[must_use]
    pub fn at(&self, u: Vec2) -> (Vec3, Vec3) {
        let [w, h] = self.from.size;
        let find = |sums: &[f32], x: f32| {
            let i = sums.partition_point(|s| *s <= x).min(sums.len() - 1);
            let before = if i == 0 { 0.0 } else { sums[i - 1] };
            let part = (sums[i] - before).max(1e-12);
            (i, ((x - before) / part).clamp(0.0, 0.999_99), part)
        };
        let (y, fy, row) = find(&self.rows, u.x);
        let (x, fx, pixel) = find(&self.pixels[y * w..(y + 1) * w], u.y);
        let likely = row * pixel / self.from.angle(y);
        // Every part of the pixel as likely as every other of the same angle.
        let edge = |y: usize| (y as f32 / h as f32 * PI).cos();
        let z = edge(y) + (edge(y + 1) - edge(y)) * fy;
        let r = (1.0 - z * z).max(0.0).sqrt();
        let (s, c) = ((0.5 - (x as f32 + fx) / w as f32) * TAU).sin_cos();
        (Vec3::new(r * c, r * s, z), self.from.light[y * w + x] / likely)
    }
}

/// The light on a surface for each way it can face, as a white one would send it back.
#[must_use]
pub fn even(from: &Sphere) -> Sphere {
    let w = from.size[0];
    let all: Vec<(Vec3, Vec3)> = from
        .light
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let d = direction(((i % w) as f32 + 0.5) / w as f32, ((i / w) as f32 + 0.5) / from.size[1] as f32);
            (d, *l * from.angle(i / w) / PI)
        })
        .collect();
    Sphere::of(EVEN, |n| all.iter().map(|(d, l)| *l * n.dot(*d).max(0.0)).sum())
}

/// All that is needed of the surroundings.
pub struct Around {
    pub pick: Pick,
    pub even: Sphere,
    /// The sharpest first.
    pub levels: Vec<Sphere>,
}

impl Around {
    /// What there is when nobody chose anything else.
    #[must_use]
    pub fn studio() -> Self {
        let soft = Sphere::of([WIDE, HIGH], |d| studio(d, 1.0));
        let levels = (0..LEVELS)
            .map(|i| Sphere::of(SHARP.map(|x| x >> i), |d| studio(d, i as f32 / (LEVELS - 1) as f32)))
            .collect();
        Self { even: even(&soft), pick: Pick::new(soft), levels }
    }

    /// Builds a full prefiltered IBL mip pyramid, diffuse irradiance map, and importance-sampling table
    /// from an equirectangular linear-RGB HDRI.
    #[must_use]
    pub fn from_hdri(hdri: &HdriData) -> Self {
        let sample = |u: f32, v: f32| -> Vec3 {
            let sw = hdri.width as f32;
            let sh = hdri.height as f32;
            let fx = u.rem_euclid(1.0) * sw - 0.5;
            let fy = (v.clamp(0.0, 1.0) * sh - 0.5).clamp(0.0, sh - 1.0);
            let x0 = (fx.floor() as i32).rem_euclid(hdri.width as i32) as u32;
            let x1 = (x0 + 1) % hdri.width;
            let y0 = fy.floor().max(0.0) as u32;
            let y1 = (y0 + 1).min(hdri.height - 1);
            let tx = fx - fx.floor();
            let ty = fy - y0 as f32;
            let at = |x: u32, y: u32| Vec3::from_array(hdri.rgb[(y * hdri.width + x) as usize]);
            let top = at(x0, y0).lerp(at(x1, y0), tx);
            let bot = at(x0, y1).lerp(at(x1, y1), tx);
            top.lerp(bot, ty)
        };

        // Level 0: crisp full-detail HDRI resampled to SHARP ([512, 256]).
        let [w0, h0] = SHARP;
        let base_light: Vec<Vec3> = (0..w0 * h0)
            .into_par_iter()
            .map(|i| {
                let u = ((i % w0) as f32 + 0.5) / w0 as f32;
                let v = ((i / w0) as f32 + 0.5) / h0 as f32;
                // Clamp fireflies slightly so mirror reflections stay noise-free.
                sample(u, v).min(Vec3::splat(80.0))
            })
            .collect();
        let mut levels = Vec::with_capacity(LEVELS);
        levels.push(Sphere { size: SHARP, light: base_light });

        // Build progressively blurred rough-reflection mip levels via weighted downsample + separable smoothing.
        for lvl in 1..LEVELS {
            let prev = &levels[lvl - 1];
            let [pw, ph] = prev.size;
            let [nw, nh] = [pw >> 1, ph >> 1];
            let mut next = vec![Vec3::ZERO; nw * nh];
            for y in 0..nh {
                for x in 0..nw {
                    let mut sum = Vec3::ZERO;
                    let mut wsum = 0.0f32;
                    for dy in -1i32..=2 {
                        let sy = (y as i32 * 2 + dy).clamp(0, ph as i32 - 1) as usize;
                        let wy = if dy == 0 || dy == 1 { 2.0 } else { 1.0 };
                        for dx in -1i32..=2 {
                            let sx = (x as i32 * 2 + dx).rem_euclid(pw as i32) as usize;
                            let wx = if dx == 0 || dx == 1 { 2.0 } else { 1.0 };
                            let w = wx * wy;
                            sum += prev.light[sy * pw + sx] * w;
                            wsum += w;
                        }
                    }
                    next[y * nw + x] = sum / wsum;
                }
            }
            // Extra smoothing passes for rougher mip levels to approximate wide GGX specular lobes.
            for _ in 0..lvl.min(4) {
                let src = next.clone();
                for y in 0..nh {
                    let ym = y.saturating_sub(1);
                    let yp = (y + 1).min(nh - 1);
                    for x in 0..nw {
                        let xm = (x + nw - 1) % nw;
                        let xp = (x + 1) % nw;
                        next[y * nw + x] = (src[y * nw + x] * 4.0
                            + src[y * nw + xm]
                            + src[y * nw + xp]
                            + src[ym * nw + x]
                            + src[yp * nw + x])
                            / 8.0;
                    }
                }
            }
            levels.push(Sphere { size: [nw, nh], light: next });
        }

        // Importance-sampling & irradiance source sphere (`[128, 64]` = level 2).
        let soft = Sphere { size: [WIDE, HIGH], light: levels[2].light.clone() };
        Self { even: even(&soft), pick: Pick::new(soft), levels }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choosing_directions_adds_up_to_all_the_light() {
        let a = Around::studio();
        let n = 4096;
        for facing in [Vec3::Z, Vec3::NEG_Z, Vec3::new(-0.6, -0.6, 0.5).normalize(), Vec3::X] {
            let mut sum = Vec3::ZERO;
            for i in 0..n {
                let u = Vec2::new((i as f32 + 0.5) / n as f32, (i as f32 * 0.618_034).fract());
                let (d, w) = a.pick.at(u);
                assert!((d.length() - 1.0).abs() < 1e-4);
                sum += w * d.dot(facing).max(0.0) / PI;
            }
            let [w, h] = a.even.size;
            let u = 0.5 - facing.y.atan2(facing.x) / TAU;
            let v = facing.z.clamp(-1.0, 1.0).acos() / PI;
            let at = |x: f32, n: usize| ((x * n as f32) as usize).min(n - 1);
            let want = a.even.light[at(v, h) * w + at(u, w)];
            let got = sum / n as f32;
            assert!((got - want).length() < 0.05 * want.length(), "{facing}: {got} for {want}");
        }
    }

    #[test]
    fn directions_and_places_agree() {
        for (u, v, d) in [(0.5, 0.5, Vec3::X), (0.25, 0.5, Vec3::Y), (0.75, 0.5, Vec3::NEG_Y), (0.3, 0.0, Vec3::Z)] {
            assert!((direction(u, v) - d).length() < 1e-5, "{u} {v} {}", direction(u, v));
        }
    }
}
