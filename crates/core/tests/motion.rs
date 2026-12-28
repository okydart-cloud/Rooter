//! Shapes, keys, time and aims, by commands as an agent sends them.

use glam::Vec3;
use rooter_core::command::Command;
use rooter_core::{Editor, Object, Scene, file, shapes};
use serde_json::{Value, json};
use std::sync::Arc;

fn run(e: &mut Editor, v: Value) -> String {
    let c = Command::from_json(&v).unwrap_or_else(|x| panic!("{v}: {x}"));
    assert_eq!(Command::from_json(&c.to_json()).as_ref(), Ok(&c), "{v}");
    e.run(&c).unwrap_or_else(|x| panic!("{v}: {x}"))
}

fn fails(e: &mut Editor, v: Value) -> String {
    let version = e.version;
    let err = Command::from_json(&v).and_then(|c| e.run(&c)).expect_err(&format!("{v} should fail"));
    assert_eq!(e.version, version, "a failed command changed something");
    err
}

fn cube() -> Editor {
    let mut e = Editor::new(Scene::default());
    run(&mut e, json!({"op": "add", "shape": "cube", "name": "C"}));
    e
}

fn object(e: &Editor, name: &str) -> Arc<Object> {
    e.scene().by_name(name).unwrap_or_else(|| panic!("no {name}")).clone()
}

/// The highest point of what is shown.
fn top(e: &mut Editor, name: &str) -> f32 {
    let id = object(e, name).id;
    let (_, hi) = rooter_core::exec::world_bounds(e.scene(), &[id]).unwrap();
    // The one that is kept has to be the same as a new one.
    let kept = e.evaluated(id).unwrap().mesh.clone();
    let world = e.scene().world(&object(e, name));
    let z = kept.positions.iter().map(|p| world.transform_point3((*p).into()).z).fold(f32::MIN, f32::max);
    assert!((z - hi.z).abs() < 1e-5, "{z} and {}", hi.z);
    hi.z
}

fn near(a: f32, b: f32, what: &str) {
    assert!((a - b).abs() < 1e-3, "{what}: {a} is not {b}");
}

/// A cube whose top goes up by 1 with the shape "Up".
fn with_shape() -> Editor {
    let mut e = cube();
    let up: Vec<Value> = object(&e, "C").mesh().unwrap().positions.iter().map(|p| json!([0, 0, if p[2] > 0.0 { 1 } else { 0 }])).collect();
    run(&mut e, json!({"op": "set_shape", "object": "C", "name": "Up", "offsets": up}));
    e
}

#[test]
fn a_shape_turns_on_and_off() {
    let mut e = with_shape();
    near(top(&mut e, "C"), 1.0, "off");
    run(&mut e, json!({"op": "pose", "shapes": {"Up": 0.5}}));
    near(top(&mut e, "C"), 1.5, "half on");
    let shown = e.evaluated(object(&e, "C").id).unwrap().mesh.clone();
    assert_eq!(shapes::names(&shown).count(), 0, "what is shown carries the shapes along for nothing");
    near(object(&e, "C").mesh().unwrap().positions.iter().map(|p| p[2]).fold(f32::MIN, f32::max), 1.0, "the mesh itself");
    run(&mut e, json!({"op": "pose", "shapes": {}, "only": true}));
    near(top(&mut e, "C"), 1.0, "off again");
    let o = object(&e, "C");
    assert!(Arc::ptr_eq(o.mesh().unwrap(), &e.evaluated(o.id).unwrap().mesh), "a copy was made for nothing");
    let err = fails(&mut e, json!({"op": "pose", "shapes": {"Smile": 1}}));
    assert!(err.contains("Up"), "{err}");
    fails(&mut e, json!({"op": "set_shape", "object": "C", "name": "Bad", "offsets": [[0, 0, 1]]}));
    fails(&mut e, json!({"op": "set_shape", "object": "C", "name": "Bad", "vertices": [99], "offsets": [[0, 0, 1]]}));
}

