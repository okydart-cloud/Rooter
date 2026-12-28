//! Commands as an agent sends them: JSON in, the scene checked after.

use rooter_core::command::Command;
use rooter_core::mesh::{self, Report};
use rooter_core::{Editor, Scene, draw, file, io};
use serde_json::{Value, json};

fn run(e: &mut Editor, v: Value) -> String {
    let c = Command::from_json(&v).unwrap_or_else(|x| panic!("{v}: {x}"));
    // Every command must survive being written and read again.
    assert_eq!(Command::from_json(&c.to_json()).as_ref(), Ok(&c), "{v}");
    e.run(&c).unwrap_or_else(|x| panic!("{v}: {x}"))
}

fn fails(e: &mut Editor, v: Value) -> String {
    let version = e.version;
    let err = Command::from_json(&v).and_then(|c| e.run(&c)).expect_err(&format!("{v} should fail"));
    assert_eq!(e.version, version, "a failed command changed something");
    err
}

fn report(e: &mut Editor, name: &str) -> Report {
    let o = e.scene().by_name(name).unwrap_or_else(|| panic!("no {name}")).clone();
    let w = e.scene().world(&o);
    let done = e.evaluated(o.id).unwrap();
    assert!(done.errors.iter().all(Option::is_none), "{:?}", done.errors);
    mesh::report(&done.mesh, w)
}

fn near(a: f32, b: f32, what: &str) {
    assert!((a - b).abs() <= b.abs() * 0.002 + 1e-3, "{what}: {a} is not {b}");
}

fn size(e: &Editor, name: &str) -> [f32; 3] {
    let id = e.scene().by_name(name).unwrap().id;
    let (lo, hi) = rooter_core::exec::world_bounds(e.scene(), &[id]).unwrap();
    (hi - lo).to_array()
}

fn blank() -> Editor {
    Editor::new(Scene::default())
}

fn cube() -> Editor {
    let mut e = blank();
    run(&mut e, json!({"op": "add", "shape": "cube", "name": "C"}));
    e
}

#[test]
fn every_shape_is_sound() {
    use std::f32::consts::PI;
    let mut e = blank();
    let want = [
        ("cube", Some(8.0)), ("uv_sphere", None), ("ico_sphere", None), ("cylinder", None), ("cone", None), ("torus", None),
    ];
    for (s, volume) in want {
        run(&mut e, json!({"op": "add", "shape": s, "name": s}));
        let r = report(&mut e, s);
        assert!(r.watertight, "{s}: {r:?}");
        let v = r.volume.unwrap();
        assert!(v > 0.0, "{s} is inside out: {v}");
        if let Some(w) = volume {
            near(v, w, s);
        }
        let d = size(&e, s);
        assert!((d[0] - 2.0).abs() < 0.02, "{s} is {d:?}, not 2 wide");
    }
    run(&mut e, json!({"op": "add", "shape": "cylinder", "name": "fine", "segments": 512, "height": 3}));
    near(report(&mut e, "fine").volume.unwrap(), PI * 3.0, "cylinder");
    for s in ["plane", "grid", "circle", "monkey"] {
        run(&mut e, json!({"op": "add", "shape": s, "name": s}));
        assert!(report(&mut e, s).faces > 0);
    }
    near(size(&e, "plane")[0], 2.0, "plane");
    run(&mut e, json!({"op": "add", "shape": "cube", "name": "box", "dimensions": [1, 2, 3], "location": [0, 0, 5]}));
    near(report(&mut e, "box").volume.unwrap(), 6.0, "box");
}

#[test]
fn extrude_inset_bevel() {
    let mut e = cube();
    run(&mut e, json!({"op": "extrude", "on": {"facing": "top"}, "distance": 1}));
    let r = report(&mut e, "C");
    assert!(r.watertight, "{r:?}");
    near(r.volume.unwrap(), 12.0, "extruded");
    assert_eq!(r.faces, 10);
    run(&mut e, json!({"op": "inset", "on": {"facing": "top"}, "thickness": 0.5}));
    run(&mut e, json!({"op": "extrude", "distance": -0.5}));
    let r = report(&mut e, "C");
    assert!(r.watertight, "{r:?}");
    near(r.volume.unwrap(), 11.5, "pocket");
    let mut e = cube();
    run(&mut e, json!({"op": "bevel", "on": {"sharper_than": 30}, "width": 0.2, "segments": 4}));
    let r = report(&mut e, "C");
    assert!(r.watertight && r.volume.unwrap() < 8.0 && r.volume.unwrap() > 7.5, "{r:?}");
    let mut e = cube();
    run(&mut e, json!({"op": "extrude", "on": {"all": true, "faces": [0,1,2,3,4,5]}, "distance": 0.5, "individual": true}));
    near(size(&e, "C")[0], 3.0, "individual");
}

#[test]
fn loop_cut_where_asked() {
    let mut e = cube();
    // The edges along Z of a cube are a ring.
    run(&mut e, json!({"op": "select_elements", "on": {"along": "top"}}));
    run(&mut e, json!({"op": "loop_cut", "slide": 0.5}));
    let r = report(&mut e, "C");
    assert_eq!((r.vertices, r.faces), (12, 10), "{r:?}");
    let o = e.scene().by_name("C").unwrap();
    let m = o.mesh().unwrap();
    let mut heights: Vec<f32> = m.positions.iter().map(|p| p[2]).filter(|z| z.abs() < 0.99).collect();
    heights.dedup();
    assert!(heights.len() == 1 && (heights[0].abs() - 0.5).abs() < 1e-4, "the cut isn't level at half: {heights:?}");
    assert_eq!(mesh::Selection::of(m).counts()[1], 4, "the new loop is selected");
    run(&mut e, json!({"op": "loop_cut", "edge": 0, "cuts": 3}));
    assert!(report(&mut e, "C").watertight);
}

