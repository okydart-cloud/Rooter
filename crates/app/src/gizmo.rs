//! Handles in the view: arrows to move, rings to turn, boxes to scale.

use crate::drag::{AXIS, Lock, Op};
use crate::theme;
use egui::{Color32, Painter, Pos2, Shape, Stroke, pos2};
use glam::{Vec2, Vec3};
use rooter_core::camera::View;

/// Points long.
const LENGTH: f32 = 82.0;
const REACH: f32 = 9.0;

pub struct Handle {
    pub op: Op,
    pub lock: Lock,
    color: Color32,
    /// On the screen, from the top left of the view.
    line: Vec<Vec2>,
    end: End,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    None,
    Arrow,
    Box,
    /// The line is the border of a filled patch.
    Patch,
}

fn to_segment(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// The handles of a tool around a point.
#[must_use]
pub fn handles(op: Op, view: &View, size: Vec2, pivot: Vec3) -> Vec<Handle> {
    let mut out = Vec::new();
    let Some(center) = view.project(pivot, size) else { return out };
    let s = view.pixel_size(pivot, size.y) * LENGTH;
    let screen = |p: Vec3| view.project(p, size);
    let ring = |a: Vec3, b: Vec3, r: f32, front: bool| -> Vec<Vec2> {
        let mut points: Vec<(Vec2, bool)> = (0..=64)
            .filter_map(|i| {
                let t = i as f32 / 64.0 * std::f32::consts::TAU;
                let d = a * t.cos() + b * t.sin();
                Some((screen(pivot + d * r)?, !front || d.dot(view.forward()) < 0.02))
            })
            .collect();
        // Only the near half; it starts where the far half ends.
        if front && let Some(i) = points.iter().position(|p| !p.1) {
            points.rotate_left(i);
        }
        points.into_iter().filter(|p| p.1).map(|p| p.0).collect()
    };
    match op {
        Op::Rotate => {
            for i in 0..3 {
                let line = ring(AXIS[(i + 1) % 3], AXIS[(i + 2) % 3], s, true);
                out.push(Handle { op, lock: Lock::Axis(i), color: theme::AXES[i], line, end: End::None });
            }
            let line = ring(view.right(), view.up(), s * 1.18, false);
            out.push(Handle { op, lock: Lock::Free, color: Color32::from_gray(200), line, end: End::None });
        }
        Op::Move | Op::Scale => {
            let end = if op == Op::Move { End::Arrow } else { End::Box };
            for i in 0..3 {
                let Some(tip) = screen(pivot + AXIS[i] * s) else { continue };
                // An axis that points at the viewer can't be dragged along.
                if tip.distance(center) > LENGTH * 0.18 {
                    let line = vec![center + (tip - center).normalize_or_zero() * 11.0, tip];
                    out.push(Handle { op, lock: Lock::Axis(i), color: theme::AXES[i], line, end });
                }
            }
            for i in 0..3 {
                if AXIS[i].dot(view.forward()).abs() < 0.25 {
                    continue;
                }
                let (a, b) = (AXIS[(i + 1) % 3] * s, AXIS[(i + 2) % 3] * s);
                let line: Vec<Vec2> = [(0.3, 0.3), (0.5, 0.3), (0.5, 0.5), (0.3, 0.5)]
                    .iter()
                    .filter_map(|&(x, y)| screen(pivot + a * x + b * y))
                    .collect();
                if line.len() == 4 {
                    out.push(Handle { op, lock: Lock::Plane(i), color: theme::AXES[i], line, end: End::Patch });
                }
            }
            let line = ring(view.right(), view.up(), s * 0.1, false);
            out.push(Handle { op, lock: Lock::Free, color: Color32::from_gray(230), line, end: End::None });
        }
        _ => {}
    }
    out
}

impl Handle {
    fn distance(&self, p: Vec2) -> f32 {
        if self.end == End::Patch {
            let c = self.line.iter().sum::<Vec2>() / self.line.len() as f32;
            let r = self.line.iter().map(|q| q.distance(c)).fold(0.0, f32::max);
            return (p.distance(c) - r * 0.8).max(0.0);
        }
        let mut d = self.line.windows(2).map(|l| to_segment(p, l[0], l[1])).fold(f32::MAX, f32::min);
        if self.lock == Lock::Free && self.op != Op::Rotate {
            // The middle is a disc and not a ring.
            let c = self.line.iter().sum::<Vec2>() / self.line.len().max(1) as f32;
            d = (p.distance(c) - 8.0).max(0.0);
        }
        d
    }
}

/// The handle under the mouse.
#[must_use]
pub fn hit(list: &[Handle], at: Vec2) -> Option<usize> {
    let near = list.iter().enumerate().map(|(i, h)| (i, h.distance(at))).filter(|(_, d)| *d < REACH);
    near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
}

pub fn draw(p: &Painter, origin: Pos2, list: &[Handle], hot: Option<usize>) {
    let at = |v: Vec2| pos2(origin.x + v.x, origin.y + v.y);
    for (i, h) in list.iter().enumerate() {
        let color = if hot == Some(i) { Color32::from_rgb(255, 232, 140) } else { h.color };
        let stroke = Stroke::new(if hot == Some(i) { 3.2 } else { 2.3 }, color);
        let line: Vec<Pos2> = h.line.iter().map(|&v| at(v)).collect();
        if h.end == End::Patch {
            p.add(Shape::convex_polygon(line, color.gamma_multiply(0.45), Stroke::new(1.0, color)));
            continue;
        }
        p.add(Shape::line(line, stroke));
        let [.., a, b] = h.line.as_slice() else { continue };
        let dir = (*b - *a).normalize_or_zero();
        let side = Vec2::new(-dir.y, dir.x);
        match h.end {
            End::Arrow => {
                let tip = [*b + dir * 12.0, *b + side * 5.0, *b - side * 5.0].map(at);
                p.add(Shape::convex_polygon(tip.to_vec(), color, Stroke::NONE));
            }
            End::Box => {
                let c = *b + dir * 4.0;
                let q = [dir + side, dir - side, -dir - side, -dir + side].map(|d| at(c + d * 5.0));
                p.add(Shape::convex_polygon(q.to_vec(), color, Stroke::NONE));
            }
            End::None | End::Patch => {}
        }
    }
}
