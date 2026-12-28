//! Drives the real window with a simulated mouse and keyboard, off the screen. With `ROOTER_SHOTS` set
//! to a folder it leaves pictures there of what a person would see.

use egui::{Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, TouchPhase, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use glam::Vec3;
use rooter_app::app::App;
use rooter_core::mesh::Selection;
use rooter_core::scene::{Mode, SelectMode};
use rooter_core::{Object, ObjectKind};
use serde_json::json;
use std::sync::Arc;

const NONE: Modifiers = Modifiers::NONE;
const CTRL: Modifiers = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
const SHIFT: Modifiers = Modifiers::SHIFT;

struct Win {
    h: Harness<'static, App>,
}

impl Win {
    fn new() -> Self {
        let h = Harness::builder()
            .with_size(vec2(1280.0, 800.0))
            .with_max_steps(12)
            .wgpu_setup(rooter_app::gpu_setup())
            .build_eframe(|cc| App::new(cc));
        let mut w = Self { h };
        w.settle();
        w
    }

    fn settle(&mut self) {
        self.h.run_ok();
    }

    fn app(&self) -> &App {
        self.h.state()
    }

    fn object(&self, name: &str) -> Arc<Object> {
        let scene = self.app().editor.scene();
        let all: Vec<&str> = scene.objects.iter().map(|o| o.name.as_str()).collect();
        Arc::clone(scene.by_name(name).unwrap_or_else(|| panic!("no {name} in {all:?}")))
    }

    fn faces(&self, name: &str) -> usize {
        self.object(name).mesh().unwrap().faces_num()
    }

    fn steps(&self) -> usize {
        self.app().editor.steps().count()
    }

    fn selected(&self) -> Vec<String> {
        self.app().editor.scene().objects.iter().filter(|o| o.selected).map(|o| o.name.clone()).collect()
    }

    /// Vertices, edges and faces selected in the mesh being edited.
    fn elements(&self) -> [usize; 3] {
        let scene = self.app().editor.scene();
        Selection::of(scene.editing().expect("edit mode").mesh().unwrap()).counts()
    }

    /// Where the middle of the selected elements is.
    fn middle(&self) -> [f32; 3] {
        let scene = self.app().editor.scene();
        let o = scene.editing().expect("edit mode");
        let m = o.mesh().unwrap();
        let c = rooter_core::edit::selection_center(m, &Selection::of(m), scene.world(o)).expect("something selected");
        c.to_array().map(|x| (x * 100.0).round() / 100.0 + 0.0)
    }

    /// Where a point of the scene is on the screen.
    fn at(&self, p: [f32; 3]) -> Pos2 {
        let a = self.app();
        let size = glam::Vec2::new(a.view_rect.width(), a.view_rect.height());
        let v = a.eye.seen(a.editor.scene()).project(Vec3::from(p), size).expect("in view");
        a.view_rect.min + vec2(v.x, v.y)
    }

    fn hover(&mut self, p: Pos2) {
        self.h.event(Event::PointerMoved(p));
        self.settle();
    }

    fn button(&mut self, pos: Pos2, button: PointerButton, pressed: bool, modifiers: Modifiers) {
        // As winit does it, the modifiers are known before the button.
        self.h.event(Event::ModifiersChanged(modifiers));
        self.h.event(Event::PointerButton { pos, button, pressed, modifiers });
        self.h.step();
    }

    fn click_with(&mut self, p: Pos2, button: PointerButton, m: Modifiers) {
        self.hover(p);
        self.button(p, button, true, m);
        self.button(p, button, false, m);
        self.h.event(Event::ModifiersChanged(NONE));
        self.settle();
    }

    fn click(&mut self, p: Pos2) {
        self.click_with(p, PointerButton::Primary, NONE);
    }

    fn drag_with(&mut self, from: Pos2, to: Pos2, button: PointerButton, m: Modifiers) {
        self.hover(from);
        self.button(from, button, true, m);
        for i in 1..=8 {
            self.h.event(Event::PointerMoved(from + (to - from) * (i as f32 / 8.0)));
            self.h.step();
        }
        self.button(to, button, false, m);
        self.h.event(Event::ModifiersChanged(NONE));
        self.settle();
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.drag_with(from, to, PointerButton::Primary, NONE);
    }

    fn key(&mut self, m: Modifiers, k: Key) {
        self.h.key_press_modifiers(m, k);
        self.settle();
    }

    fn keys(&mut self, keys: &[Key]) {
        keys.iter().for_each(|k| self.key(NONE, *k));
    }

    fn text(&mut self, t: &str) {
        self.h.event(Event::Text(t.into()));
        self.settle();
    }

    fn wheel(&mut self, lines: f32) {
        self.h.event(Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0.0, lines),
            phase: TouchPhase::Move,
            source: MouseWheelSource::Wheel,
            modifiers: NONE,
        });
        self.settle();
    }

    fn press(&mut self, label: &str) {
        let r = self.h.get_by_label(label).rect();
        self.click(r.center());
    }

    fn no_error(&self) {
        assert_eq!(self.app().error(), None);
    }

    fn shot(&mut self, name: &str) {
        let Ok(dir) = std::env::var("ROOTER_SHOTS") else { return };
        self.h.render().unwrap().save(format!("{dir}/{name}.png")).unwrap();
    }
}

