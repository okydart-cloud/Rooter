//! How long it takes to subdivide a mesh. `cargo run --release -p rooter-core --example fine -- file.obj`
use modifiers::subdiv::{Settings, UvSmooth, catmark, foreach::Layout, mesh::subdiv_to_mesh, topology_of_mesh};
use rooter_core::{Scene, io};
use std::time::Instant;

fn main() {
    let mut s = Scene::default();
    io::import(&mut s, std::path::Path::new(&std::env::args().nth(1).unwrap())).unwrap();
    let m = s.objects[0].mesh().unwrap().clone();
    println!("{} vertices, {} faces", m.verts_num(), m.faces_num());
    for levels in 1..=3usize {
        let set = Settings {
            is_simple: false, is_adaptive: true, level: 3, use_creases: true, sharp_corners: false,
            uv_smooth: UvSmooth::PreserveBoundaries,
        };
        let time = |what: &str, f: &mut dyn FnMut()| {
            let t = Instant::now();
            for _ in 0..5 { f(); }
            println!("  {what:<28} {:>8.2} ms", t.elapsed().as_secs_f64() * 200.0);
        };
        println!("levels {levels}");
        time("all", &mut || drop(subdiv_to_mesh(&m, &set, (1 << levels) + 1)));
        let t = topology_of_mesh(&m, &set);
        time("topology", &mut || drop(topology_of_mesh(&m, &set)));
        time("layout", &mut || drop(Layout::new(&t, (1 << levels) + 1)));
        time("surface", &mut || drop(catmark::surface(&t, &m.positions, levels, Some(3))));
    }
}
