//! Draws a small scene in every way into a folder, and times it. `shots <folder>`
use rooter_core::camera::View;
use rooter_core::{Command, Editor, Scene};
use rooter_render::{Frame, Renderer, Shading, Target, headless, png};
use serde_json::json;
use std::time::Instant;

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("a folder"));
    let (device, queue, name) = headless().unwrap();
    println!("{name}");
    let t = Instant::now();
    let mut r = Renderer::new(&device, &queue);
    println!("pipelines: {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
    let mut e = Editor::new(Scene::starter());
    for c in [
        json!({"op": "material", "name": "Red", "color": "#c03a2b", "roughness": 0.35, "objects": ["Cube"]}),
        json!({"op": "add_modifier", "object": "Cube", "type": "bevel", "settings": {"width": 0.15, "segments": 4}}),
        json!({"op": "material", "name": "Gold", "color": "#e0a030", "metallic": 1, "roughness": 0.22}),
        json!({"op": "add", "shape": "uv_sphere", "name": "Ball", "location": [-2.6, 0, 0], "smooth": true, "material": "Gold"}),
        json!({"op": "add", "shape": "monkey", "name": "Monkey", "location": [2.8, 0, 0], "smooth": true}),
        json!({"op": "add_modifier", "object": "Monkey", "type": "subdivision", "settings": {"levels": 2}}),
        json!({"op": "add", "shape": "plane", "name": "Floor", "size": 14, "location": [0, 0, -1]}),
        json!({"op": "select", "objects": ["Cube", "Monkey"]}),
    ] {
        e.run(&Command::from_json(&c).unwrap()).unwrap();
    }
    let mut target = Target::default();
    let mut shot = |e: &mut Editor, name: &str, f: &Frame| {
        let t = Instant::now();
        r.render(e, f, &mut target);
        if f.size[0] < 1200 {
            while r.refine(&mut target, 16) {}
        }
        let p = r.read(&target).unwrap();
        println!("{name}: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
        std::fs::write(dir.join(format!("{name}.png")), png(&p, f.size).unwrap()).unwrap();
    };
    let base = Frame { size: [960, 600], ..Default::default() };
    shot(&mut e, "solid", &base);
    shot(&mut e, "rendered", &Frame { shading: Shading::Rendered, overlays: false, grid: false, ..base.clone() });
    let sun = json!({"op": "add_light", "kind": "sun", "name": "Sun", "rotation": [40, 20, 0], "power": 4});
    e.run(&Command::from_json(&sun).unwrap()).unwrap();
    shot(&mut e, "sun", &Frame { shading: Shading::Rendered, overlays: false, grid: false, ..base.clone() });
    e.undo();
    shot(&mut e, "wire", &Frame { shading: Shading::Wire, ..base.clone() });
    let hair: Vec<Vec<[f32; 3]>> = (0..4000)
        .map(|i| {
            let (u, v) = (i as f32 * 0.618_034 % 1.0, (i as f32 + 0.5) / 4000.0);
            let (s, c) = (u * std::f32::consts::TAU).sin_cos();
            let r = (v * 0.95).sqrt();
            let root = [r * c, r * s, (1.0 - r * r).sqrt()];
            (0..12).map(|k| { let t = k as f32 / 11.0; [root[0] * (1.0 + 0.35 * t), root[1] * (1.0 + 0.35 * t), root[2] + 0.5 * t - 1.3 * t * t] }).collect()
        })
        .collect();
    for c in [
        json!({"op": "delete", "objects": ["Cube", "Light"]}),
        json!({"op": "material", "name": "Skin", "color": "#d9a184", "roughness": 0.45, "subsurface": 1, "subsurface_radius": 0.08, "bump": 0.4, "bump_size": [0.02, 0.02, 0.02], "objects": ["Monkey"]}),
        json!({"op": "paint", "object": "Monkey", "color": "#b03040", "strength": 0.9, "points": [[2.8, -0.8, -0.3]], "radius": 0.35}),
        json!({"op": "material", "name": "Hair", "color": "#4a2a16", "roughness": 0.35, "hair": true}),
        json!({"op": "add_strands", "name": "Hair", "paths": hair, "radius": 0.006, "tip": 0.001, "material": "Hair"}),
        json!({"op": "select_none"}),
        json!({"op": "add_light", "kind": "area", "location": [-2.5, -4, 4], "look_at": [0, 0, 0], "size": 2.5, "power": 400}),
        json!({"op": "add_light", "kind": "area", "location": [3, 4, 3], "look_at": [0, 0, 0], "size": 1.5, "power": 500, "color": "#bcd4ff"}),
    ] {
        e.run(&Command::from_json(&c).unwrap()).unwrap_or_else(|x| panic!("{x}"));
    }
    let low = View { elevation: 12.0, azimuth: 20.0, distance: 9.0, ..Default::default() };
    shot(&mut e, "soft", &Frame { view: low, shading: Shading::Rendered, overlays: false, grid: false, ..base.clone() });
    shot(&mut e, "soft-solid", &Frame { view: low, ..base.clone() });
    for _ in 0..8 { e.undo(); }
    let front = View { azimuth: 0.0, elevation: 0.0, ortho: true, ..Default::default() };
    shot(&mut e, "front", &Frame { view: front, wires: true, ..base.clone() });
    for c in [
        json!({"op": "delete", "objects": ["Floor", "Ball"]}),
        json!({"op": "select", "objects": ["Monkey"]}),
        json!({"op": "remove_modifier", "object": "Monkey", "index": 0}),
        json!({"op": "set_mode", "mode": "edit"}),
        json!({"op": "select_elements", "on": {"inside": {"min": [2.8, -2, -2], "max": [5, 2, 2]}}}),
    ] {
        e.run(&Command::from_json(&c).unwrap()).unwrap_or_else(|x| panic!("{c}: {x}"));
    }
    let near =
        View { target: glam::Vec3::new(2.8, 0.0, 0.0), distance: 5.0, azimuth: 15.0, elevation: 10.0, ..Default::default() };
    shot(&mut e, "edit", &Frame { view: near, ..base.clone() });
    // A million triangles.
    let mut e = Editor::new(Scene::default());
    let c = json!({"op": "add", "shape": "uv_sphere", "segments": 1000, "rings": 500, "smooth": true});
    e.run(&Command::from_json(&c).unwrap()).unwrap();
    let f = Frame { size: [1920, 1080], shading: Shading::Rendered, ..Default::default() };
    shot(&mut e, "million-first", &f);
    let t = Instant::now();
    for i in 0..60 {
        let view = View { azimuth: i as f32, ..Default::default() };
        r.render(&mut e, &Frame { view, ..f.clone() }, &mut target);
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    }
    println!("1M triangles, 1920x1080, rendered: {:.2} ms a frame", t.elapsed().as_secs_f64() * 1e3 / 60.0);
}