#[test]
fn delete_fill_bridge_merge() {
    let mut e = cube();
    run(&mut e, json!({"op": "delete_elements", "on": {"facing": "top"}}));
    assert_eq!(report(&mut e, "C").boundary_edges, 4);
    run(&mut e, json!({"op": "fill", "on": {"boundary": true}}));
    near(report(&mut e, "C").volume.unwrap(), 8.0, "filled");
    run(&mut e, json!({"op": "delete_elements", "on": {"facing": "top"}}));
    run(&mut e, json!({"op": "fill_holes"}));
    assert!(report(&mut e, "C").watertight);
    // A square tunnel right through.
    run(&mut e, json!({"op": "inset", "on": {"facing": "top"}, "thickness": 0.5}));
    run(&mut e, json!({"op": "inset", "on": {"facing": "bottom"}, "thickness": 0.5}));
    let far = json!({"op": "select_elements", "on": {"inside": {"min": [-0.6, -0.6, -1.1], "max": [0.6, 0.6, 1.1]}, "facing": [0, 0, 1]}});
    run(&mut e, far);
    run(&mut e, json!({"op": "select_elements", "action": "add", "on": {"inside": {"min": [-0.6, -0.6, -1.1], "max": [0.6, 0.6, 1.1]}, "facing": [0, 0, -1]}}));
    run(&mut e, json!({"op": "bridge"}));
    let r = report(&mut e, "C");
    assert!(r.watertight, "{r:?}");
    near(r.volume.unwrap(), 6.0, "tunnel");
    let mut e = cube();
    run(&mut e, json!({"op": "merge", "on": {"facing": "top"}}));
    let r = report(&mut e, "C");
    assert_eq!((r.vertices, r.faces), (5, 5));
    assert!(r.watertight);
}

#[test]
fn bisect_symmetrize_spin() {
    let mut e = cube();
    run(&mut e, json!({"op": "bisect", "on": {"all": true}, "point": [0.5, 0, 0], "normal": [1, 0, 0], "clear_outer": true, "fill": true}));
    let r = report(&mut e, "C");
    assert!(r.watertight, "{r:?}");
    near(r.volume.unwrap(), 6.0, "cut off");
    run(&mut e, json!({"op": "symmetrize", "from": "left"}));
    near(size(&e, "C")[0], 2.0, "symmetrized");
    run(&mut e, json!({"op": "symmetrize", "from": "right"}));
    let mut e = blank();
    run(&mut e, json!({"op": "add_mesh", "name": "P", "vertices": [[1, 0, 0], [2, 0, 0], [2, 0, 1], [1, 0, 1]], "faces": [[0, 1, 2, 3]]}));
    run(&mut e, json!({"op": "spin", "on": {"all": true}, "angle": 360, "steps": 64}));
    let r = report(&mut e, "P");
    assert!(r.boundary_edges == 0 && r.faces >= 256, "a full turn closes: {r:?}");
}

#[test]
fn modifiers_do_their_work() {
    let mut e = cube();
    let add = |e: &mut Editor, kind: &str, settings: Value| {
        run(e, json!({"op": "add_modifier", "object": "C", "type": kind, "settings": settings}));
    };
    add(&mut e, "subdivision", json!({"levels": 3}));
    assert_eq!(report(&mut e, "C").faces, 6 * 64);
    run(&mut e, json!({"op": "set_modifier", "index": 0, "settings": {"levels": 1}}));
    assert_eq!(report(&mut e, "C").faces, 24);
    run(&mut e, json!({"op": "remove_modifier", "index": 0}));
    add(&mut e, "array", json!({"count": 5, "constant": [0, 0, 3]}));
    near(report(&mut e, "C").volume.unwrap(), 40.0, "array");
    run(&mut e, json!({"op": "apply_modifiers"}));
    assert_eq!(e.scene().by_name("C").unwrap().mesh().unwrap().faces_num(), 30);
    let mut kinds: Vec<(&str, Value)> = vec![
        ("mirror", json!({"x": true})), ("solidify", json!({"thickness": 0.1})), ("bevel", json!({"width": 0.1, "segments": 2})),
        ("decimate", json!({"ratio": 0.9})), ("deform", json!({"mode": "twist", "amount": 45})), ("displace", json!({"strength": 0.1})),
        ("wireframe", json!({"thickness": 0.05})), ("weld", json!({})), ("triangulate", json!({})), ("smooth", json!({"repeat": 2})),
        ("cast", json!({"factor": 1})),
    ];
    for (kind, settings) in kinds.drain(..) {
        let mut e = cube();
        let before = e.scene().by_name("C").unwrap().mesh().unwrap().positions.clone();
        add(&mut e, kind, settings);
        let id = e.scene().by_name("C").unwrap().id;
        let after = e.evaluated(id).unwrap().mesh.clone();
        if !matches!(kind, "weld" | "decimate" | "mirror" | "triangulate") {
            assert!(after.positions != before, "{kind} changed nothing");
        }
        assert!(after.faces_num() > 0, "{kind} left nothing");
    }
    let mut e = blank();
    run(&mut e, json!({"op": "add_mesh", "name": "L", "vertices": [[1, 0, 0], [1, 0, 1]], "edges": [[0, 1]]}));
    run(&mut e, json!({"op": "add_modifier", "type": "screw", "settings": {"steps": 32}}));
    let r = report(&mut e, "L");
    assert_eq!((r.faces, r.vertices), (32, 64), "a full turn is merged: {r:?}");
}

