//! What an agent can do, by the tools it gets. With `ROOTER_SHOTS` set to a folder the pictures it sees
//! are left there.

use egui_kittest::Harness;
use rooter_app::app::App;
use rooter_app::host::Content;
use rooter_app::mcp::{Backend, Headless, Window};
use serde_json::{Value, json};
use std::path::PathBuf;

struct Agent(Headless);

impl Agent {
    fn new() -> Self {
        Self(Headless::new(None).unwrap())
    }

    fn text(&mut self, tool: &str, args: Value) -> String {
        let list = self.0.call(tool, &args).unwrap_or_else(|e| panic!("{tool} {args}: {e}"));
        list.into_iter().find_map(|c| if let Content::Text(t) = c { Some(t) } else { None }).expect("some text")
    }

    fn error(&mut self, tool: &str, args: Value) -> String {
        self.0.call(tool, &args).expect_err("should fail")
    }

    /// Looks, checks that there is something to see, and returns what was said.
    fn look(&mut self, name: &str, args: Value) -> (String, image::RgbaImage) {
        let list = self.0.call("look", &args).unwrap_or_else(|e| panic!("look {args}: {e}"));
        let [Content::Text(said), Content::Png(png)] = list.as_slice() else { panic!("{}", list.len()) };
        let img = image::load_from_memory(png).unwrap().to_rgba8();
        let first = *img.get_pixel(0, 0);
        assert!(img.pixels().any(|p| *p != first), "{name} is blank");
        if let Ok(dir) = std::env::var("ROOTER_SHOTS") {
            std::fs::write(format!("{dir}/{name}.png"), png).unwrap();
        }
        (said.clone(), img)
    }
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rooter-agent-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A chair, as an agent would make it.
fn chair() -> Value {
    let leg = |name: &str, x: f32, y: f32| json!({"op": "add", "shape": "cube", "name": name, "dimensions": [0.05, 0.05, 0.45], "location": [x, y, 0.225], "material": "Wood"});
    json!([
        {"op": "delete", "objects": ["Cube"]},
        {"op": "material", "name": "Wood", "color": "#a9713a", "roughness": 0.55},
        {"op": "material", "name": "Cloth", "color": "#3d6f8e", "roughness": 0.9},
        {"op": "add", "shape": "cube", "name": "Seat", "dimensions": [0.5, 0.5, 0.06], "location": [0, 0, 0.48], "material": "Cloth"},
        leg("Leg front left", -0.21, -0.21),
        leg("Leg front right", 0.21, -0.21),
        leg("Leg back left", -0.21, 0.21),
        leg("Leg back right", 0.21, 0.21),
        {"op": "add", "shape": "cube", "name": "Back", "dimensions": [0.5, 0.05, 0.5], "location": [0, 0.225, 0.76], "material": "Wood"},
        {"op": "add_modifier", "object": "Seat", "type": "bevel", "settings": {"width": 0.02, "segments": 4}},
        {"op": "shade", "objects": ["Seat"], "smooth": true},
        {"op": "add_modifier", "object": "Back", "type": "bevel", "settings": {"width": 0.015, "segments": 3}}
    ])
}

#[test]
fn builds_and_sees_a_chair() {
    let mut a = Agent::new();
    let said = a.text("inspect", json!({}));
    assert!(said.contains("Cube (mesh) at [0, 0, 0], size [2, 2, 2]"), "{said}");
    let said = a.text("run", json!({"commands": chair()}));
    assert!(said.lines().count() == 12, "{said}");
    let said = a.text("inspect", json!({}));
    assert!(said.contains("Seat (mesh) at [0, 0, 0.48], size [0.5, 0.5, 0.06]"), "{said}");
    assert!(!said.contains("0000"), "no noise of 32-bit numbers: {said}");
    assert!(said.contains("Wood: #a9713a"), "{said}");
    let (said, _) = a.look("a1-chair", json!({"shading": "rendered"}));
    assert!(said.starts_with("Iso, perspective."), "{said}");
    let (said, img) = a.look("a2-all", json!({"view": "all", "size": [1200, 900]}));
    assert!(said.contains("top (bottom left)") && img.dimensions() == (1200, 900), "{said}");
    let (said, _) = a.look("a3-front", json!({"view": "front", "labels": "objects"}));
    assert!(said.contains("+X is to the right and +Z is up"), "{said}");
    a.look("a4-faces", json!({"focus": ["Back"], "labels": "faces", "wires": true, "view": {"azimuth": 30, "elevation": 20}}));
    a.look("a5-below", json!({"view": {"from": [1.0, -1.5, -0.4], "at": [0, 0, 0.4]}}));
    // All of it is one step.
    assert_eq!(a.text("history", json!({"action": "undo"})), "undo: Delete and 11 more");
    assert!(a.text("inspect", json!({})).contains("Cube (mesh)"));
}

#[test]
fn mistakes_are_explained_and_change_nothing() {
    let mut a = Agent::new();
    let before = a.text("inspect", json!({}));
    let e = a.error("run", json!({"commands": [{"op": "add", "shape": "cube"}, {"op": "extrud"}]}));
    assert!(e.contains("command 2 of 2") && e.contains("extrude") && e.contains("Nothing was changed"), "{e}");
    let e = a.error("run", json!({"commands": [{"op": "add", "shape": "cube"}, {"op": "delete", "objects": ["Cubus"]}]}));
    assert!(e.contains("\"Cubus\"") && e.contains("Cube"), "{e}");
    assert_eq!(a.text("inspect", json!({})), before);
    assert!(a.error("look", json!({"veiw": "front"})).contains("no argument \"veiw\""));
    assert!(a.error("look", json!({"view": "sideways"})).contains("there is no view"));
    assert!(a.error("file", json!({"action": "save", "path": "chair.rooter"})).contains("absolute"));
    assert!(a.error("history", json!({"action": "undo"})).contains("nothing to undo"));
    // A modifier that can't work says so.
    let e = a.error("run", json!({"commands": [{"op": "add_modifier", "object": "Cube", "type": "boolean", "settings": {"object": "Nobody"}}]}));
    assert!(e.contains("Nobody"), "{e}");
}

#[test]
fn elements_are_listed_by_what_they_are() {
    let mut a = Agent::new();
    let t = a.text("inspect", json!({"object": "Cube"}));
    assert!(t.contains("8 vertices, 12 edges, 6 faces (0 triangles, 6 quads") && t.contains("closed, volume 8"), "{t}");
    let t = a.text("inspect", json!({"object": "Cube", "elements": "faces", "on": {"facing": "top"}}));
    assert!(t.contains("1 faces") && t.contains("center [0, 0, 1], normal [0, 0, 1]"), "{t}");
    let t = a.text("inspect", json!({"object": "Cube", "elements": "vertices", "limit": 3}));
    assert!(t.contains("8 vertices") && t.contains("The first 3"), "{t}");
    for topic in ["bevel", "modifiers", "selection", "add"] {
        assert!(a.text("help", json!({"topic": topic})).len() > 100, "{topic}");
    }
    let all = a.text("help", json!({}));
    assert!(all.contains("loop_cut(") && all.contains("add("));
}

/// Something moves, and the agent sees it at several moments.
#[test]
fn sees_movement() {
    let mut a = Agent::new();
    a.text("run", json!({"commands": [
        {"op": "animate", "objects": ["Cube"], "what": "location", "keys": [{"frame": 0, "value": [-3, 0, 0]}, {"frame": 40, "value": [3, 0, 0]}]},
        {"op": "animate", "objects": ["Cube"], "what": "rotation", "keys": [{"frame": 0, "value": [0, 0, 0]}, {"frame": 40, "value": [0, 0, 90]}]}
    ]}));
    let said = a.text("inspect", json!({}));
    assert!(said.contains("Time: frame 0; it plays from 0 to 150 at 30 frames a second, 5 s."), "{said}");
    assert!(said.contains("animated: location, rotation"), "{said}");
    let said = a.text("inspect", json!({"object": "Cube"}));
    assert!(said.contains("Keys of location by frame: 0: [-3, 0, 0], 40: [3, 0, 0]"), "{said}");
    let view = json!({"from": [0, -14, 5], "at": [0, 0, 0]});
    let (said, img) = a.look("a9-moments", json!({"view": view, "frame": [0, 10, 20, 40], "size": [1000, 600]}));
    assert!(said.contains("Frames 0, 10, 20, 40") && img.dimensions() == (1000, 600), "{said}");
    // The cube is brighter than the ground: where is it in each part?
    let middle = |x0: u32, y0: u32, img: &image::RgbaImage| {
        let bright = (0..500u32).flat_map(|x| (60..300u32).map(move |y| (x, y))).filter(|(x, y)| img.get_pixel(x0 + x, y0 + y).0[..3].iter().all(|c| *c > 120));
        let (n, sum) = bright.fold((0, 0), |(n, s), (x, _)| (n + 1, s + x));
        sum / n.max(1)
    };
    let places = [middle(0, 0, &img), middle(500, 0, &img), middle(0, 300, &img), middle(500, 300, &img)];
    assert!(places.windows(2).all(|p| p[1] > p[0] + 15), "it goes to the right: {places:?}");
    assert!(a.text("inspect", json!({})).contains("Time: frame 0;"), "looking doesn't move the time");
    a.look("a10-later", json!({"view": "iso", "frame": 40}));
    assert!(a.error("look", json!({"frame": "soon"})).contains("[0, 10, 20]"));
}

#[test]
fn files_go_out_and_come_back() {
    let mut a = Agent::new();
    let dir = temp("files");
    let path = |n: &str| dir.join(n).display().to_string();
    a.text("run", json!({"commands": chair()}));
    a.text("file", json!({"action": "save", "path": path("chair.rooter")}));
    a.text("run", json!({"commands": [{"op": "delete", "objects": ["Back"]}]}));
    let e = a.error("file", json!({"action": "open", "path": path("chair.rooter")}));
    assert!(e.contains("unsaved"), "{e}");
    let said = a.text("file", json!({"action": "open", "path": path("chair.rooter"), "discard": true}));
    assert!(said.contains("Back"), "{said}");
    a.text("file", json!({"action": "export", "path": path("chair.glb")}));
    a.text("file", json!({"action": "new", "empty": true}));
    let said = a.text("file", json!({"action": "import", "path": path("chair.glb")}));
    assert!(said.contains("6 objects"), "{said}");
    let (said, _) = a.look("a6-from-glb", json!({"shading": "rendered", "save": path("look.png")}));
    assert!(said.contains("Saved to") && dir.join("look.png").exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn works_in_the_window_with_the_person() {
    let home = temp("window");
    let mut h: Harness<'static, App> = Harness::builder()
        .with_size(egui::vec2(1280.0, 800.0))
        .with_max_steps(12)
        .wgpu_setup(rooter_app::gpu_setup())
        .build_eframe(|cc| App::new(cc));
    let ctx = h.ctx.clone();
    h.state_mut().settle(&ctx, home.clone());
    h.run_ok();
    let there = home.clone();
    let agent = std::thread::spawn(move || {
        let mut w = Window::new(there, || panic!("the window is open already"));
        w.hello("test");
        let before = w.call("inspect", &json!({})).unwrap();
        let done = w.call("run", &json!({"commands": chair(), "look": {"view": "user"}})).unwrap();
        let after = w.call("inspect", &json!({"object": "Seat"})).unwrap();
        (before, done, after)
    });
    // As eframe does it: a frame when one is asked for.
    let start = std::time::Instant::now();
    let (mut seen, mut places, mut shots) = (0, Vec::new(), 0);
    while !agent.is_finished() || h.state().show.playing() {
        assert!(start.elapsed().as_secs() < 30, "the agent waits in vain");
        h.step();
        let app = h.state();
        seen = seen.max(app.bridge_agents());
        if app.show.playing() {
            places.extend(app.show.place);
            if places.len() % 4 == 0
                && let Ok(dir) = std::env::var("ROOTER_SHOTS")
            {
                shots += 1;
                h.render().unwrap().save(format!("{dir}/a8-pointer-{shots}.png")).unwrap();
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    places.dedup();
    assert!(places.len() > 5, "the pointer moves: {places:?}");
    let (before, done, after) = agent.join().unwrap();
    assert_eq!(seen, 1, "the window shows that an agent is there");
    assert!(matches!(&before[0], Content::Text(t) if t.contains("Cube (mesh)")));
    let kinds: Vec<String> = done
        .iter()
        .map(|c| match c {
            Content::Text(t) => format!("text {t}"),
            Content::Png(b) => format!("png {}", b.len()),
            Content::Base64Png(b) => format!("picture {}", b.len()),
        })
        .collect();
    assert!(matches!(done.last(), Some(Content::Base64Png(p)) if p.len() > 5_000), "{kinds:?}");
    assert!(matches!(&after[0], Content::Text(t) if t.contains("Modifier 0: bevel")));
    h.run_ok();
    let app = h.state();
    assert!(app.editor.scene().by_name("Back").is_some(), "the person sees it at once");
    assert_eq!(app.editor.steps().count(), 1, "and can undo it in one step");
    if let Ok(dir) = std::env::var("ROOTER_SHOTS") {
        h.render().unwrap().save(format!("{dir}/a7-window.png")).unwrap();
    }
    drop(h);
    // Its window gone, the agent hears of it.
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn pathtraced_glass_clearcoat_and_spatial_tools() {
    let mut a = Agent::new();
    a.text("run", json!({"commands": [
        {"op": "delete", "objects": ["Cube"]},
        {"op": "add", "shape": "plane", "name": "Floor", "size": 10, "location": [0, 0, 0]},
        {"op": "material", "name": "FloorMat", "color": "#444852", "roughness": 0.35, "objects": ["Floor"]},
        {"op": "add", "shape": "uv_sphere", "name": "CarPaint", "size": 1.2, "location": [-1.2, 0, 0.6], "segments": 32, "rings": 20, "smooth": true},
        {"op": "material", "name": "RedCoat", "color": "#b81414", "metallic": 0.6, "roughness": 0.22, "clearcoat": 1.0, "clearcoat_roughness": 0.04, "objects": ["CarPaint"]},
        {"op": "add", "shape": "uv_sphere", "name": "Crystal", "size": 1.1, "location": [0.2, -0.3, 0.55], "segments": 32, "rings": 20, "smooth": true},
        {"op": "material", "name": "GlassMat", "color": "#d8f0ff", "roughness": 0.015, "transmission": 0.94, "ior": 1.52, "objects": ["Crystal"]},
        {"op": "add", "shape": "uv_sphere", "name": "SkinBall", "size": 1.1, "location": [1.5, 0.2, 0.55], "segments": 32, "rings": 20, "smooth": true},
        {"op": "uv_unwrap", "object": "SkinBall", "method": "sphere"},
        {"op": "create_skin_pbr", "material": "SkinPbr", "color": "#dba082", "size": 128},
        {"op": "material", "name": "SkinPbr", "objects": ["SkinBall"]},
        {"op": "sculpt", "object": "SkinBall", "brush": "draw", "points": [[1.5, -0.35, 0.65]], "radius": 0.25, "strength": 0.4, "symmetry_x": false},
        {"op": "add_light", "kind": "area", "name": "KeySoft", "location": [-2.5, -3.0, 3.2], "look_at": [0, 0, 0.6], "size": 2.0, "power": 240, "color": "#fff3e0"},
        {"op": "add_light", "kind": "spot", "name": "RimSpot", "location": [2.8, 2.5, 3.0], "look_at": [0, 0, 0.6], "spot_angle": 45, "spot_blend": 0.4, "power": 300, "color": "#cce0ff"}
    ]}));

    // Verify new spatial inspect tools: raycast + measure.
    let rc = a.text("inspect", json!({"raycast": {"from": [-1.2, -3.0, 0.6], "direction": [0, 1, 0]}}));
    assert!(rc.contains("Hit \"CarPaint\""), "{rc}");
    let ms = a.text("inspect", json!({"measure": {"from": "CarPaint", "to": "SkinBall"}}));
    assert!(ms.contains("distance"), "{ms}");

    // Render BOTH real-time PBR and multi-bounce GPU PathTraced!
    let (said_rt, img_rt) = a.look("a11-pbr-rendered", json!({"shading": "rendered", "size": [640, 480], "overlays": false}));
    assert!(said_rt.starts_with("Iso"), "{said_rt}");
    let (said_pt, img_pt) = a.look("a12-pathtraced", json!({"shading": "pathtraced", "size": [640, 480], "overlays": false}));
    assert!(said_pt.starts_with("Iso"), "{said_pt}");
    assert_eq!(img_rt.dimensions(), (640, 480));
    assert_eq!(img_pt.dimensions(), (640, 480));
    // Verify PathTraced produced real lighting variation (not flat or black).
    let mean_luma: f32 = img_pt.pixels().map(|p| (f32::from(p[0]) + f32::from(p[1]) + f32::from(p[2])) / 3.0).sum::<f32>() / (640.0 * 480.0);
    assert!(mean_luma > 20.0 && mean_luma < 245.0, "path tracer mean brightness out of expected range: {mean_luma}");
}