#[test]
fn opens_and_rests() {
    let mut w = Win::new();
    w.shot("01-start");
    assert_eq!(w.selected(), ["Cube"]);
    let n = w.app().renders;
    w.h.run_steps(10);
    assert_eq!(w.app().renders, n, "nothing changed, so nothing is drawn again");
    w.hover(pos2(500.0, 400.0));
    w.hover(pos2(560.0, 300.0));
    assert_eq!(w.app().renders, n, "moving the mouse doesn't draw the scene again");
}

#[test]
fn moves_with_a_handle() {
    let mut w = Win::new();
    let from = w.at([0.0, 0.0, 0.0]);
    let along = w.at([1.0, 0.0, 0.0]) - from;
    let on_arrow = from + along.normalized() * 60.0;
    w.hover(on_arrow);
    w.shot("02-handle");
    w.drag(on_arrow, on_arrow + along);
    let o = w.object("Cube");
    assert!((o.location.x - 1.0).abs() < 0.12 && o.location.y == 0.0 && o.location.z == 0.0, "{}", o.location);
    assert_eq!(w.steps(), 1);
    w.shot("03-moved");
    w.key(CTRL, Key::Z);
    assert_eq!(w.object("Cube").location, Vec3::ZERO);
    w.key(CTRL, Key::Y);
    assert!(w.object("Cube").location.x > 0.8);
}

#[test]
fn keys_do_what_blenders_do() {
    let mut w = Win::new();
    let middle = w.at([0.0, 0.0, 0.0]);
    w.hover(middle + vec2(150.0, 40.0));
    w.keys(&[Key::G, Key::X]);
    w.text("2");
    w.text(".5");
    w.shot("04-typed");
    w.key(NONE, Key::Enter);
    assert_eq!(w.object("Cube").location, Vec3::new(2.5, 0.0, 0.0));
    w.keys(&[Key::R, Key::Z]);
    w.text("45");
    w.key(NONE, Key::Enter);
    assert!((w.object("Cube").rotation.z - 45.0).abs() < 1e-3);
    w.key(NONE, Key::S);
    w.text("2");
    w.key(NONE, Key::Enter);
    assert!((w.object("Cube").scale - Vec3::splat(2.0)).length() < 1e-4);
    assert_eq!(w.steps(), 3);
    // Moving and letting go of it again.
    w.key(NONE, Key::G);
    w.hover(middle + vec2(-100.0, 90.0));
    assert_ne!(w.object("Cube").location, Vec3::new(2.5, 0.0, 0.0), "shown while it moves");
    w.key(NONE, Key::Escape);
    assert_eq!(w.object("Cube").location, Vec3::new(2.5, 0.0, 0.0));
    assert_eq!(w.steps(), 3);
    // A click ends a movement and selects nothing.
    w.key(NONE, Key::G);
    w.hover(middle + vec2(-200.0, 200.0));
    w.click(middle + vec2(-210.0, 210.0));
    assert_eq!((w.steps(), w.selected()), (4, vec!["Cube".to_owned()]));
    w.key(SHIFT, Key::D);
    w.text("3");
    w.key(NONE, Key::Enter);
    assert_eq!(w.selected(), ["Cube.001"]);
    w.key(NONE, Key::X);
    assert!(w.app().editor.scene().by_name("Cube.001").is_none());
    w.no_error();
}

