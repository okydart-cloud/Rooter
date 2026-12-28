//! Icons as lines on a grid of 24 by 24, so they are sharp at every size and need no files.
//!
//! `M x y` starts a line, `L x y` goes on, `Z` closes it, `O x y r` is a ring, `D x y r` a dot and
//! `A x y r from to` an arc in degrees, clockwise from the right.

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, vec2};

pub const SELECT: &str = "M6 3 L6 18 L10 14.5 L12.8 20.5 L15.4 19.3 L12.6 13.5 L18 13.5 Z";
pub const MOVE: &str = "M12 3 L12 21 M3 12 L21 12 M9.5 5.5 L12 3 L14.5 5.5 M9.5 18.5 L12 21 L14.5 18.5 M5.5 9.5 L3 12 L5.5 14.5 M18.5 9.5 L21 12 L18.5 14.5";
pub const ROTATE: &str = "A 12 12 8 -60 220 M16 1.8 L16 5.1 L12.4 6 M4.4 10.5 L5.9 6.9 L9 8.6";
pub const SCALE: &str = "M4 12 L4 20 L12 20 L12 12 Z M4 8 L4 4 L20 4 L20 20 L16 20 M12 12 L17 7 M13.4 7 L17 7 L17 10.6";
pub const EXTRUDE: &str = "M4 15 L4 21 L20 21 L20 15 Z M12 12 L12 3 M8.5 6.5 L12 3 L15.5 6.5";
pub const INSET: &str = "M3.5 3.5 L20.5 3.5 L20.5 20.5 L3.5 20.5 Z M8.5 8.5 L15.5 8.5 L15.5 15.5 L8.5 15.5 Z M3.5 3.5 L8.5 8.5 M20.5 3.5 L15.5 8.5 M20.5 20.5 L15.5 15.5 M3.5 20.5 L8.5 15.5";
pub const BEVEL: &str = "M4 21 L4 12 L6.5 7 L12 4 L21 4 L21 21 Z M4 12 L12 12 L12 4 M6.5 7 L12 12";
pub const LOOP: &str = "M4 4 L20 4 L20 20 L4 20 Z M12 1.5 L12 5.5 M12 8 L12 11 M12 13 L12 16 M12 18.5 L12 22.5";
pub const CUBE: &str = "M12 3 L20 7.5 L20 16.5 L12 21 L4 16.5 L4 7.5 Z M4 7.5 L12 12 L20 7.5 M12 12 L12 21";
pub const SPHERE: &str = "O 12 12 9 M3 12 L5.5 14 L9 15.1 L12 15.4 L15 15.1 L18.5 14 L21 12 M12 3 L9.4 6 L8.5 12 L9.4 18 L12 21";
pub const CYLINDER: &str = "M5 6 L7 4.4 L12 3.6 L17 4.4 L19 6 L17 7.6 L12 8.4 L7 7.6 Z M5 6 L5 18 L7 19.6 L12 20.4 L17 19.6 L19 18 L19 6";
pub const CONE: &str = "M12 3 L20 18 L17 19.7 L12 20.5 L7 19.7 L4 18 Z M4 18 L7 16.4 L12 15.7 L17 16.4 L20 18";
pub const PLANE: &str = "M9 7 L22 7 L15 17 L2 17 Z";
pub const TORUS: &str = "O 12 12 9 O 12 12 3.6";
pub const LIGHT: &str = "A 12 10 6 150 390 M7 13.2 L9.3 16.6 L14.7 16.6 L17 13.2 M9.5 19 L14.5 19 M10.7 21.4 L13.3 21.4";
pub const CAMERA: &str = "M3 7 L15 7 L15 18 L3 18 Z M15 11 L21 7.5 L21 17.5 L15 14";
pub const EMPTY: &str = "M12 3 L12 21 M3 12 L21 12 M6 6 L18 18";
pub const EYE: &str = "M2.5 12 L6 8 L12 5.8 L18 8 L21.5 12 L18 16 L12 18.2 L6 16 Z D 12 12 3";
pub const EYE_OFF: &str = "M3 13 L7 15.6 L12 16.6 L17 15.6 L21 13 M6 15.4 L4.4 17.8 M12 16.6 L12 19.6 M18 15.4 L19.6 17.8";
pub const VERTEX: &str = "M5 5 L19 5 L19 19 L5 19 Z D 5 5 2.8 D 19 5 2.8 D 19 19 2.8 D 5 19 2.8";
pub const EDGE: &str = "M19 5 L19 19 M5 19 L19 19 M5 5 L19 5 M4.4 5 L4.4 19 M5.6 5 L5.6 19 M5 5 L5 19";
pub const FACE: &str = "F M4 4 L20 4 L20 20 L4 20 Z";
pub const SOLID: &str = "F M12 3 L20 7.5 L20 16.5 L12 21 L4 16.5 L4 7.5 Z";
pub const RENDERED: &str = "O 12 12 9 F M12 3 L16.5 4.2 L19.8 7.5 L21 12 L19.8 16.5 L16.5 19.8 L12 21 Z";
pub const PATHTRACE: &str = "O 12 12 5 M12 2 L12 5 M12 19 L12 22 M2 12 L5 12 M19 12 L22 12 M5 5 L7.2 7.2 M16.8 16.8 L19 19 M19 5 L16.8 7.2 M7.2 16.8 L5 19";
pub const WIRE: &str = "O 12 12 9 M3 12 L21 12 M12 3 L12 21 M12 3 L7.5 7 L6.5 12 L7.5 17 L12 21 L16.5 17 L17.5 12 L16.5 7 Z";
pub const SCULPT: &str = "M18 4 L20 6 L11 15 L8 16 L9 13 Z M5 19 L8 16 M4 20 L6 20 L8 18";
pub const BONE: &str = "D 6 18 2.4 D 18 6 2.4 M8 16 L10 10 L16 8 L14 14 Z";
pub const CURVE: &str = "M4 18 L7 10 L13 14 L20 6 D 4 18 1.8 D 20 6 1.8";
pub const CROSS: &str = "M6 6 L18 18 M18 6 L6 18";
pub const UP: &str = "M6 15 L12 9 L18 15";
pub const DOWN: &str = "M6 9 L12 15 L18 9";
pub const CHECK: &str = "M5 12.5 L10 17.5 L19 7";
pub const PLAY: &str = "F M7 4 L20 12 L7 20 Z";
pub const PAUSE: &str = "F M6 4.5 L10 4.5 L10 19.5 L6 19.5 Z F M14 4.5 L18 4.5 L18 19.5 L14 19.5 Z";
pub const TO_START: &str = "M6 5 L6 19 F M19 5 L9 12 L19 19 Z";
pub const KEY_BEFORE: &str = "M10 7 L4 12 L10 17 F M17 7 L21.5 12 L17 17 L12.5 12 Z";
pub const KEY_AFTER: &str = "M14 7 L20 12 L14 17 F M7 7 L11.5 12 L7 17 L2.5 12 Z";
pub const PLUS: &str = "M12 5 L12 19 M5 12 L19 12";