/// A lid goes around the eye and not through it.
#[test]
fn a_shape_can_go_around_a_corner() {
    let mut e = cube();
    let up: Vec<u32> = (0u32..).zip(&object(&e, "C").mesh().unwrap().positions).filter(|(_, p)| p[2] > 0.0).map(|(i, _)| i).collect();
    let all = |d: [f32; 3]| vec![d; up.len()];
    run(&mut e, json!({"op": "set_shape", "object": "C", "name": "Lid", "vertices": up, "offsets": all([0.0, 0.0, 2.0]), "half": all([0.0, 0.0, 3.0])}));
    for (v, z) in [(0.0, 1.0), (0.5, 4.0), (1.0, 3.0), (0.25, 3.0)] {
        run(&mut e, json!({"op": "pose", "shapes": {"Lid": v}}));
        near(top(&mut e, "C"), z, "on the way");
    }
    // It keeps its way under another name, turned, in a file and through modifiers.
    run(&mut e, json!({"op": "pose", "shapes": {}, "only": true}));
    run(&mut e, json!({"op": "rename_shape", "shape": "Lid", "name": "Wink"}));
    run(&mut e, json!({"op": "set_transform", "object": "C", "scale": [1, 1, 2]}));
    run(&mut e, json!({"op": "apply_transform"}));
    run(&mut e, json!({"op": "add_modifier", "object": "C", "type": "mirror", "settings": {"x": true, "merge": false}}));
    run(&mut e, json!({"op": "apply_modifiers", "object": "C"}));
    let mut e = Editor::new(file::from_bytes(&file::to_bytes(e.scene()).unwrap()).unwrap());
    for (v, z) in [(0.5, 8.0), (1.0, 6.0)] {
        run(&mut e, json!({"op": "pose", "objects": ["C"], "shapes": {"Wink": v}}));
        near(top(&mut e, "C"), z, "afterwards");
    }
    run(&mut e, json!({"op": "delete_shape", "object": "C", "name": "Wink"}));
    assert_eq!(object(&e, "C").mesh().unwrap().attributes.iter().filter(|a| a.name.contains("Wink")).count(), 0);
    let err = fails(&mut e, json!({"op": "set_shape", "object": "C", "name": "Bad", "vertices": [0], "offsets": [[0, 0, 1]], "half": [[0, 0, 1], [0, 0, 1]]}));
    assert!(err.starts_with("half:"), "{err}");
}

#[test]
fn edits_carry_shapes_along() {
    let mut e = with_shape();
    run(&mut e, json!({"op": "extrude", "on": {"facing": "top"}, "distance": 1}));
    run(&mut e, json!({"op": "subdivide", "on": {"all": true}, "cuts": 2}));
    run(&mut e, json!({"op": "pose", "shapes": {"Up": 1}}));
    near(top(&mut e, "C"), 3.0, "the extruded top goes up too");
    // Halfway up the old sides are new vertices that go half as far.
    let m = object(&e, "C").mesh().unwrap().clone();
    let d = shapes::offsets(&m, "Up").unwrap();
    assert_eq!(d.len(), m.positions.len());
    for (p, d) in m.positions.iter().zip(d.iter()) {
        near(d[2], ((p[2] + 1.0) / 2.0).clamp(0.0, 1.0), "between");
    }
    // Turning the mesh turns its shapes.
    run(&mut e, json!({"op": "set_transform", "object": "C", "rotation": [0, 90, 0], "scale": [2, 2, 2]}));
    let before = e.evaluated(object(&e, "C").id).unwrap().mesh.clone();
    let w = e.scene().world(&object(&e, "C"));
    run(&mut e, json!({"op": "apply_transform"}));
    let after = e.evaluated(object(&e, "C").id).unwrap().mesh.clone();
    for (a, b) in before.positions.iter().zip(&after.positions) {
        assert!(w.transform_point3((*a).into()).distance((*b).into()) < 1e-4);
    }
}