#[test]
fn selects_objects() {
    let mut w = Win::new();
    w.press("Sphere");
    assert_eq!(w.selected(), ["Sphere"]);
    let place = w.object("Sphere").location;
    assert_eq!(place, Vec3::new(3.0, 0.0, 0.0), "beside the cube and not in it");
    w.click(w.at([-0.5, 0.0, 0.5]));
    assert_eq!(w.selected(), ["Cube"]);
    let sphere = w.at([3.0, 0.0, 0.5]);
    w.click_with(sphere, PointerButton::Primary, SHIFT);
    assert_eq!(w.selected(), ["Cube", "Sphere"]);
    let empty = w.app().view_rect.left_bottom() + vec2(300.0, -30.0);
    w.click(empty);
    assert!(w.selected().is_empty());
    w.shot("05-none");
    let r = w.app().view_rect;
    w.hover(r.left_top() + vec2(30.0, 40.0));
    w.drag(r.left_top() + vec2(30.0, 40.0), r.right_bottom() - vec2(30.0, 30.0));
    assert!(w.selected().contains(&"Cube".to_owned()) && w.selected().contains(&"Sphere".to_owned()));
    w.no_error();
}

#[test]
fn edits_a_mesh() {
    let mut w = Win::new();
    w.hover(w.at([0.0, 0.0, 0.0]));
    w.keys(&[Key::Tab, Key::Num3]);
    assert_eq!((w.app().editor.scene().mode, w.app().editor.scene().select_mode), (Mode::Edit, SelectMode::Face));
    w.click(w.at([0.2, 0.1, 1.0]));
    assert_eq!(w.elements(), [4, 4, 1]);
    w.shot("06-face");
    w.key(NONE, Key::E);
    w.text("1");
    w.key(NONE, Key::Enter);
    assert_eq!(w.faces("Cube"), 10);
    assert_eq!(w.middle(), [0.0, 0.0, 2.0], "Enter ends the movement and doesn't click what is under the mouse");
    let top = w.object("Cube").mesh().unwrap().positions.iter().map(|p| p[2]).fold(0.0, f32::max);
    assert!((top - 2.0).abs() < 1e-5, "{top}");
    w.key(NONE, Key::I);
    w.text("0.3");
    w.key(NONE, Key::Enter);
    assert_eq!(w.faces("Cube"), 14);
    w.key(NONE, Key::E);
    w.text("-0.6");
    w.key(NONE, Key::Enter);
    assert_eq!(w.faces("Cube"), 18);
    assert_eq!(w.middle(), [0.0, 0.0, 1.4]);
    w.shot("07-extruded");
    // Edges: a bevel.
    w.key(NONE, Key::Num2);
    w.click(w.at([1.0, -1.0, 0.0]));
    assert_eq!(w.elements()[1], 1);
    let n = w.faces("Cube");
    w.key(CTRL, Key::B);
    w.text("0.4");
    w.key(NONE, Key::Enter);
    assert!(w.faces("Cube") > n, "beveled");
    w.shot("08-bevel");
    w.key(NONE, Key::Tab);
    assert_eq!(w.app().editor.scene().mode, Mode::Object);
    w.no_error();
}

