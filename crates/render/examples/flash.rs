//! What a person sees while they turn the view or play, against how the same moment looks at rest.
//! `flash <file.rooter> <folder> [passes at once]`
use rooter_core::camera::View;
use rooter_core::{Editor, file};
use rooter_render::{Frame, PASSES, Renderer, Shading, Target, headless, png};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::path::PathBuf::from(&args[1]);
    let at_once = args.get(2).and_then(|a| a.parse().ok()).unwrap_or(1);
    let mut e = Editor::new(file::open(std::path::Path::new(&args[0])).expect("a .rooter file"));
    let (device, queue, name) = headless().unwrap();
    println!("{name}, {at_once} passes a picture");
    let mut r = Renderer::new(&device, &queue);
    let size = [1500, 850];
    let base = View { azimuth: 8.0, elevation: 1.0, distance: 9.5, target: [0.0, -1.1, 5.56].into(), fov: 24.0, ..Default::default() };
    let frame = |view: View| Frame { view, size, shading: Shading::Rendered, overlays: false, grid: false, ..Default::default() };
    // In the mean, and how many parts of a hundred differ by more than 24 of 255.
    let apart = |a: &[u8], b: &[u8]| {
        let all: Vec<f64> = a.iter().zip(b).map(|(x, y)| f64::from(x.abs_diff(*y))).collect();
        let much = all.iter().filter(|d| **d > 24.0).count() as f64 / all.len() as f64;
        (all.iter().sum::<f64>() / all.len() as f64 * 4.0 / 3.0, much * 400.0 / 3.0)
    };
    let save = |name: &str, p: &[u8]| std::fs::write(dir.join(format!("{name}.png")), png(p, size).unwrap()).unwrap();
    let wait = || device.poll(wgpu::PollType::wait_indefinitely()).map(|_| ()).unwrap();
    let (mut seen, mut other) = (Target::default(), Target::default());
    seen.at_once = at_once;
    e.go_to(0.0);
    let t = Instant::now();
    r.render(&mut e, &frame(base), &mut seen);
    wait();
    println!("the first picture: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    let first = r.read(&seen).unwrap();
    save("first", &first);
    let t = Instant::now();
    while r.refine(&mut seen, 8) {}
    wait();
    println!("{PASSES} passes: {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
    let rest = r.read(&seen).unwrap();
    save("rest", &rest);
    println!("the first picture against rest: {:.2?}", apart(&first, &rest));
    // How wrong each value was in the picture before: what changes about that is seen as a flicker.
    let mut wrong: Vec<i16> = Vec::new();
    let mut step = |e: &mut Editor, r: &mut Renderer, name: String, view: View| {
        let t = Instant::now();
        r.render(e, &frame(view), &mut seen);
        wait();
        let ms = t.elapsed().as_secs_f64() * 1e3;
        let p = r.read(&seen).unwrap();
        r.still(e, &frame(view), &mut other, PASSES);
        let q = r.read(&other).unwrap();
        let new: Vec<i16> = p.iter().zip(&q).map(|(x, y)| i16::from(*x) - i16::from(*y)).collect();
        let restless: f64 = wrong.iter().zip(&new).map(|(a, b)| f64::from((a - b).abs())).sum::<f64>() / new.len() as f64;
        wrong = new;
        println!("{name}: {ms:.1} ms, against rest {:.2?}, flicker {:.2}", apart(&p, &q), restless * 4.0 / 3.0);
        save(&name, &p);
        save(&format!("{name}-rest"), &q);
    };
    for i in 1..=12 {
        step(&mut e, &mut r, format!("turn{i:02}"), View { azimuth: 8.0 + 1.2 * i as f32, ..base });
    }
    let view = View { azimuth: 8.0 + 1.2 * 12.0, distance: 8.4, ..base };
    step(&mut e, &mut r, "zoom".into(), view);
    for i in 1..=14 {
        e.go_to(18.0 + i as f32);
        step(&mut e, &mut r, format!("play{i:02}"), view);
    }
}