#[test]
fn a_shape_made_by_hand() {
    let mut e = cube();
    run(&mut e, json!({"op": "begin_shape", "name": "Tall"}));
    fails(&mut e, json!({"op": "begin_shape", "name": "Other"}));
    run(&mut e, json!({"op": "move_elements", "on": {"facing": "top"}, "translate": [0, 0, 2]}));
    near(top(&mut e, "C"), 3.0, "while it is made");
    run(&mut e, json!({"op": "end_shape"}));
    near(top(&mut e, "C"), 3.0, "it is on when it is done");
    run(&mut e, json!({"op": "pose", "shapes": {"Tall": 0}}));
    near(top(&mut e, "C"), 1.0, "the mesh went back");
    // Changed again, and that thrown away.
    run(&mut e, json!({"op": "begin_shape", "name": "Tall"}));
    near(top(&mut e, "C"), 3.0, "it begins from what it was");
    run(&mut e, json!({"op": "move_elements", "on": {"facing": "top"}, "translate": [0, 0, 5]}));
    run(&mut e, json!({"op": "end_shape", "keep": false}));
    near(top(&mut e, "C"), 1.0, "back");
    run(&mut e, json!({"op": "pose", "shapes": {"Tall": 1}}));
    near(top(&mut e, "C"), 3.0, "as it was");
    run(&mut e, json!({"op": "begin_shape", "name": "None"}));
    run(&mut e, json!({"op": "end_shape", "keep": false}));
    assert!(!shapes::has(object(&e, "C").mesh().unwrap(), "None"));
    fails(&mut e, json!({"op": "end_shape"}));
    run(&mut e, json!({"op": "rename_shape", "shape": "Tall", "name": "High"}));
    near(top(&mut e, "C"), 3.0, "renamed and still on");
    run(&mut e, json!({"op": "delete_shape", "name": "High"}));
    near(top(&mut e, "C"), 1.0, "deleted");
}

#[test]
fn applying_modifiers_keeps_shapes() {
    let mut e = with_shape();
    run(&mut e, json!({"op": "add_modifier", "type": "subdivision", "settings": {"levels": 2}}));
    run(&mut e, json!({"op": "pose", "shapes": {"Up": 0.7}}));
    let before = e.evaluated(object(&e, "C").id).unwrap().mesh.clone();
    run(&mut e, json!({"op": "apply_modifiers"}));
    assert!(object(&e, "C").modifiers.is_empty());
    let after = e.evaluated(object(&e, "C").id).unwrap().mesh.clone();
    assert_eq!(before.positions.len(), after.positions.len());
    for (a, b) in before.positions.iter().zip(&after.positions) {
        assert!(Vec3::from(*a).distance((*b).into()) < 1e-4, "{a:?} {b:?}");
    }
}

#[test]
fn values_go_from_key_to_key() {
    let mut e = cube();
    let z = |e: &mut Editor, f: f32| {
        run(e, json!({"op": "set_time", "frame": f}));
        object(e, "C").location.z
    };
    let keys = json!([{"frame": 0, "value": [0, 0, 0]}, {"frame": 10, "value": [0, 0, 1]}, {"frame": 20, "value": [0, 0, 4]}, {"frame": 30, "value": [0, 0, 4]}]);
    run(&mut e, json!({"op": "animate", "what": "location", "keys": keys}));
    for (f, want) in [(-5.0, 0.0), (0.0, 0.0), (10.0, 1.0), (20.0, 4.0), (25.0, 4.0), (30.0, 4.0), (99.0, 4.0)] {
        near(z(&mut e, f), want, &format!("frame {f}"));
    }
    let all: Vec<f32> = (0..=300).map(|i| z(&mut e, i as f32 / 10.0)).collect();
    assert!(all.windows(2).all(|w| w[1] >= w[0] - 1e-5), "it goes back or beyond its keys");
    // Slow at the start, not stopping at frame 10, stopping at 20.
    assert!(all[5] < 0.02 && all[105] - all[95] > 0.1 && all[200] - all[195] < 0.02, "{} {} {}", all[5], all[105] - all[95], all[200] - all[195]);
    run(&mut e, json!({"op": "animate", "what": "location", "replace": true, "keys": [{"frame": 0, "value": [0, 0, 0], "ease": "linear"}, {"frame": 10, "value": [0, 0, 1], "ease": "hold"}, {"frame": 20, "value": [0, 0, 5]}]}));
    for (f, want) in [(3.0, 0.3), (7.5, 0.75), (10.0, 1.0), (19.9, 1.0), (20.0, 5.0)] {
        near(z(&mut e, f), want, &format!("frame {f}"));
    }
    for v in [
        json!({"op": "animate", "what": "location", "keys": [{"frame": 0, "value": 3}]}),
        json!({"op": "animate", "what": "weight", "keys": [{"frame": 0, "value": 3}]}),
        json!({"op": "animate", "what": "power", "keys": [{"frame": 0, "value": 3}]}),
        json!({"op": "animate", "what": "location", "keys": []}),
        json!({"op": "animate", "what": "shape:Smile", "keys": [{"frame": 0, "value": 1}]}),
    ] {
        fails(&mut e, v);
    }
}

