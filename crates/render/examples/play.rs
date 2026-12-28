//! How long the frames of an animation take. `play <file.rooter> [passes] [width] [height]`, with 0
//! passes for the quick picture.
use rooter_core::camera::View;
use rooter_core::{Editor, file};
use rooter_render::{Frame, Renderer, Shading, Target, headless};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |i: usize, or: u32| args.get(i).and_then(|a| a.parse().ok()).unwrap_or(or);
    let (passes, size) = (number(1, 0), [number(2, 1500), number(3, 850)]);
    let scene = file::open(std::path::Path::new(&args[0])).expect("a .rooter file");
    let (device, queue, name) = headless().unwrap();
    println!("{name}, {size:?}, {passes} passes");
    let mut r = Renderer::new(&device, &queue);
    let mut e = Editor::new(scene);
    let view = View { azimuth: 8.0, elevation: 1.0, distance: 9.5, target: [0.0, -1.1, 5.56].into(), fov: 24.0, ..Default::default() };
    let f = Frame { view, size, shading: Shading::Rendered, overlays: false, grid: false, ..Default::default() };
    let mut target = Target::default();
    let wait = || device.poll(wgpu::PollType::wait_indefinitely()).map(|_| ()).unwrap();
    let mut times = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for i in 0..90 {
        let t = Instant::now();
        e.go_to(20.0 + i as f32);
        let ids: Vec<u32> = e.scene().objects.iter().map(|o| o.id).collect();
        ids.iter().for_each(|&id| {
            e.evaluated(id);
        });
        times[0].push(t.elapsed().as_secs_f64() * 1e3);
        let t = Instant::now();
        r.render(&mut e, &f, &mut target);
        times[1].push(t.elapsed().as_secs_f64() * 1e3);
        let t = Instant::now();
        wait();
        times[2].push(t.elapsed().as_secs_f64() * 1e3);
        let t = Instant::now();
        if passes > 0 {
            r.refine(&mut target, passes);
            wait();
        }
        times[3].push(t.elapsed().as_secs_f64() * 1e3);
    }
    for (what, list) in ["meshes", "to the card and commands", "waiting for the card", "more passes"].iter().zip(&mut times) {
        list.sort_by(f64::total_cmp);
        println!("{what:<26} middle {:>6.2} ms, slowest tenth {:>6.2} ms", list[45], list[81]);
    }
}