pub fn paint(p: &Painter, rect: Rect, icon: &str, color: Color32) {
    let k = rect.width().min(rect.height()) / 24.0;
    let origin = rect.center() - vec2(12.0, 12.0) * k;
    let at = |x: f32, y: f32| origin + vec2(x, y) * k;
    let stroke = Stroke::new((1.6 * k).max(1.15), color);
    let mut line: Vec<Pos2> = Vec::new();
    let mut filled = false;
    let flush = |line: &mut Vec<Pos2>, closed: bool, filled: bool| {
        let points = std::mem::take(line);
        if points.len() > 1 {
            p.add(match (closed, filled) {
                (true, true) => Shape::convex_polygon(points, color, Stroke::NONE),
                (true, false) => Shape::closed_line(points, stroke),
                _ => Shape::line(points, stroke),
            });
        }
    };
    let mut words = icon.split_whitespace();
    while let Some(w) = words.next() {
        // "M12" and "M 12" are the same.
        let (op, first) = w.split_at(1);
        let mut first = (!first.is_empty()).then_some(first);
        let mut num = || first.take().or_else(|| words.next()).and_then(|n| n.parse::<f32>().ok()).unwrap_or_default();
        match op {
            "F" => filled = true,
            "M" => {
                let q = at(num(), num());
                flush(&mut line, false, false);
                line.push(q);
            }
            "L" => line.push(at(num(), num())),
            "Z" => flush(&mut line, true, std::mem::take(&mut filled)),
            "O" => {
                let (c, r) = (at(num(), num()), num() * k);
                p.circle_stroke(c, r, stroke);
            }
            "D" => {
                let (c, r) = (at(num(), num()), num() * k);
                p.circle_filled(c, r, color);
            }
            "A" => {
                let (c, r, a, b) = (at(num(), num()), num() * k, num(), num());
                let n = 24;
                let arc = (0..=n)
                    .map(|i| {
                        let t = (a + (b - a) * i as f32 / n as f32).to_radians();
                        c + vec2(t.cos(), t.sin()) * r
                    })
                    .collect();
                p.add(Shape::line(arc, stroke));
            }
            _ => {}
        }
    }
    flush(&mut line, false, false);
}