#[test]
fn booleans() {
    for (op, volume) in [("difference", 7.0), ("union", 15.0), ("intersect", 1.0)] {
        let mut e = cube();
        run(&mut e, json!({"op": "add", "shape": "cube", "name": "T", "location": [1, 1, 1]}));
        run(&mut e, json!({"op": "boolean", "object": "C", "tool": "T", "operation": op}));
        let r = report(&mut e, "C");
        assert!(r.watertight, "{op}: {r:?}");
        near(r.volume.unwrap(), volume, op);
        assert!(e.scene().by_name("T").is_none());
    }
    let mut e = cube();
    run(&mut e, json!({"op": "add", "shape": "cylinder", "name": "T", "size": 1, "height": 4, "segments": 64}));
    run(&mut e, json!({"op": "add_modifier", "object": "C", "type": "boolean", "settings": {"object": "T"}}));
    let v = report(&mut e, "C").volume.unwrap();
    assert!(v > 7.2 * 0.85 && v < 6.5, "hole: {v}");
    // The cached result follows the tool when that moves.
    run(&mut e, json!({"op": "transform", "objects": ["T"], "translate": [10, 0, 0]}));
    near(report(&mut e, "C").volume.unwrap(), 8.0, "tool gone");
    let err = fails(&mut e, json!({"op": "add_modifier", "object": "T", "type": "boolean", "settings": {"object": "C"}}));
    assert!(err.contains("depends on this object"), "{err}");
}

#[test]
fn objects() {
    let mut e = cube();
    run(&mut e, json!({"op": "add", "shape": "cube", "name": "D", "location": [5, 0, 0]}));
    run(&mut e, json!({"op": "set_parent", "objects": ["D"], "parent": "C"}));
    run(&mut e, json!({"op": "transform", "objects": ["C", "D"], "translate": [0, 1, 0], "rotate": [0, 0, 90], "pivot": "world"}));
    let d = e.scene().by_name("D").unwrap();
    let at = e.scene().world(d).w_axis;
    near(at.y, 6.0, "child turned with its parent, once");
    assert!(fails(&mut e, json!({"op": "set_parent", "objects": ["C"], "parent": "D"})).contains("above"));
    run(&mut e, json!({"op": "rename", "object": "C", "name": "Base"}));
    assert_eq!(e.scene().by_name("D").unwrap().parent.as_deref(), Some("Base"));
    run(&mut e, json!({"op": "duplicate", "objects": ["Base", "D"], "offset": [0, 0, 4], "count": 2}));
    assert_eq!(e.scene().objects.len(), 6);
    assert_eq!(e.scene().by_name("D.001").unwrap().parent.as_deref(), Some("Base.001"));
    run(&mut e, json!({"op": "delete", "objects": ["Base"]}));
    let d = e.scene().by_name("D").unwrap();
    near(e.scene().world(d).w_axis.y, 6.0, "stays when its parent goes");
    run(&mut e, json!({"op": "set_transform", "object": "D", "scale": [2, 1, 1], "rotation": [0, 0, 30], "location": [1, 2, 3]}));
    let before = size(&e, "D");
    run(&mut e, json!({"op": "apply_transform", "objects": ["D"]}));
    let after = size(&e, "D");
    (0..3).for_each(|i| near(after[i], before[i], "applied"));
    run(&mut e, json!({"op": "apply_transform", "objects": ["D"], "location": false}));
    run(&mut e, json!({"op": "set_origin", "objects": ["D"], "to": "bottom"}));
    let c = size(&e, "D");
    (0..3).for_each(|i| near(c[i], before[i], "origin moved, mesh not"));
    run(&mut e, json!({"op": "drop_to", "objects": ["D"]}));
    let id = e.scene().by_name("D").unwrap().id;
    near(rooter_core::exec::world_bounds(e.scene(), &[id]).unwrap().0.z, 0.0, "on the floor");
    run(&mut e, json!({"op": "join", "objects": ["D", "D.001"], "into": "D"}));
    assert_eq!(e.scene().by_name("D").unwrap().mesh().unwrap().faces_num(), 12);
    // A mirrored object still has its faces outwards once applied.
    run(&mut e, json!({"op": "add", "shape": "cube", "name": "M"}));
    run(&mut e, json!({"op": "set_transform", "object": "M", "scale": [-1, 1, 1]}));
    near(report(&mut e, "M").volume.unwrap(), 8.0, "mirrored");
    run(&mut e, json!({"op": "apply_transform"}));
    near(report(&mut e, "M").volume.unwrap(), 8.0, "mirrored and applied");
}

#[test]
fn separate_and_materials() {
    let mut e = cube();
    run(&mut e, json!({"op": "material", "name": "Red", "color": "#ff0000", "objects": ["C"]}));
    run(&mut e, json!({"op": "material", "name": "Blue", "color": [0, 0, 1]}));
    run(&mut e, json!({"op": "assign_material", "on": {"facing": "top"}, "material": "Blue"}));
    assert_eq!(e.scene().by_name("C").unwrap().materials, ["Red", "Blue"]);
    run(&mut e, json!({"op": "separate", "on": {"facing": "top"}, "name": "Lid"}));
    assert_eq!(report(&mut e, "Lid").faces, 1);
    assert_eq!(report(&mut e, "C").faces, 5);
    assert!(fails(&mut e, json!({"op": "assign_material", "on": {"all": true}, "material": "Gren"})).contains("Red, Blue"));
}