#[test]
fn a_change_of_something_animated_is_kept() {
    let mut e = cube();
    run(&mut e, json!({"op": "animate", "what": "location", "keys": [{"frame": 0, "value": [0, 0, 0]}]}));
    run(&mut e, json!({"op": "set_time", "frame": 10}));
    run(&mut e, json!({"op": "transform", "translate": [2, 0, 0]}));
    let o = object(&e, "C");
    assert_eq!(o.anim.len(), 1, "keys for what was not changed: {:?}", o.anim);
    assert_eq!(o.anim[0].keys.len(), 2);
    run(&mut e, json!({"op": "set_time", "frame": 0}));
    near(object(&e, "C").location.x, 0.0, "at the start");
    run(&mut e, json!({"op": "set_time", "frame": 10}));
    near(object(&e, "C").location.x, 2.0, "at frame 10");
    // Changed there again, it is the same key.
    run(&mut e, json!({"op": "set_transform", "object": "C", "location": [3, 0, 0]}));
    assert_eq!(object(&e, "C").anim[0].keys.len(), 2);
    // What has no keys stays free.
    run(&mut e, json!({"op": "set_transform", "object": "C", "rotation": [0, 0, 40]}));
    run(&mut e, json!({"op": "set_time", "frame": 0}));
    near(object(&e, "C").rotation.z, 40.0, "not animated");
    // A preview, as while something is dragged, is on top of the time.
    let c = Command::from_json(&json!({"op": "transform", "translate": [0, 5, 0]})).unwrap();
    e.preview(&[c]).unwrap();
    near(object(&e, "C").location.y, 5.0, "dragged");
    e.end_live();
    near(object(&e, "C").location.y, 0.0, "let go of");
}

#[test]
fn going_to_a_frame_is_no_step() {
    let mut e = cube();
    run(&mut e, json!({"op": "animate", "what": "location", "keys": [{"frame": 0, "value": [0, 0, 0]}, {"frame": 30, "value": [3, 0, 0]}]}));
    e.mark_saved();
    let steps = e.steps().count();
    run(&mut e, json!({"op": "set_time", "frame": 30}));
    assert_eq!(e.steps().count(), steps);
    assert!(!e.is_modified());
    near(object(&e, "C").location.x, 3.0, "there");
    run(&mut e, json!({"op": "set_time", "end": 60, "fps": 24}));
    assert!(e.is_modified());
    assert_eq!((e.scene().clock.end, e.scene().clock.fps, e.scene().clock.frame), (60.0, 24.0, 30.0));
    fails(&mut e, json!({"op": "set_time", "start": 60, "end": 60}));
    fails(&mut e, json!({"op": "set_time", "fps": 0}));
}

