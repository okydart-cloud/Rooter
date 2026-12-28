//! How long common work takes on a large mesh. `cargo run --release -p rooter-core --example bench`
use rooter_core::{Command, Editor, Scene, draw, file};
use serde_json::{Value, json};
use std::time::Instant;

fn main() {
    let mut e = Editor::new(Scene::default());
    let time = |what: &str, f: &mut dyn FnMut()| {
        let t = Instant::now();
        f();
        println!("{what:<44} {:>8.1} ms", t.elapsed().as_secs_f64() * 1e3);
    };
    let run = |e: &mut Editor, v: Value| {
        let c = Command::from_json(&v).unwrap();
        let t = Instant::now();
        e.run(&c).unwrap_or_else(|x| panic!("{v}: {x}"));
        println!("{:<44} {:>8.1} ms", v.to_string().chars().take(44).collect::<String>(), t.elapsed().as_secs_f64() * 1e3);
    };
    run(&mut e, json!({"op": "add", "shape": "grid", "name": "G", "segments": 317, "size": 10}));
    let id = e.scene().by_name("G").unwrap().id;
    println!("faces: {}", e.scene().by_name("G").unwrap().mesh().unwrap().faces_num());
    let half = json!({"inside": {"min": [-3, -3, -1], "max": [3, 3, 1]}, "facing": "top"});
    run(&mut e, json!({"op": "select_elements", "on": half}));
    run(&mut e, json!({"op": "move_elements", "translate": [0, 0, 1]}));
    run(&mut e, json!({"op": "extrude", "distance": 0.5}));
    run(&mut e, json!({"op": "inset", "thickness": 0.01}));
    run(&mut e, json!({"op": "delete_elements"}));
    run(&mut e, json!({"op": "smooth_vertices", "on": {"all": true, "faces": [0]}}));
    let m = e.evaluated(id).unwrap().mesh.clone();
    time("triangles for the GPU", &mut || drop(draw::surface(&m, true)));
    time("edges for the GPU", &mut || drop(draw::edges(&m, true)));
    let bytes = file::to_bytes(e.scene()).unwrap();
    time("save to memory", &mut || drop(file::to_bytes(e.scene()).unwrap()));
    time("open from memory", &mut || drop(file::from_bytes(&bytes).unwrap()));
    println!("file: {} KB", bytes.len() / 1024);
    run(&mut e, json!({"op": "add", "shape": "cube", "name": "C"}));
    run(&mut e, json!({"op": "add_modifier", "type": "subdivision", "settings": {"levels": 6}}));
    let id = e.scene().by_name("C").unwrap().id;
    time("subdivide a cube to 24k faces (cached: 0)", &mut || drop(e.evaluated(id).map(|x| x.mesh.clone())));
    run(&mut e, json!({"op": "add", "shape": "uv_sphere", "name": "T", "segments": 128, "rings": 64, "location": [1, 0, 0]}));
    run(&mut e, json!({"op": "boolean", "object": "C", "tool": "T"}));
}