#[test]
fn cuts_a_loop() {
    let mut w = Win::new();
    w.hover(w.at([0.0, 0.0, 0.0]));
    w.key(NONE, Key::Tab);
    w.key(CTRL, Key::R);
    assert_eq!(w.app().loop_cuts, Some(1));
    let edge = w.at([1.0, -1.0, 0.1]);
    w.hover(edge);
    w.shot("09-loop");
    w.click(edge);
    assert!(w.app().drag.is_some(), "now it slides");
    // Sliding up moves the cut up.
    w.hover(edge - vec2(0.0, 60.0));
    w.shot("10-slide");
    w.click(edge - vec2(0.0, 60.0));
    assert_eq!(w.faces("Cube"), 10);
    let m = w.object("Cube").mesh().unwrap().clone();
    let cut: Vec<f32> = m.positions.iter().map(|p| p[2]).filter(|z| z.abs() < 0.99).collect();
    assert_eq!(cut.len(), 4);
    assert!(cut.iter().all(|z| (0.2..0.98).contains(z)), "{cut:?}");
    // More than one with the wheel.
    w.key(CTRL, Key::R);
    w.hover(w.at([1.0, 0.0, 1.0]));
    w.wheel(1.0);
    w.wheel(1.0);
    assert_eq!(w.app().loop_cuts, Some(3));
    w.click(w.at([1.0, 0.0, 1.0]));
    assert_eq!(w.app().drag.as_ref().map(|d| d.op), None);
    assert!(w.faces("Cube") > 20, "{}", w.faces("Cube"));
    w.shot("11-cuts");
    w.no_error();
}

#[test]
fn looks_around() {
    let mut w = Win::new();
    let before = w.app().eye.view;
    let c = w.app().view_rect.center();
    w.drag_with(c, c + vec2(100.0, 40.0), PointerButton::Middle, NONE);
    let v = w.app().eye.view;
    assert!(v.azimuth != before.azimuth && v.elevation > before.elevation, "{v:?}");
    w.drag_with(c, c + vec2(80.0, 0.0), PointerButton::Secondary, SHIFT);
    assert_ne!(w.app().eye.view.target, v.target, "shifted");
    assert!(w.h.query_by_label("Join").is_none(), "a drag with the right button opens no menu");
    let far = w.app().eye.view.distance;
    w.hover(c);
    w.wheel(2.0);
    assert!(w.app().eye.view.distance < far);
    w.key(NONE, Key::Num1);
    assert_eq!((w.app().eye.view.azimuth, w.app().eye.view.elevation, w.app().eye.view.ortho), (0.0, 0.0, true));
    w.key(NONE, Key::Home);
    w.shot("12-front");
    w.key(NONE, Key::Num0);
    assert_eq!(w.app().eye.camera.as_deref(), Some("Camera"));
    w.shot("13-camera");
    w.drag_with(c, c + vec2(50.0, 0.0), PointerButton::Middle, NONE);
    assert_eq!(w.app().eye.camera, None, "turning leaves the camera");
    assert_eq!(w.steps(), 0, "looking around is nothing to undo");
    // The ball: its Z end looks from above.
    let ball = w.app().view_rect.right_top() + vec2(-58.0, 58.0);
    let v = w.app().eye.view;
    let z = ball + vec2(Vec3::Z.dot(v.right()), -Vec3::Z.dot(v.up())) * 36.0;
    w.click(z);
    assert_eq!(w.app().eye.view.elevation, 90.0);
}

#[test]
fn menus_and_panels() {
    let mut w = Win::new();
    w.press("Add");
    w.shot("14-add-menu");
    let torus = w.h.get_by_label_contains("Torus").rect().center();
    w.click(torus);
    w.no_error();
    assert_eq!(w.selected(), ["Torus"]);
    w.shot("15-torus");
    // Right click on something selects it and opens its menu.
    let at = w.at([-0.5, 0.0, 0.5]);
    w.click_with(at, PointerButton::Secondary, NONE);
    assert_eq!(w.selected(), ["Cube"]);
    w.shot("16-context");
    let duplicate = w.h.get_by_label("Duplicate Shift+D").rect().center();
    w.click(duplicate);
    assert!(w.app().drag.is_some(), "the copy follows the mouse");
    assert!(w.h.query_by_label("Duplicate Shift+D").is_none(), "the menu is gone");
    w.key(NONE, Key::X);
    w.text("-4");
    w.key(NONE, Key::Enter);
    assert_eq!(w.object("Cube.001").location, Vec3::new(-4.0, 0.0, 0.0));
    // A menu closes without doing anything.
    let n = w.steps();
    w.click_with(at, PointerButton::Secondary, NONE);
    w.key(NONE, Key::Escape);
    assert!(w.h.query_by_label("Duplicate Shift+D").is_none(), "Escape closes the menu");
    w.click_with(at, PointerButton::Secondary, NONE);
    w.key(NONE, Key::Escape);
    assert!(w.steps() <= n + 1);
    // The adjust panel changes the last step in place.
    w.press("Cylinder");
    let n = w.steps();
    let sides = w.h.get_by_label("Sides").rect().center();
    w.click(sides);
    w.key(CTRL, Key::A);
    w.text("6");
    w.key(NONE, Key::Enter);
    assert_eq!(w.faces("Cylinder"), 8, "six sides and two ends");
    assert_eq!(w.steps(), n, "no step more");
    let at = w.at(w.object("Cylinder").location.to_array());
    assert!(w.app().view_rect.contains(at), "what is new can be seen");
    w.shot("24-adjusted");
    w.no_error();
}