#[test]
fn a_figure_moves_together() {
    let mut e = with_shape();
    run(&mut e, json!({"op": "duplicate"}));
    run(&mut e, json!({"op": "rename", "object": "C.001", "name": "Lashes"}));
    run(&mut e, json!({"op": "duplicate"}));
    run(&mut e, json!({"op": "rename", "object": "Lashes.001", "name": "Stranger"}));
    run(&mut e, json!({"op": "set_parent", "objects": ["Lashes"], "parent": "C"}));
    run(&mut e, json!({"op": "pose", "objects": ["C"], "shapes": {"Up": 1}}));
    assert_eq!(["C", "Lashes", "Stranger"].map(|n| object(&e, n).shape("Up")), [1.0, 1.0, 0.0]);
    run(&mut e, json!({"op": "animate", "objects": ["Lashes"], "what": "shape:Up", "keys": [{"frame": 0, "value": 0}, {"frame": 5, "value": 1}, {"frame": 10, "value": 0}]}));
    for (f, want) in [(0, 0.0), (5, 1.0), (10, 0.0)] {
        run(&mut e, json!({"op": "set_time", "frame": f}));
        assert_eq!(["C", "Lashes", "Stranger"].map(|n| object(&e, n).shape("Up")), [want, want, 0.0], "frame {f}");
    }
    run(&mut e, json!({"op": "key", "objects": ["C"]}));
    let what = |n: &str| object(&e, n).anim.iter().map(|c| c.what.to_string()).collect::<Vec<_>>().join(" ");
    assert_eq!(what("C"), "shape:Up location rotation scale");
    assert_eq!(what("Lashes"), "shape:Up", "what moves with its parent needs no place of its own");
    run(&mut e, json!({"op": "delete_keys", "objects": ["C"], "what": ["shape:Up"], "from": 1}));
    assert_eq!(object(&e, "Lashes").anim[0].keys.len(), 1);
    run(&mut e, json!({"op": "delete_keys", "objects": ["C"]}));
    assert!(object(&e, "Lashes").anim.is_empty() && object(&e, "C").anim.is_empty());
    fails(&mut e, json!({"op": "delete_keys", "objects": ["C"]}));
}

#[test]
fn keys_move_in_time() {
    let mut e = cube();
    let frames = |e: &Editor| object(e, "C").anim[0].keys.iter().map(|k| k.frame).collect::<Vec<_>>();
    let keys: Vec<Value> = [0, 10, 20].iter().map(|f| json!({"frame": f, "value": [f, 0, 0]})).collect();
    run(&mut e, json!({"op": "animate", "what": "location", "keys": keys}));
    run(&mut e, json!({"op": "move_keys", "by": 5}));
    assert_eq!(frames(&e), [5.0, 15.0, 25.0]);
    run(&mut e, json!({"op": "move_keys", "from": 10, "to": 20, "by": 2}));
    assert_eq!(frames(&e), [5.0, 17.0, 25.0]);
    run(&mut e, json!({"op": "move_keys", "stretch": 2}));
    assert_eq!(frames(&e), [5.0, 29.0, 45.0]);
    run(&mut e, json!({"op": "move_keys", "by": 100, "copy": true}));
    assert_eq!(frames(&e), [5.0, 29.0, 45.0, 105.0, 129.0, 145.0]);
    assert_eq!(object(&e, "C").anim[0].keys[4].value, [10.0, 0.0, 0.0]);
}

