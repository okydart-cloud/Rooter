//! What a pass of a rendered picture costs, with parts of the scene left out. `cost <file.rooter>`
use rooter_core::camera::View;
use rooter_core::{Command, Editor, file};
use rooter_render::{Frame, Renderer, Shading, Target, headless};
use serde_json::json;
use std::time::Instant;

fn main() {
    let path = std::env::args().nth(1).expect("a .rooter file");
    let (device, queue, name) = headless().unwrap();
    println!("{name}");
    let wait = || device.poll(wgpu::PollType::wait_indefinitely()).map(|_| ()).unwrap();
    let close = View { azimuth: 8.0, elevation: 1.0, distance: 9.5, target: [0.0, -1.1, 5.56].into(), fov: 24.0, ..Default::default() };
    let lights = ["Key softbox", "Fill softbox", "Rim light", "Rim light 2"];
    let ways: [(&str, Vec<&str>, [u32; 2]); 8] = [
        ("everything", vec![], [1500, 850]),
        ("everything, a quarter of the pixels", vec![], [750, 425]),
        ("no hair", vec!["Hair"], [1500, 850]),
        ("no hair, brows, lashes", vec!["Hair", "Brows", "Lashes"], [1500, 850]),
        ("one lamp", lights[1..].to_vec(), [1500, 850]),
        ("one lamp, no hair", [&lights[1..], &["Hair"]].concat(), [1500, 850]),
        ("only hair", vec!["Woman", "Eye right", "Eye left", "Brows", "Lashes", "Top", "Neckband"], [1500, 850]),
        ("only hair, a quarter of the pixels", vec!["Woman", "Eye right", "Eye left", "Brows", "Lashes", "Top", "Neckband"], [750, 425]),
    ];
    for (what, without, size) in ways {
        let mut e = Editor::new(file::open(std::path::Path::new(&path)).unwrap());
        if !without.is_empty() {
            e.run(&Command::from_json(&json!({"op": "delete", "objects": without})).unwrap()).unwrap();
        }
        let mut r = Renderer::new(&device, &queue);
        let mut target = Target::default();
        let f = Frame { view: close, size, shading: Shading::Rendered, overlays: false, grid: false, ..Default::default() };
        r.render(&mut e, &f, &mut target);
        r.refine(&mut target, 8);
        wait();
        let t = Instant::now();
        r.refine(&mut target, 32);
        wait();
        println!("{what:<40} {:>6.2} ms a pass", t.elapsed().as_secs_f64() * 1e3 / 32.0);
    }
}