#[test]
fn camera_light_and_material_panels() {
    let mut w = Win::new();
    w.press("New");
    assert_eq!(w.object("Cube").materials, ["Material"]);
    w.shot("17-material");
    w.press("Add modifier");
    w.shot("18-modifiers");
    let bevel = w.h.get_by_label("Bevel").rect().center();
    w.click(bevel);
    assert_eq!(w.object("Cube").modifiers.len(), 1);
    w.shot("19-bevel-modifier");
    w.press("Light");
    assert!(matches!(w.object("Light").kind, ObjectKind::Light(_)));
    assert_eq!(w.selected(), ["Light"]);
    w.shot("20-light");
    w.press("Rendered");
    w.shot("21-rendered");
    w.no_error();
}

#[test]
fn keys_page_and_search() {
    let mut w = Win::new();
    w.key(NONE, Key::F1);
    w.shot("22-keys");
    w.key(NONE, Key::F1);
    w.key(NONE, Key::F3);
    w.text("wire");
    w.shot("23-search");
    w.key(NONE, Key::Escape);
    w.key(NONE, Key::F3);
    w.text("tor");
    w.key(NONE, Key::Enter);
    assert_eq!(w.selected(), ["Torus"]);
    w.no_error();
}

/// A rendered picture gets better while nothing changes, and then the graphics card rests.
#[test]
fn renders_until_it_is_done() {
    let mut w = Win::new();
    w.h.state_mut().editor.run(&command(json!({"op": "add_light", "kind": "area", "location": [-3, -4, 4], "look_at": [0, 0, 0], "size": 3}))).unwrap();
    w.h.state_mut().eye.shading = rooter_render::Shading::Rendered;
    w.h.step();
    assert!(!w.app().is_calm(), "there is more to come");
    let quick = w.h.render().unwrap();
    let n = w.app().renders;
    let mut frames = 0;
    while !w.app().is_calm() {
        w.h.step();
        frames += 1;
        assert!(frames < 200, "it never ends");
    }
    assert_eq!(w.app().renders, n, "the scene itself isn't drawn anew for it");
    let done = w.h.render().unwrap();
    let differ = quick.pixels().zip(done.pixels()).filter(|(a, b)| a.0.iter().zip(b.0).any(|(x, y)| x.abs_diff(y) > 3)).count();
    assert!(differ > 5_000, "{differ}");
    w.shot("20-rendered");
    w.h.run_steps(3);
    assert!(w.app().is_calm());
    // With nothing selected the surroundings can be set.
    w.click(w.app().view_rect.left_bottom() + vec2(300.0, -30.0));
    w.h.get_by_label("Background");
    w.shot("21-surroundings");
}

#[test]
fn strands_can_be_clicked() {
    let mut w = Win::new();
    let c = command(json!({"op": "add_strands", "name": "Wire", "paths": [[[2, 0, 0], [2.5, 0, 1], [3, 0, 1]]], "radius": 0.03}));
    w.h.state_mut().editor.run(&c).unwrap();
    w.settle();
    w.click(w.at([-0.5, 0.0, 0.5]));
    assert_eq!(w.selected(), ["Cube"]);
    w.click(w.at([2.25, 0.0, 0.5]));
    assert_eq!(w.selected(), ["Wire"]);
    w.shot("22-wire");
}