#[test]
fn eyes_follow() {
    let mut e = Editor::new(Scene::default());
    for v in [
        json!({"op": "add", "shape": "uv_sphere", "name": "Eye", "location": [0, 0, 5]}),
        json!({"op": "add_empty", "name": "Fly", "location": [3, -4, 5]}),
        json!({"op": "aim_at", "objects": ["Eye"], "target": "Fly"}),
    ] {
        run(&mut e, v);
    }
    let front = |e: &Editor, n: &str, axis: Vec3| e.scene().world(&object(e, n)).transform_vector3(axis).normalize();
    let to = |e: &Editor, n: &str| {
        let at = |n: &str| e.scene().world(&object(e, n)).w_axis.truncate();
        (at("Fly") - at(n)).normalize()
    };
    assert!(front(&e, "Eye", Vec3::NEG_Y).distance(to(&e, "Eye")) < 1e-5);
    run(&mut e, json!({"op": "transform", "objects": ["Fly"], "translate": [-6, 0, 2]}));
    assert!(front(&e, "Eye", Vec3::NEG_Y).distance(to(&e, "Eye")) < 1e-5);
    // Under a parent that turns, too.
    run(&mut e, json!({"op": "add_empty", "name": "Head", "location": [0, 1, 4]}));
    run(&mut e, json!({"op": "set_parent", "objects": ["Eye"], "parent": "Head"}));
    assert_eq!(object(&e, "Eye").rotation, Vec3::ZERO, "its own rotation is not that of the aim");
    run(&mut e, json!({"op": "set_transform", "object": "Head", "rotation": [10, 20, 60]}));
    assert!(front(&e, "Eye", Vec3::NEG_Y).distance(to(&e, "Eye")) < 1e-5);
    // Not further than it can.
    run(&mut e, json!({"op": "set_transform", "object": "Head", "rotation": [0, 0, 0]}));
    run(&mut e, json!({"op": "set_transform", "object": "Fly", "location": [50, 0, 5]}));
    run(&mut e, json!({"op": "aim_at", "objects": ["Eye"], "target": "Fly", "limit": 30}));
    let angle = front(&e, "Eye", Vec3::NEG_Y).angle_between(Vec3::NEG_Y).to_degrees();
    near(angle, 30.0, "the limit");
    // Moving the eye leaves its own rotation alone.
    run(&mut e, json!({"op": "transform", "objects": ["Eye"], "translate": [0, 0, 1]}));
    assert!(object(&e, "Eye").rotation.length() < 1e-3);
    // A camera stays upright.
    run(&mut e, json!({"op": "add_camera", "name": "Cam", "location": [5, -9, 8]}));
    run(&mut e, json!({"op": "aim_at", "objects": ["Cam"], "target": "Fly"}));
    assert!(front(&e, "Cam", Vec3::NEG_Z).distance(to(&e, "Cam")) < 1e-4);
    near(front(&e, "Cam", Vec3::X).z, 0.0, "level");
    // Names that change, copies, and no loops.
    run(&mut e, json!({"op": "rename", "object": "Fly", "name": "Bee"}));
    assert_eq!(object(&e, "Eye").aim.as_ref().unwrap().at, "Bee");
    fails(&mut e, json!({"op": "aim_at", "objects": ["Eye"], "target": "Eye"}));
    fails(&mut e, json!({"op": "set_parent", "objects": ["Bee"], "parent": "Eye"}));
    run(&mut e, json!({"op": "add_empty", "name": "Nose"}));
    run(&mut e, json!({"op": "set_parent", "objects": ["Nose"], "parent": "Eye"}));
    fails(&mut e, json!({"op": "aim_at", "objects": ["Eye"], "target": "Nose"}));
    run(&mut e, json!({"op": "duplicate", "objects": ["Eye", "Bee"], "offset": [100, 0, 0]}));
    assert_eq!(object(&e, "Eye.001").aim.as_ref().unwrap().at, "Bee.001");
    run(&mut e, json!({"op": "aim_at", "objects": ["Eye"]}));
    assert!(front(&e, "Eye", Vec3::NEG_Y).distance(Vec3::NEG_Y) < 1e-3);
    // One whose target is gone looks ahead.
    run(&mut e, json!({"op": "delete", "objects": ["Bee.001"]}));
    assert!(front(&e, "Eye.001", Vec3::NEG_Y).distance(Vec3::NEG_Y) < 1e-3);
}

#[test]
fn files_keep_the_movement() {
    let mut e = with_shape();
    for v in [
        json!({"op": "add_empty", "name": "Fly", "location": [3, -4, 5]}),
        json!({"op": "aim_at", "objects": ["C"], "target": "Fly", "limit": 45}),
        json!({"op": "animate", "objects": ["C"], "what": "shape:Up", "keys": [{"frame": 0, "value": 0.25}, {"frame": 8.5, "value": 1, "ease": "hold"}]}),
        json!({"op": "add_light", "kind": "point", "name": "L"}),
        json!({"op": "animate", "objects": ["L"], "what": "color", "keys": [{"frame": 0, "value": "#ff0000"}, {"frame": 9, "value": [0, 0, 1]}]}),
        json!({"op": "set_time", "frame": 4, "end": 90, "fps": 25}),
    ] {
        run(&mut e, v);
    }
    let back = file::from_bytes(&file::to_bytes(e.scene()).unwrap()).unwrap();
    assert_eq!(back.clock, e.scene().clock);
    for o in &e.scene().objects {
        let n = back.by_name(&o.name).unwrap();
        assert_eq!((&n.shapes, &n.aim, &n.anim), (&o.shapes, &o.aim, &o.anim), "{}", o.name);
        assert_eq!(back.world(n), e.scene().world(o));
        if let (Some(a), Some(b)) = (o.mesh(), n.mesh()) {
            assert_eq!(shapes::offsets(a, "Up"), shapes::offsets(b, "Up"));
        }
    }
    assert!(object(&e, "C").shape("Up") > 0.25);
}