#[test]
fn undo_redo_adjust_preview() {
    let mut e = cube();
    let version = e.scene().clone();
    run(&mut e, json!({"op": "extrude", "on": {"facing": "top"}, "distance": 1}));
    e.adjust_last(&Command::from_json(&json!({"op": "extrude", "on": {"facing": "top"}, "distance": 3})).unwrap()).unwrap();
    near(size(&e, "C")[2], 5.0, "adjusted");
    assert_eq!(e.undo().as_deref(), Some("Extrude"));
    near(size(&e, "C")[2], 2.0, "undone");
    assert_eq!(e.scene().objects.len(), version.objects.len());
    assert_eq!(e.redo().as_deref(), Some("Extrude"));
    near(size(&e, "C")[2], 5.0, "redone");
    let c = |z: f32| [Command::from_json(&json!({"op": "transform", "translate": [0, 0, z]})).unwrap()];
    e.preview(&c(1.0)).unwrap();
    e.preview(&c(2.0)).unwrap();
    near(e.scene().by_name("C").unwrap().location.z, 2.0, "previews don't add up");
    e.end_live();
    near(e.scene().by_name("C").unwrap().location.z, 0.0, "cancelled");
    // All or nothing.
    let good = Command::from_json(&json!({"op": "delete", "objects": ["C"]})).unwrap();
    let bad = Command::from_json(&json!({"op": "delete", "objects": ["nope"]})).unwrap();
    assert_eq!(e.run_all(&[good, bad]).unwrap_err().0, 1);
    assert!(e.scene().by_name("C").is_some());
}

#[test]
fn errors_help() {
    let mut e = cube();
    assert!(fails(&mut e, json!({"op": "extrud"})).contains("extrude"));
    assert!(fails(&mut e, json!({"op": "add", "shape": "cube", "sise": 2})).contains("size"));
    assert!(fails(&mut e, json!({"op": "delete", "objects": ["Cub"]})).contains("There are: C"));
    assert!(fails(&mut e, json!({"op": "select_elements", "on": {"faces": [99]}})).contains("no face 99"));
    assert!(fails(&mut e, json!({"op": "extrude", "distance": 1})).contains("selected"));
    assert!(fails(&mut e, json!({"op": "add_modifier", "type": "bevle"})).contains("bevel"));
    assert!(fails(&mut e, json!({"op": "add_mesh", "name": "x", "vertices": [[0,0,0]], "faces": [[0,1,2]]})).contains("only 1"));
    let help = rooter_core::help::overview();
    for word in ["loop_cut(", "add(shape: cube|plane", "on?: selection"] {
        assert!(help.contains(word), "{help}");
    }
    assert!(rooter_core::help::topic(Some("modifiers")).unwrap().contains("levels"));
}

fn rich() -> Editor {
    let mut e = Editor::new(Scene::starter());
    run(&mut e, json!({"op": "material", "name": "Red", "color": "#c03020", "metallic": 1, "roughness": 0.2, "objects": ["Cube"]}));
    run(&mut e, json!({"op": "material", "name": "Glow", "emission": "#ffffff", "emission_strength": 4}));
    run(&mut e, json!({"op": "assign_material", "object": "Cube", "on": {"facing": "top"}, "material": "Glow"}));
    run(&mut e, json!({"op": "add_modifier", "object": "Cube", "type": "bevel", "settings": {"width": 0.1, "segments": 3}}));
    run(&mut e, json!({"op": "add", "shape": "torus", "name": "Ring", "location": [4, 0, 0], "rotation": [90, 0, 0], "smooth": true, "material": "Red"}));
    e
}

#[test]
fn files_come_back_the_same() {
    let e = rich();
    let bytes = file::to_bytes(e.scene()).unwrap();
    let back = file::from_bytes(&bytes).unwrap();
    assert_eq!(back.objects.len(), e.scene().objects.len());
    assert_eq!(back.materials, e.scene().materials);
    for (a, b) in back.objects.iter().zip(&e.scene().objects) {
        assert_eq!((&a.name, a.location, a.rotation, &a.modifiers, &a.materials), (&b.name, b.location, b.rotation, &b.modifiers, &b.materials));
        if let (Some(a), Some(b)) = (a.mesh(), b.mesh()) {
            assert_eq!((&a.positions, &a.edges, &a.corner_verts, &a.attributes), (&b.positions, &b.edges, &b.corner_verts, &b.attributes));
        }
    }
    for cut in [9, 20, bytes.len() / 2, bytes.len() - 1] {
        assert!(file::from_bytes(&bytes[..cut]).is_err(), "half a file must not open");
    }
}

#[test]
fn exports_come_back() {
    let dir = std::env::temp_dir().join("rooter-test-io");
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = rich();
    let want: Vec<f32> = ["Cube", "Ring"].iter().map(|n| report(&mut e, n).volume.unwrap()).collect();
    for ext in ["obj", "glb", "stl"] {
        let path = dir.join(format!("t.{ext}"));
        io::export(e.scene(), &path, false).unwrap();
        let mut scene = Scene::default();
        io::import(&mut scene, &path).unwrap();
        let mut back = Editor::new(scene);
        let names: Vec<String> = back.scene().objects.iter().map(|o| o.name.clone()).collect();
        let total: f32 = names.iter().map(|n| report(&mut back, n).volume.unwrap_or_else(|| panic!("{ext}: {n} isn't closed"))).sum();
        near(total, want.iter().sum(), ext);
        if ext != "stl" {
            assert_eq!(names.len(), 2, "{ext}");
            let red = back.scene().materials.iter().find(|m| m.name == "Red").unwrap();
            near(red.color[0], e.scene().material("Red").unwrap().color[0], "colour");
            near(red.metallic, 1.0, "metallic");
            let ring = back.scene().by_name("Ring").unwrap();
            near(size(&back, "Ring")[2], 2.0, "standing up, as it was");
            near(back.scene().world(ring).w_axis.x, if ext == "obj" { 0.0 } else { 4.0 }, "place");
        }
    }
}