/// Keys by hand, playing, and the strip with the time.
#[test]
fn moves_in_time() {
    let mut w = Win::new();
    w.hover(w.at([0.0, 0.0, 0.0]));
    w.key(NONE, Key::K);
    w.no_error();
    let time = w.h.get_by_label("Time").rect();
    // Sixty frames on, by a click on the strip.
    let at = |f: f32| pos2(time.left() + 10.0 + (time.width() - 20.0) * f / 150.0, time.top() + 5.0);
    w.click(at(60.0));
    assert_eq!(w.app().editor.scene().clock.frame, 60.0);
    let steps = w.steps();
    w.hover(w.at([0.0, 0.0, 0.0]));
    w.keys(&[Key::G, Key::Z]);
    w.text("3");
    w.key(NONE, Key::Enter);
    assert_eq!(w.steps(), steps + 1, "the key comes with the movement");
    let keys = |w: &Win| -> Vec<f32> { rooter_core::anim::frames(w.app().editor.scene(), |_| true) };
    assert_eq!(keys(&w), [0.0, 60.0]);
    w.shot("30-keys");
    w.click(at(30.0));
    let half = w.object("Cube").location.z;
    assert!((half - 1.5).abs() < 0.01, "{half}");
    // Frame by frame and from key to key.
    w.hover(w.at([0.0, 0.0, 0.0]));
    w.key(NONE, Key::ArrowRight);
    assert_eq!(w.app().editor.scene().clock.frame, 31.0);
    w.key(NONE, Key::ArrowUp);
    assert_eq!(w.app().editor.scene().clock.frame, 60.0);
    w.key(NONE, Key::ArrowDown);
    assert_eq!(w.app().editor.scene().clock.frame, 0.0);
    // The key of frame 60 goes to frame 90.
    let low = |f: f32| pos2(at(f).x, time.bottom() - 7.0);
    w.drag(low(60.0), low(90.0));
    assert_eq!(keys(&w), [0.0, 90.0]);
    assert_eq!(w.app().editor.scene().clock.frame, 0.0, "dragging a key doesn't go anywhere");
    // Playing goes on by itself and stops on demand.
    w.hover(w.at([0.0, 0.0, 0.0]));
    w.h.key_press(Key::Space);
    let mut seen = Vec::new();
    // Each step is a quarter of a second. It must not come as far as the key at 90.
    for _ in 0..11 {
        w.h.step();
        seen.push(w.app().editor.scene().clock.frame);
    }
    assert!(w.app().is_playing() && !w.app().is_calm());
    seen.dedup();
    assert!(seen.len() > 7 && seen.windows(2).all(|p| p[1] > p[0]), "{seen:?}");
    w.shot("31-playing");
    w.h.key_press(Key::Space);
    w.settle();
    assert!(!w.app().is_playing() && w.app().is_calm());
    // It is animated, so the key has to be deleted for it to rest.
    w.key(NONE, Key::ArrowDown);
    w.key(Modifiers::ALT, Key::K);
    assert_eq!(keys(&w), [90.0]);
    w.no_error();
}

/// A shape made by hand: named, moved, kept, and then on a slider.
#[test]
fn makes_a_shape_by_hand() {
    let mut w = Win::new();
    w.press("Shapes");
    w.press("New shape");
    w.text("Tall");
    w.shot("32-new-shape");
    w.key(NONE, Key::Enter);
    w.no_error();
    assert_eq!(w.app().editor.scene().mode, Mode::Edit);
    w.hover(w.at([0.0, 0.0, 0.0]));
    w.key(NONE, Key::Num3);
    w.click(w.at([0.2, 0.1, 1.0]));
    w.keys(&[Key::G, Key::Z]);
    w.text("2");
    w.key(NONE, Key::Enter);
    w.shot("33-making");
    w.press("Done");
    let o = w.object("Cube");
    assert_eq!(rooter_core::shapes::names(o.mesh().unwrap()).collect::<Vec<_>>(), ["Tall"]);
    let top = |w: &mut Win| {
        let id = w.object("Cube").id;
        let m = w.h.state_mut().editor.evaluated(id).unwrap().mesh.clone();
        m.positions.iter().map(|p| p[2]).fold(f32::MIN, f32::max)
    };
    assert_eq!((o.shape("Tall"), top(&mut w)), (1.0, 3.0), "one sees what one has made");
    assert_eq!(o.mesh().unwrap().positions.iter().map(|p| p[2]).fold(f32::MIN, f32::max), 1.0, "the mesh itself is as before");
    // The slider: one step for a whole drag, and something to see on the way.
    // The name belongs to the number; the bar with the handle at its end is to the left of it.
    let number = w.h.get_by_label("Tall").rect().left_center();
    let n = w.steps();
    w.drag(number - vec2(13.0, 0.0), number - vec2(80.0, 0.0));
    let v = w.object("Cube").shape("Tall");
    assert!((0.1..0.8).contains(&v), "{v}");
    assert!((top(&mut w) - 1.0 - 2.0 * v).abs() < 1e-4);
    assert_eq!(w.steps(), n + 1);
    w.shot("34-slider");
    w.no_error();
}

fn command(v: serde_json::Value) -> rooter_core::Command {
    rooter_core::Command::from_json(&v).unwrap()
}

/// Not a check but something to look at: with `ROOTER_FILE` set to a file, what a person sees who zooms and
/// plays, picture by picture. `cargo test --release -p rooter --test window -- --ignored --nocapture feels`
#[test]
#[ignore = "takes a file and somebody who looks at the pictures"]
fn how_it_feels() {
    let Ok(path) = std::env::var("ROOTER_FILE") else { return };
    let h = Harness::builder()
        .with_size(vec2(1920.0, 1040.0))
        .with_step_dt(1.0 / 60.0)
        .wgpu_setup(rooter_app::gpu_setup())
        .build_eframe(|cc| App::new(cc));
    let mut w = Win { h };
    let app = w.h.state_mut();
    app.editor = rooter_core::Editor::new(rooter_core::file::open(std::path::Path::new(&path)).unwrap());
    app.eye.shading = rooter_render::Shading::Rendered;
    app.eye.view = rooter_core::camera::View {
        azimuth: 8.0,
        elevation: 1.0,
        distance: 9.5,
        target: Vec3::new(0.0, -1.1, 5.56),
        fov: 24.0,
        ..Default::default()
    };
    w.h.event(Event::PointerMoved(pos2(850.0, 500.0)));
    let rest = |w: &mut Win| {
        let t = std::time::Instant::now();
        w.h.step();
        while !w.app().is_calm() {
            w.h.step();
        }
        let p = w.h.render().unwrap();
        (p, t.elapsed().as_secs_f32())
    };
    // The mean difference of two pictures, of 255, and how many parts of a hundred differ clearly.
    let apart = |a: &image::RgbaImage, b: &image::RgbaImage| {
        let all: Vec<f32> = a.as_raw().iter().zip(b.as_raw()).map(|(x, y)| f32::from(x.abs_diff(*y))).collect();
        let n = all.len() as f32;
        (all.iter().sum::<f32>() / n, 100.0 * all.iter().filter(|d| **d > 24.0).count() as f32 / n)
    };
    let (mut last, t) = rest(&mut w);
    println!("at rest after {t:.2} s");
    let shot = |p: &image::RgbaImage, name: String| {
        if let Ok(dir) = std::env::var("ROOTER_SHOTS") {
            p.save(format!("{dir}/{name}.png")).unwrap();
        }
    };
    shot(&last, "feel-00-rest".into());
    let mut go = |w: &mut Win, what: &str, n: usize, event: &dyn Fn(&mut Win, usize)| {
        for i in 1..=n {
            event(w, i);
            let t = std::time::Instant::now();
            w.h.step();
            let p = w.h.render().unwrap();
            let ms = t.elapsed().as_secs_f32() * 1e3;
            println!("{what} {i:02}: {ms:.0} ms with reading it, against the one before {:.2?}", apart(&last, &p));
            shot(&p, format!("feel-{what}-{i:02}"));
            last = p;
        }
    };
    let turn = |w: &mut Win, _: usize| {
        w.h.event(Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0.0, 1.0),
            phase: TouchPhase::Move,
            source: MouseWheelSource::Wheel,
            modifiers: NONE,
        });
    };
    go(&mut w, "zoom", 6, &turn);
    go(&mut w, "after", 30, &|_, _| {});
    w.h.key_press(Key::Space);
    go(&mut w, "play", 60, &|_, _| {});
}