#[test]
fn opens_blender_files() {
    let data = concat!(env!("CARGO_MANIFEST_DIR"), "/../../vendor/rustblender/tests/data/");
    for f in ["v280_scene.blend", "v503_scene.blend"] {
        let mut scene = Scene::default();
        let said = io::import(&mut scene, &std::path::Path::new(data).join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
        println!("{f}: {said}");
        for o in &scene.objects {
            println!("  {} {} verts at {:?}, materials {:?}", o.name, o.mesh().unwrap().verts_num(), scene.world(o).w_axis, o.materials);
        }
        assert!(!scene.objects.is_empty());
    }
}

/// Where the middle of the selection is, and how many vertices, edges and faces it has.
fn selection(e: &Editor) -> ([f32; 3], [usize; 3]) {
    let o = e.scene().active().unwrap();
    let m = o.mesh().unwrap();
    let sel = mesh::Selection::of(m);
    let c = rooter_core::edit::selection_center(m, &sel, e.scene().world(o)).unwrap_or_default();
    (c.to_array().map(|x| (x * 1000.0).round() / 1000.0 + 0.0), sel.counts())
}

#[test]
fn what_was_made_stays_selected() {
    for mode in ["vertex", "edge", "face"] {
        let mut e = cube();
        run(&mut e, json!({"op": "set_mode", "mode": "edit"}));
        run(&mut e, json!({"op": "set_select_mode", "mode": mode}));
        run(&mut e, json!({"op": "select_elements", "on": {"facing": "top"}}));
        assert_eq!(selection(&e), ([0.0, 0.0, 1.0], [4, 4, 1]), "{mode}: selected");
        run(&mut e, json!({"op": "extrude", "distance": 1}));
        assert_eq!(selection(&e), ([0.0, 0.0, 2.0], [4, 4, 1]), "{mode}: extruded");
        run(&mut e, json!({"op": "inset", "thickness": 0.3}));
        assert_eq!(selection(&e), ([0.0, 0.0, 2.0], [4, 4, 1]), "{mode}: inset");
        run(&mut e, json!({"op": "extrude", "distance": -0.6}));
        assert_eq!(selection(&e), ([0.0, 0.0, 1.4], [4, 4, 1]), "{mode}: sunk");
        run(&mut e, json!({"op": "duplicate_elements", "offset": [0, 0, 3]}));
        assert_eq!(selection(&e), ([0.0, 0.0, 4.4], [4, 4, 1]), "{mode}: copied");
    }
}

#[test]
fn only_what_is_worth_saving_counts_as_a_change() {
    let mut e = cube();
    e.mark_saved();
    run(&mut e, json!({"op": "select_none"}));
    run(&mut e, json!({"op": "select", "objects": ["C"]}));
    run(&mut e, json!({"op": "set_mode", "mode": "edit"}));
    run(&mut e, json!({"op": "select_elements", "on": {"facing": "top"}}));
    assert!(!e.is_modified(), "selecting is nothing to save");
    run(&mut e, json!({"op": "extrude", "distance": 1}));
    assert!(e.is_modified());
    e.undo();
    assert!(!e.is_modified(), "back at what was saved");
    e.redo();
    assert!(e.is_modified());
    e.mark_saved();
    assert!(!e.is_modified());
    e.undo();
    assert!(e.is_modified(), "undone past what was saved");
}

#[test]
fn paint_covers_the_material() {
    let mut e = blank();
    run(&mut e, json!({"op": "add", "shape": "uv_sphere", "name": "Ball", "segments": 64, "rings": 32}));
    let paint = |e: &Editor| mesh::colors(e.scene().by_name("Ball").unwrap().mesh().unwrap());
    assert_eq!(paint(&e), None, "no paint, no memory");
    // A brush over the top: full in the middle, nothing further away than its radius.
    run(&mut e, json!({"op": "paint", "color": "#ff0000", "points": [[0, 0, 1]], "radius": 0.5}));
    let all = paint(&e).unwrap();
    let m = e.scene().by_name("Ball").unwrap().mesh().unwrap().clone();
    let mut half = 0;
    for (c, p) in all.iter().zip(&m.positions) {
        let d = (p[0] * p[0] + p[1] * p[1] + (p[2] - 1.0) * (p[2] - 1.0)).sqrt();
        match d {
            d if d < 1e-3 => assert_eq!(*c, [255, 0, 0, 255]),
            d if d >= 0.5 => assert_eq!(c[3], 0),
            _ if c[3] > 40 && c[3] < 200 => half += 1,
            _ => {}
        }
    }
    assert!(half > 20, "it fades out: {half}");
    // Half as much of another colour over it mixes light, not the numbers of the screen.
    run(&mut e, json!({"op": "paint", "color": "#0000ff", "strength": 0.5, "points": [[0, 0, 1]], "radius": 0.5}));
    let top = m.positions.iter().position(|p| p[2] > 0.9999).unwrap();
    let c = paint(&e).unwrap()[top];
    assert!((186..=190).contains(&c[0]) && (186..=190).contains(&c[2]) && c[3] == 255, "{c:?}");
    // A stroke of points is one line without gaps.
    run(&mut e, json!({"op": "paint", "color": "#00ff00", "points": [[1, 0, 0], [0, -1, 0]], "radius": 0.5}));
    assert!(fails(&mut e, json!({"op": "paint", "color": "#00ff00", "points": [[1, 0, 0]]})).contains("radius"));
    // One by one.
    let n = m.positions.len();
    let mut colors = vec![json!("#102030"); n];
    run(&mut e, json!({"op": "set_colors", "colors": colors}));
    assert_eq!(paint(&e).unwrap()[5], [0x10, 0x20, 0x30, 255]);
    colors.pop();
    assert!(fails(&mut e, json!({"op": "set_colors", "colors": colors})).contains("colors"));
    // It goes through a subdivision and to a file and back.
    run(&mut e, json!({"op": "add_modifier", "object": "Ball", "type": "subdivision", "settings": {"levels": 1}}));
    let id = e.scene().by_name("Ball").unwrap().id;
    let fine = e.evaluated(id).unwrap().mesh.clone();
    let c = mesh::colors(&fine).expect("paint after the modifier");
    assert!(c.len() > n * 3 && c.iter().all(|c| *c == [0x10, 0x20, 0x30, 255]));
    let back = file::from_bytes(&file::to_bytes(e.scene()).unwrap()).unwrap();
    assert_eq!(mesh::colors(back.by_name("Ball").unwrap().mesh().unwrap()), paint(&e));
}

#[test]
fn strands_lights_and_world() {
    let mut e = blank();
    let hair = json!({"op": "add_strands", "name": "Hair", "paths": [[[0, 0, 0], [0, 0, 1], [0, 1, 2]], [[1, 0, 0], [1, 0, 1]]],
        "radius": 0.02, "tip": 0.01, "colors": ["#201008", "#402010"]});
    run(&mut e, hair.clone());
    run(&mut e, hair);
    let m = e.scene().by_name("Hair").unwrap().mesh().unwrap().clone();
    assert_eq!((m.verts_num(), m.edges.len(), m.faces_num()), (10, 6, 0), "the second lot joined the first");
    assert_eq!(mesh::radii(&m).unwrap()[..5], [0.02, 0.015, 0.01, 0.02, 0.01]);
    let drawn = draw::strands(&m);
    // Two numbers for each point, and an end after each strand.
    assert_eq!((drawn.count, drawn.points.len(), drawn.order.len()), (4, 10, 24));
    let at = |x: f32, y: f32, z: f32| drawn.points.iter().find(|p| p.pos == [x, y, z]).unwrap();
    assert_eq!((at(0.0, 0.0, 0.0).paint, at(1.0, 0.0, 0.0).paint), ([0x20, 0x10, 0x08, 255], [0x40, 0x20, 0x10, 255]));
    // At the bend it goes half the one way and half the other.
    let bend = at(0.0, 0.0, 1.0).along;
    assert!(bend[1] > 40 && bend[2] > 100, "{bend:?}");
    assert_eq!((drawn.lots[0], drawn.lots[draw::LOTS]), (0, 24));
    run(&mut e, json!({"op": "add", "shape": "cube", "name": "Box"}));
    let no = json!({"op": "add_strands", "name": "Box", "paths": [[[0, 0, 0], [0, 0, 1]]]});
    assert!(fails(&mut e, no).contains("isn't made of strands"));
    // Edges get thick, and thin again.
    run(&mut e, json!({"op": "add_mesh", "name": "Wire", "vertices": [[0, 0, 0], [1, 0, 0]], "edges": [[0, 1]]}));
    run(&mut e, json!({"op": "set_thickness", "object": "Wire", "on": {"all": true}, "radius": 0.1}));
    assert_eq!(draw::strands(e.scene().by_name("Wire").unwrap().mesh().unwrap()).points.len(), 2);

    run(&mut e, json!({"op": "add_light", "kind": "area", "name": "Softbox", "location": [0, 0, 5], "look_at": [0, 0, 0], "size": 3}));
    run(&mut e, json!({"op": "set_light", "object": "Softbox", "power": 250, "size": 2, "look_at": [5, 0, 5]}));
    run(&mut e, json!({"op": "set_world", "background": "#203040", "light": 0.5}));
    run(&mut e, json!({"op": "material", "name": "Skin", "subsurface": 1, "subsurface_radius": 0.1, "bump": 0.3, "hair": true}));
    let back = file::from_bytes(&file::to_bytes(e.scene()).unwrap()).unwrap();
    assert_eq!(back.world, e.scene().world);
    assert_eq!(back.material("Skin"), e.scene().material("Skin"));
    let o = back.by_name("Softbox").unwrap();
    let rooter_core::ObjectKind::Light(l) = &o.kind else { panic!() };
    assert_eq!((l.power, l.size), (250.0, 2.0));
    let way = back.world(o).transform_vector3(glam::Vec3::NEG_Z);
    assert!((way - glam::Vec3::X).length() < 1e-4, "{way}");
    let m = back.by_name("Hair").unwrap().mesh().unwrap();
    assert_eq!(draw::strands(m).points.len(), 10);
}

#[test]
fn a_long_job_is_undone_at_once() {
    let mut e = blank();
    let c = |v: Value| Command::from_json(&v).unwrap();
    let add = |n: &str| [c(json!({"op": "add", "shape": "cube", "name": n}))];
    e.run_part(&add("A"), false).unwrap();
    e.run_part(&add("B"), true).unwrap();
    e.run_part(&add("C"), true).unwrap();
    assert_eq!(e.steps().count(), 1);
    // What a person does in between is a step of its own, and the job goes on in a new one.
    e.run_all(&add("Mine")).unwrap();
    e.run_part(&add("D"), true).unwrap();
    e.run_part(&add("E"), true).unwrap();
    assert_eq!(e.steps().count(), 3);
    assert!(e.undo().is_some());
    let names: Vec<_> = e.scene().objects.iter().map(|o| o.name.clone()).collect();
    assert_eq!(names, ["A", "B", "C", "Mine"]);
    e.undo();
    e.undo();
    assert!(e.scene().objects.is_empty() && !e.is_modified());
    e.redo();
    assert_eq!(e.scene().objects.len(), 3);
}

#[test]
fn pbr_textures_uv_skin_and_decals() {
    let mut e = blank();
    run(&mut e, json!({"op": "add", "shape": "uv_sphere", "name": "Head", "size": 1.0, "segments": 32, "rings": 16}));
    run(&mut e, json!({"op": "uv_unwrap", "object": "Head", "method": "sphere"}));
    run(&mut e, json!({"op": "uv_transform", "object": "Head", "scale": [2.0, 2.0], "rotate": 15.0, "offset": [0.1, 0.0]}));
    assert!(mesh::uvs(e.scene().by_name("Head").unwrap().mesh().unwrap()).is_some());

    // Procedural seamless skin PBR (albedo + normal + roughness) + clearcoat + glass + spot light.
    run(&mut e, json!({"op": "create_skin_pbr", "material": "SkinMat", "color": "#d8a082", "size": 128}));
    run(&mut e, json!({"op": "material", "name": "SkinMat", "objects": ["Head"]}));
    assert!(e.scene().images.len() >= 3, "skin generates albedo, normal, roughness images");
    let sm = e.scene().material("SkinMat").unwrap();
    assert!(sm.color_map.is_some() && sm.normal_map.is_some() && sm.roughness_map.is_some());

    // Paint directly onto texture canvas + project decal.
    run(&mut e, json!({"op": "paint_texture", "object": "Head", "color": "#cc3322", "points": [[0, -0.5, 0], [0.1, -0.48, 0.05]], "radius": 0.05}));
    run(&mut e, json!({"op": "add", "shape": "cube", "name": "GlassBox", "location": [2, 0, 0]}));
    run(&mut e, json!({"op": "uv_unwrap", "object": "GlassBox", "method": "smart"}));
    run(&mut e, json!({"op": "material", "name": "ClearGlass", "color": "#eef6ff", "transmission": 0.92, "ior": 1.52, "roughness": 0.04, "clearcoat": 1.0, "objects": ["GlassBox"]}));
    run(&mut e, json!({"op": "add_light", "kind": "spot", "name": "KeySpot", "location": [0, -3, 3], "look_at": [0, 0, 0], "spot_angle": 42, "spot_blend": 0.35}));
    run(&mut e, json!({"op": "set_world", "exposure": 1.15, "rotation": 45.0}));

    // Round-trip through .rooter binary format.
    let bytes = file::to_bytes(e.scene()).unwrap();
    let back = file::from_bytes(&bytes).unwrap();
    assert_eq!(back.images.len(), e.scene().images.len());
    assert_eq!(back.material("SkinMat"), e.scene().material("SkinMat"));
    assert_eq!(back.material("ClearGlass").unwrap().transmission, 0.92);
    assert_eq!(back.world.exposure, 1.15);

    // Round-trip PBR textures through .glb!
    let glb = std::env::temp_dir().join(format!("rooter-pbr-test-{}.glb", std::process::id()));
    io::export(e.scene(), &glb, false).unwrap();
    let mut imported = Scene::default();
    io::import(&mut imported, &glb).unwrap();
    let _ = std::fs::remove_file(&glb);
    assert!(!imported.images.is_empty(), "glb export+import preserved embedded PBR textures");
}

#[test]
fn curves_loft_and_shrinkwrap() {
    let mut e = blank();
    run(&mut e, json!({"op": "add_curve", "name": "Pipe", "points": [[0, 0, 0], [0.5, 0.5, 0.5], [1, 0, 1], [1.5, -0.5, 1.5]], "radius": 0.08, "sides": 12, "subdivisions": 6}));
    let r = report(&mut e, "Pipe");
    assert!(r.faces > 100 && r.watertight, "swept curve tube is closed: {r:?}");

    run(&mut e, json!({
        "op": "add_loft",
        "name": "Hull",
        "profiles": [
            [[-1, 0, 0], [0, -0.5, 0], [1, 0, 0], [0, 0.5, 0]],
            [[-0.8, 0, 1], [0, -0.4, 1], [0.8, 0, 1], [0, 0.4, 1]],
            [[-0.3, 0, 2], [0, -0.15, 2], [0.3, 0, 2], [0, 0.15, 2]]
        ],
        "closed": true,
        "cap": true
    }));
    assert!(report(&mut e, "Hull").watertight);

    // Shrinkwrap a plane onto a sphere + test scene raycast.
    run(&mut e, json!({"op": "add", "shape": "uv_sphere", "name": "Target", "size": 2.0, "segments": 32, "rings": 16}));
    run(&mut e, json!({"op": "add", "shape": "grid", "name": "Patch", "size": 1.2, "segments": 8, "rings": 8, "location": [0, 0, 2.0]}));
    run(&mut e, json!({"op": "shrinkwrap", "object": "Patch", "target": "Target", "offset": 0.02}));
    let max_z = e.scene().by_name("Patch").unwrap().mesh().unwrap().positions.iter().map(|p| p[2]).fold(f32::MIN, f32::max);
    assert!(max_z < -0.5, "patch projected onto sphere surface (local z around -0.98): {max_z}");

    let hit = rooter_core::shrinkwrap::raycast_scene(e.scene(), glam::Vec3::new(0.0, -4.0, 0.0), glam::Vec3::Y, Some("Patch")).unwrap();
    assert_eq!(hit.object, "Target");
    assert!((hit.distance - 3.0).abs() < 0.05, "ray hit sphere front at ~3.0: {}", hit.distance);
}

#[test]
fn sculpt_brushes_symmetry_mask_and_dyntopo() {
    let mut e = blank();
    run(&mut e, json!({"op": "add", "shape": "uv_sphere", "name": "Clay", "size": 2.0, "segments": 32, "rings": 20}));
    let before_top = e.scene().by_name("Clay").unwrap().mesh().unwrap().positions.iter().map(|p| p[2]).fold(f32::MIN, f32::max);

    // Test Draw with X symmetry on the +X cheek: both +X and -X sides must move equally!
    run(&mut e, json!({"op": "sculpt", "object": "Clay", "brush": "draw", "points": [[0.6, -0.7, 0.2]], "radius": 0.4, "strength": 0.8, "symmetry_x": true}));
    let m = e.scene().by_name("Clay").unwrap().mesh().unwrap();
    let max_x = m.positions.iter().map(|p| p[0]).fold(f32::MIN, f32::max);
    let min_x = m.positions.iter().map(|p| p[0]).fold(f32::MAX, f32::min);
    let max_r = m.positions.iter().map(|p| glam::Vec3::from(*p).length()).fold(0.0f32, f32::max);
    assert!((max_x + min_x).abs() < 0.02, "X symmetry kept mesh symmetric: max_x={max_x}, min_x={min_x}");
    assert!(max_r > 1.02, "draw brush displaced cheek radially outward: max_r={max_r}");

    // Mask top cap and verify Draw cannot move masked vertices.
    run(&mut e, json!({"op": "sculpt", "object": "Clay", "brush": "mask", "points": [[0, 0, 1.0]], "radius": 0.5, "strength": 1.5, "symmetry_x": false}));
    let masked_top = e.scene().by_name("Clay").unwrap().mesh().unwrap().positions.iter().map(|p| p[2]).fold(f32::MIN, f32::max);
    run(&mut e, json!({"op": "sculpt", "object": "Clay", "brush": "draw", "points": [[0, 0, 1.0]], "radius": 0.25, "strength": 1.0, "symmetry_x": false}));
    let after_masked_draw = e.scene().by_name("Clay").unwrap().mesh().unwrap().positions.iter().map(|p| p[2]).fold(f32::MIN, f32::max);
    assert!((after_masked_draw - masked_top).abs() < 0.01, "mask protected top vertices: {masked_top} vs {after_masked_draw}");

    // Clear mask and verify all other brushes + Dyntopo work cleanly.
    run(&mut e, json!({"op": "clear_sculpt_mask", "object": "Clay"}));
    for brush in ["clay", "clay_strips", "inflate", "crease", "pinch", "flatten", "smooth"] {
        run(&mut e, json!({"op": "sculpt", "object": "Clay", "brush": brush, "points": [[0.2, -0.9, 0.1], [0.3, -0.85, 0.25]], "radius": 0.3, "strength": 0.35}));
    }
    run(&mut e, json!({"op": "sculpt", "object": "Clay", "brush": "grab", "points": [[0, 0, 1.0], [0, 0, 1.25]], "radius": 0.35, "strength": 0.8, "symmetry_x": false}));
    let after_grab = e.scene().by_name("Clay").unwrap().mesh().unwrap().positions.iter().map(|p| p[2]).fold(f32::MIN, f32::max);
    assert!(after_grab > before_top + 0.05, "grab pulled top upward: {before_top} -> {after_grab}");

    // Dyntopo local subdivision increases face count locally!
    let faces_before = e.scene().by_name("Clay").unwrap().mesh().unwrap().faces_num();
    run(&mut e, json!({"op": "sculpt", "object": "Clay", "brush": "draw", "points": [[0, -1.0, 0]], "radius": 0.4, "strength": 0.2, "detail_size": 0.08}));
    let faces_after = e.scene().by_name("Clay").unwrap().mesh().unwrap().faces_num();
    assert!(faces_after > faces_before, "dyntopo subdivided locally: {faces_before} -> {faces_after}");
}

#[test]
fn armature_rigging_skinning_and_ik() {
    let mut e = blank();
    run(&mut e, json!({"op": "add", "shape": "cylinder", "name": "Body", "size": 0.5, "height": 1.7, "location": [0, 0, 0.85], "segments": 16}));
    run(&mut e, json!({"op": "subdivide", "object": "Body", "on": {"all": true}, "cuts": 4}));
    run(&mut e, json!({"op": "add_armature", "name": "Rig", "preset": "humanoid", "fit_object": "Body"}));
    run(&mut e, json!({"op": "bind_armature", "object": "Body", "armature": "Rig"}));

    let id = e.scene().by_name("Body").unwrap().id;
    let rest_pos = e.evaluated(id).unwrap().mesh.positions.clone();

    // Pose Spine/Chest and verify the bound mesh actually deforms live!
    run(&mut e, json!({"op": "pose_bone", "armature": "Rig", "bone": "Chest", "rotation": [25, 0, 15]}));
    let posed_pos = e.evaluated(id).unwrap().mesh.positions.clone();
    let max_delta = rest_pos
        .iter()
        .zip(&posed_pos)
        .map(|(a, b)| glam::Vec3::from(*a).distance(glam::Vec3::from(*b)))
        .fold(0.0f32, f32::max);
    assert!(max_delta > 0.02, "posing bound bone deformed mesh: max_delta={max_delta}");

    // Solve 2-bone IK on ForearmL and check bone pose updated!
    run(&mut e, json!({"op": "solve_ik", "armature": "Rig", "bone": "ForearmL", "target": [0.45, -0.35, 1.35]}));
    let rooter_core::ObjectKind::Armature(arm) = &e.scene().by_name("Rig").unwrap().kind else { panic!() };
    let uarm = arm.bones.iter().find(|b| b.name == "UpperArmL").unwrap();
    assert!(glam::Vec3::from(uarm.pose_rotation).length() > 1.0, "IK rotated upper arm");

    // Reset pose restores exact rest mesh!
    run(&mut e, json!({"op": "pose_bone", "armature": "Rig", "reset": true}));
    let reset_pos = e.evaluated(id).unwrap().mesh.positions.clone();
    let err = rest_pos
        .iter()
        .zip(&reset_pos)
        .map(|(a, b)| glam::Vec3::from(*a).distance(glam::Vec3::from(*b)))
        .fold(0.0f32, f32::max);
    assert!(err < 1e-4, "reset pose returned mesh to rest: err={err}");

    // .rooter round-trip keeps Armature + bones!
    let back = file::from_bytes(&file::to_bytes(e.scene()).unwrap()).unwrap();
    let rooter_core::ObjectKind::Armature(arm2) = &back.by_name("Rig").unwrap().kind else { panic!() };
    assert_eq!(arm2.bones.len(), 19);
}
