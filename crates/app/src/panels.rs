//! What is around the view: modes, tools, the list of objects, their settings, and the last command.

use crate::actions::{Do, Menu};
use crate::app::App;
use crate::drag::Op;
use crate::viewport::{own_size, stats};
use crate::{forms, host, icons, theme};
use egui::{
    Align, Align2, Button, CollapsingHeader, Color32, CornerRadius, FontId, Id, Key, Layout, Order, Rect, Response, RichText,
    Sense, Ui, WidgetInfo, Role, pos2, vec2,
};
use glam::Vec3;
use rooter_core::command::{MeshOp, SceneOp, Shape};
use rooter_core::query::Action;
use rooter_core::scene::{LightKind, Mode, SelectMode, unique};
use rooter_core::sculpt::SculptBrush;
use rooter_core::{Command, Object, ObjectKind, Scene, help};
use rooter_render::Shading;
use serde_json::{Map, Value, json};
use std::sync::Arc;

/// Commands whose settings can be changed after the fact. Those of the panel on the right change
/// there.
const ADJUSTABLE: &[&str] = &[
    "add", "add_light", "add_camera", "duplicate", "transform", "drop_to", "shade", "move_elements", "inflate", "extrude",
    "inset", "bevel", "subdivide", "loop_cut", "merge", "bridge", "poke", "bisect", "symmetrize", "spin", "smooth_vertices",
    "duplicate_elements", "fill_holes", "to_sphere", "boolean",
];

pub(crate) fn icon_button(ui: &mut Ui, icon: &str, on: bool, label: &str, hint: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(25.0, 22.0), Sense::click());
    paint_button(ui, rect, &resp, on);
    let color = if on { Color32::WHITE } else { ui.style().interact(&resp).fg_stroke.color };
    icons::paint(ui.painter(), Rect::from_center_size(rect.center(), vec2(16.0, 16.0)), icon, color);
    let enabled = ui.is_enabled();
    resp.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, label));
    resp.on_hover_text(hint)
}

fn paint_button(ui: &Ui, rect: Rect, resp: &Response, on: bool) {
    let fill = if on {
        ui.visuals().selection.bg_fill
    } else if resp.is_pointer_button_down_on() || resp.hovered() {
        ui.visuals().widgets.hovered.bg_fill
    } else {
        return;
    };
    ui.painter().rect_filled(rect, CornerRadius::same(5), fill);
}

/// An icon with its name under it.
fn tool_button(ui: &mut Ui, icon: &str, label: &str, on: bool, hint: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 41.0), Sense::click());
    paint_button(ui, rect, &resp, on);
    let color = if on { Color32::WHITE } else { ui.style().interact(&resp).fg_stroke.color };
    let p = ui.painter();
    icons::paint(p, Rect::from_center_size(rect.center_top() + vec2(0.0, 15.0), vec2(20.0, 20.0)), icon, color);
    p.text(rect.center_bottom() - vec2(0.0, 3.0), Align2::CENTER_BOTTOM, label, FontId::proportional(10.5), color);
    let enabled = ui.is_enabled();
    resp.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, label));
    resp.on_hover_text(hint).clicked()
}

fn kind_icon(o: &Object) -> &'static str {
    match o.kind {
        ObjectKind::Mesh(_) => icons::CUBE,
        ObjectKind::Light(_) => icons::LIGHT,
        ObjectKind::Camera { .. } => icons::CAMERA,
        ObjectKind::Armature(_) => icons::BONE,
        ObjectKind::Empty => icons::EMPTY,
    }
}

/// Objects as a tree: each with how deep it sits under others.
fn tree(scene: &Scene) -> Vec<(Arc<Object>, usize)> {
    fn under(scene: &Scene, parent: Option<&str>, depth: usize, out: &mut Vec<(Arc<Object>, usize)>) {
        for o in &scene.objects {
            // One whose parent is gone sits at the top.
            let p = o.parent.as_deref().filter(|p| scene.by_name(p).is_some());
            if p == parent && depth < 64 {
                out.push((Arc::clone(o), depth));
                if scene.objects.iter().any(|c| c.parent.as_deref() == Some(&o.name)) {
                    under(scene, Some(&o.name), depth + 1, out);
                }
            }
        }
    }
    let mut out = Vec::with_capacity(scene.objects.len());
    if scene.objects.iter().any(|o| o.parent.is_some()) {
        under(scene, None, 0, &mut out);
    } else {
        out.extend(scene.objects.iter().map(|o| (Arc::clone(o), 0)));
    }
    out
}

fn section(title: &str) -> CollapsingHeader<'static> {
    CollapsingHeader::new(RichText::new(title).strong()).default_open(true)
}

impl App {
    // ---- Above

    pub(crate) fn mode_buttons(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);
        let ctx = ui.ctx().clone();
        let mode_now = self.editor.scene().mode;
        for (mode, label, hint) in [
            (Mode::Object, "Object", "Work with whole objects (Tab)"),
            (Mode::Edit, "Edit mesh", "Work with vertices, edges and faces (Tab)"),
            (Mode::Sculpt, "Sculpt", "Sculpt the active mesh directly with 3D brushes (Ctrl+Tab)"),
        ] {
            let on = mode_now == mode;
            let b = Button::selectable(on, label).frame_when_inactive(true).min_size(vec2(66.0, 0.0));
            if ui.add(b).on_hover_text(hint).clicked() && !on {
                self.run(SceneOp::SetMode { mode, object: None });
            }
        }
        if self.editing() {
            ui.add_space(8.0);
            let now = self.editor.scene().select_mode;
            for (mode, icon, label, hint) in [
                (SelectMode::Vertex, icons::VERTEX, "Vertices", "Select vertices (1)"),
                (SelectMode::Edge, icons::EDGE, "Edges", "Select edges (2)"),
                (SelectMode::Face, icons::FACE, "Faces", "Select faces (3)"),
            ] {
                if icon_button(ui, icon, now == mode, label, hint).clicked() && now != mode {
                    self.run(SceneOp::SetSelectMode { mode });
                }
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if let Some(b) = &self.bridge {
                let n = b.agents();
                let (color, text) = match n {
                    0 => (Color32::from_gray(105), "Agents".to_owned()),
                    1 => (Color32::from_rgb(110, 210, 120), "1 agent".to_owned()),
                    n => (Color32::from_rgb(110, 210, 120), format!("{n} agents")),
                };
                let r = ui.add(Button::new(format!("      {text}")).frame_when_inactive(false));
                ui.painter().circle_filled(r.rect.left_center() + vec2(13.0, 0.0), 3.5, color);
                if r.on_hover_text("AI agents can work in this window. Click to see how to connect one").clicked() {
                    self.perform(&ctx, Do::Agents);
                }
                ui.add_space(8.0);
            }
            for (s, icon, label, hint) in [
                (Shading::Wire, icons::WIRE, "Wireframe", "Wireframe: see and select through (Z)"),
                (Shading::PathTraced, icons::PATHTRACE, "Path Traced", "GPU Path Tracing: multi-bounce GI, reflections and glass refraction (Z)"),
                (Shading::Rendered, icons::RENDERED, "Rendered", "Rendered: real-time PBR materials, light and shadows (Z)"),
                (Shading::Solid, icons::SOLID, "Solid", "Solid: shape only (Z)"),
            ] {
                if icon_button(ui, icon, self.eye.shading == s, label, hint).clicked() {
                    self.eye.shading = s;
                }
            }
            ui.add_space(6.0);
            if icon_button(ui, icons::EDGE, self.eye.wires, "Edges over surfaces", "Edges over surfaces (Shift+Z)").clicked() {
                self.eye.wires = !self.eye.wires;
            }
        });
    }

    // ---- On the left

    pub(crate) fn tools(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.add_space(4.0);
        if self.sculpting() {
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (brush, label, hint) in [
                    (SculptBrush::Draw, "Draw", "Raise or carve along surface normal"),
                    (SculptBrush::Clay, "Clay", "Build clay toward a smooth plane"),
                    (SculptBrush::ClayStrips, "Strips", "Flat-topped sculptor clay ribbons"),
                    (SculptBrush::Grab, "Grab", "Pull a soft region in screen space"),
                    (SculptBrush::Inflate, "Inflate", "Expand along vertex normals"),
                    (SculptBrush::Crease, "Crease", "Carve sharp grooves and folds"),
                    (SculptBrush::Pinch, "Pinch", "Sharpen ridges toward stroke"),
                    (SculptBrush::Flatten, "Flatten", "Flatten onto local surface plane"),
                    (SculptBrush::Smooth, "Smooth", "Relax surface (or hold Shift)"),
                    (SculptBrush::SnakeHook, "Hook", "Pull organic extensions"),
                    (SculptBrush::Mask, "Mask", "Protect areas from sculpting"),
                ] {
                    if tool_button(ui, icons::SCULPT, label, self.sculpt.brush == brush, hint) {
                        self.sculpt.brush = brush;
                    }
                }
            });
            return;
        }
        for (tool, icon, label, hint) in [
            (None, icons::SELECT, "Select", "Only select: click, or drag a box"),
            (Some(Op::Move), icons::MOVE, "Move", "Drag the arrows to move (G)"),
            (Some(Op::Rotate), icons::ROTATE, "Rotate", "Drag the rings to turn (R)"),
            (Some(Op::Scale), icons::SCALE, "Scale", "Drag the boxes to scale (S)"),
        ] {
            if tool_button(ui, icon, label, self.tool == tool, hint) {
                self.tool = tool;
            }
        }
        ui.separator();
        if self.editing() {
            for (what, icon, label, hint) in [
                (Do::Start(Op::Extrude), icons::EXTRUDE, "Extrude", "Pull the selected faces out (E), then click"),
                (Do::Start(Op::Inset), icons::INSET, "Inset", "New faces inside the selected ones (I), then click"),
                (Do::Start(Op::Bevel), icons::BEVEL, "Bevel", "Round the selected edges (Ctrl+B), then click"),
                (Do::LoopCut, icons::LOOP, "Loop cut", "Cut new edges around the mesh (Ctrl+R)"),
                (Do::Menu(Menu::Delete), icons::CROSS, "Delete", "Delete vertices, edges or faces (X)"),
            ] {
                if tool_button(ui, icon, label, self.loop_cuts.is_some() && what == Do::LoopCut, hint) {
                    self.perform(&ctx, what);
                }
            }
        } else {
            for (shape, icon, label) in [
                (Shape::Cube, icons::CUBE, "Cube"),
                (Shape::UvSphere, icons::SPHERE, "Sphere"),
                (Shape::Cylinder, icons::CYLINDER, "Cylinder"),
                (Shape::Plane, icons::PLANE, "Plane"),
            ] {
                if tool_button(ui, icon, label, false, &format!("Add a {}", label.to_lowercase())) {
                    self.add_shape(shape);
                }
            }
            if tool_button(ui, icons::PLUS, "More", false, "Add other shapes, lights and cameras (Shift+A)") {
                self.perform(&ctx, Do::Menu(Menu::Add));
            }
        }
    }

    // ---- Below

    pub(crate) fn status(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            let (text, color) = if self.drag.is_some() {
                let t = "Click: done    Right click or Esc: cancel    X Y Z: one axis    Numbers: exact    Ctrl: in steps    Shift: slower";
                (t.to_owned(), theme::TEXT)
            } else if self.loop_cuts.is_some() {
                ("Click: cut here    Wheel: how many    Right click or Esc: cancel".into(), theme::TEXT)
            } else if let Some(m) = &self.message {
                (m.text.lines().next().unwrap_or_default().to_owned(), if m.error { theme::ERROR } else { theme::TEXT })
            } else if self.sculpting() {
                let t = "Drag: sculpt    Ctrl: invert    Shift: smooth    [ / ]: radius    X: symmetry    Alt+M: clear mask    Ctrl+Tab: exit sculpt";
                (t.into(), theme::WEAK)
            } else if self.editing() {
                let t = "1 2 3: vertices, edges, faces    E: extrude    I: inset    Ctrl+B: bevel    Ctrl+R: loop cut    Tab: back to objects    F1: all keys";
                (t.into(), theme::WEAK)
            } else {
                let t = "Click: select    Middle or right drag: turn    Shift: move the view    Wheel: zoom    Shift+A: add    Tab: edit the mesh    F1: all keys";
                (t.into(), theme::WEAK)
            };
            let numbers = stats(self);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(numbers).size(12.0).color(theme::WEAK));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).truncate());
                });
            });
        });
    }

    // ---- On the right

    pub(crate) fn side(&mut self, ui: &mut Ui) {
        let height = (ui.available_height() * 0.3).max(90.0);
        let list = egui::Panel::top("objects").frame(egui::Frame::new().inner_margin(egui::Margin { bottom: 4, ..Default::default() }));
        list.resizable(true).default_size(height).min_size(60.0).show(ui, |ui| self.object_list(ui));
        egui::CentralPanel::no_frame().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.add_space(6.0);
                // Room for the scroll bar.
                ui.set_max_width(ui.available_width() - 6.0);
                self.properties(ui);
                ui.add_space(24.0);
            });
        });
    }

    fn object_list(&mut self, ui: &mut Ui) {
        let scene = self.editor.scene().clone();
        let rows = tree(&scene);
        ui.spacing_mut().item_spacing.y = 1.0;
        let mut act: Option<(Arc<Object>, bool)> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 21.0, rows.len(), |ui, range| {
            for (o, depth) in &rows[range] {
                self.object_row(ui, &scene, o, *depth, &mut act);
            }
        });
        if let Some((o, twice)) = act {
            let m = ui.input(|i| i.modifiers);
            let action = if m.command || m.shift { Action::Toggle } else { Action::Set };
            let alone = o.selected && scene.active == Some(o.id) && scene.selected().len() == 1;
            if !twice && !(alone && action == Action::Set) {
                self.run(SceneOp::Select { objects: Some(vec![o.name.clone()]), action });
            }
            if twice {
                self.rename = Some((o.id, o.name.clone()));
            }
        }
    }

    fn object_row(&mut self, ui: &mut Ui, scene: &Scene, o: &Arc<Object>, depth: usize, act: &mut Option<(Arc<Object>, bool)>) {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 21.0), Sense::click());
        let active = scene.active == Some(o.id) && o.selected;
        let fill = if o.selected {
            Some(ui.visuals().selection.bg_fill.gamma_multiply(if active { 1.0 } else { 0.6 }))
        } else {
            resp.hovered().then(|| ui.visuals().widgets.inactive.bg_fill)
        };
        let p = ui.painter();
        if let Some(f) = fill {
            p.rect_filled(rect, CornerRadius::same(4), f);
        }
        let shown = scene.is_shown(o);
        let color = match (shown, o.selected) {
            (false, _) => Color32::from_gray(110),
            (true, true) => Color32::WHITE,
            _ => theme::TEXT,
        };
        let left = rect.left() + 6.0 + depth as f32 * 14.0;
        let y = rect.center().y;
        icons::paint(p, Rect::from_center_size(pos2(left + 7.0, y), vec2(14.0, 14.0)), kind_icon(o), color.gamma_multiply(0.8));
        let name = Rect::from_min_max(pos2(left + 20.0, rect.top()), pos2(rect.right() - 26.0, rect.bottom()));
        if let Some((_, draft)) = self.rename.as_mut().filter(|(id, _)| *id == o.id) {
            let id = Id::unique(("rename", o.id));
            let r = ui.put(name, egui::TextEdit::singleline(draft).id(id));
            let started = ui.data_mut(|d| std::mem::replace(d.get_temp_mut_or(id, false), true));
            if !started {
                r.request_focus();
                select_all(ui, id, draft);
            } else if r.lost_focus() || !r.has_focus() {
                let new = draft.clone();
                let keep = !ui.input(|i| i.key_pressed(Key::Escape));
                self.rename = None;
                ui.data_mut(|d| d.remove::<bool>(id));
                if keep && new.trim() != o.name && !new.trim().is_empty() {
                    self.run(SceneOp::Rename { object: o.name.clone(), name: new });
                }
            }
        } else {
            let g = p.layout_no_wrap(o.name.clone(), FontId::proportional(13.0), color);
            p.with_clip_rect(name.intersect(ui.clip_rect())).galley(pos2(name.left(), y - g.size().y / 2.0), g, color);
        }
        let enabled = ui.is_enabled();
        resp.widget_info(|| WidgetInfo::selected(Role::TreeItem, enabled, o.selected, &o.name));
        // The eye is over the row and takes the click.
        let eye = Rect::from_center_size(pos2(rect.right() - 13.0, y), vec2(22.0, 20.0));
        let r = ui.interact(eye, Id::unique(("eye", o.id)), Sense::click()).on_hover_text("Show or hide");
        if resp.hovered() || r.hovered() || !o.visible {
            let icon = if o.visible { icons::EYE } else { icons::EYE_OFF };
            let c = if r.hovered() { Color32::WHITE } else { theme::WEAK };
            icons::paint(ui.painter(), Rect::from_center_size(eye.center(), vec2(15.0, 15.0)), icon, c);
        }
        if r.clicked() {
            self.run(SceneOp::SetVisible { objects: Some(vec![o.name.clone()]), visible: !o.visible });
        } else if resp.double_clicked() {
            *act = Some((Arc::clone(o), true));
        } else if resp.clicked() {
            *act = Some((Arc::clone(o), false));
        }
        if resp.secondary_clicked() && !o.selected {
            *act = Some((Arc::clone(o), false));
        }
        resp.context_menu(|ui| self.object_menu(ui));
    }

    fn properties(&mut self, ui: &mut Ui) {
        let scene = self.editor.scene().clone();
        let Some(o) = scene.active().filter(|o| o.selected || scene.editing().is_some()).cloned() else {
            ui.label(RichText::new("Nothing is selected. Click an object, or add one with Shift+A.").color(theme::WEAK));
            ui.add_space(6.0);
            section("Surroundings").show_unindented(ui, |ui| self.world_fields(ui, scene.world.clone()));
            return;
        };
        if self.sculpting() {
            section("Sculpt brush").show_unindented(ui, |ui| {
                let mut r = self.sculpt.radius;
                if forms::row(ui, "Radius", "Brush radius in world units ([ / ])", |ui| {
                    ui.add(egui::Slider::new(&mut r, 0.01..=2.5).logarithmic(true).max_decimals(3))
                }).changed() {
                    self.sculpt.radius = r;
                }
                let mut st = self.sculpt.strength;
                if forms::row(ui, "Strength", "Brush intensity", |ui| slider(ui, &mut st)).changed() {
                    self.sculpt.strength = st;
                }
                let mut sym = self.sculpt.symmetry_x;
                if forms::row(ui, "Symmetry X", "Mirror strokes across local X = 0 (X)", |ui| ui.checkbox(&mut sym, "")).changed() {
                    self.sculpt.symmetry_x = sym;
                }
                let mut inv = self.sculpt.invert;
                if forms::row(ui, "Invert", "Carve/push inward instead of outward (or hold Ctrl)", |ui| ui.checkbox(&mut inv, "")).changed() {
                    self.sculpt.invert = inv;
                }
                let mut ffo = self.sculpt.front_faces_only;
                if forms::row(ui, "Front only", "Protect thin back walls", |ui| ui.checkbox(&mut ffo, "")).changed() {
                    self.sculpt.front_faces_only = ffo;
                }
                let mut det = self.sculpt.detail_size;
                if forms::row(ui, "Dyntopo", "0 = off; > 0 subdivides long edges along stroke", |ui| {
                    ui.add(forms::number(&mut det, "size").range(0.0..=1.0))
                }).changed() {
                    self.sculpt.detail_size = det;
                }
                if ui.button("Clear mask (Alt+M)").clicked() {
                    self.run(MeshOp::ClearSculptMask {});
                }
            });
        }
        if scene.editing().is_some() {
            section("Selection").show_unindented(ui, |ui| self.selection_place_fields(ui));
        } else {
            section("Place and size").show_unindented(ui, |ui| {
                self.transform_fields(ui, &o);
                self.aim_fields(ui, &scene, &o);
            });
        }
        match &o.kind {
            ObjectKind::Mesh(m) => {
                let some = rooter_core::shapes::names(m).next().is_some();
                section("Shapes").default_open(some).show_unindented(ui, |ui| self.shape_fields(ui, &o));
                section("Material").show_unindented(ui, |ui| self.material_fields(ui, &scene, &o));
                section("Modifiers").show_unindented(ui, |ui| self.modifier_fields(ui, &scene, &o));
            }
            ObjectKind::Light(l) => {
                let l = l.clone();
                let (title, across) = match l.kind {
                    LightKind::Sun => ("Sun", "angle"),
                    LightKind::Point => ("Lamp", "size"),
                    LightKind::Area => ("Softbox", "size"),
                    LightKind::Spot => ("Spot", "size"),
                };
                section(title).show_unindented(ui, |ui| {
                    let mut power = l.power;
                    if forms::row(ui, "Power", "Watts for a lamp; for a sun 1 to 10", |ui| ui.add(forms::number(&mut power, "power"))).changed() {
                        self.set(ui, json!({"op": "set_light", "object": o.name, "power": power}));
                    }
                    let mut c = l.color;
                    if forms::row(ui, "Color", "", |ui| forms::color(ui, &mut c)).changed() {
                        self.set(ui, json!({"op": "set_light", "object": o.name, "color": c}));
                    }
                    let mut size = l.size;
                    if forms::row(ui, "Softness", "How large the light is: larger ones cast softer shadows", |ui| ui.add(forms::number(&mut size, across).range(0.0..=1e4))).changed() {
                        self.set(ui, json!({"op": "set_light", "object": o.name, "size": size}));
                    }
                    if l.kind == LightKind::Spot {
                        let mut ang = l.spot_angle;
                        if forms::row(ui, "Cone angle", "Full angle of the spotlight cone in degrees", |ui| ui.add(forms::number(&mut ang, "angle").range(1.0..=175.0))).changed() {
                            self.set(ui, json!({"op": "set_light", "object": o.name, "spot_angle": ang}));
                        }
                        let mut blend = l.spot_blend;
                        if forms::row(ui, "Edge softness", "0 sharp edge, 1 soft falloff", |ui| slider(ui, &mut blend)).changed() {
                            self.set(ui, json!({"op": "set_light", "object": o.name, "spot_blend": blend}));
                        }
                    }
                });
            }
            ObjectKind::Camera { fov } => {
                let mut fov = *fov;
                section("Camera").show_unindented(ui, |ui| {
                    if forms::row(ui, "View angle", "How much it sees, from bottom to top", |ui| ui.add(forms::number(&mut fov, "fov"))).changed() {
                        self.change(ui, SceneOp::SetCamera { object: o.name.clone(), fov: Some(fov), look_at: None });
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Look through").on_hover_text("Show what this camera sees (0)").clicked() {
                            self.eye.camera = Some(o.name.clone());
                        }
                        if ui.button("Place at this view").on_hover_text("Put the camera where you look from now").clicked() {
                            self.perform(&ui.ctx().clone(), Do::CameraHere);
                        }
                    });
                });
            }
            ObjectKind::Armature(arm) => {
                let arm = Arc::clone(arm);
                section("Armature & Pose").show_unindented(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{} bones", arm.bones.len())).color(theme::WEAK));
                        if ui.button("Reset pose").clicked() {
                            self.run(SceneOp::PoseBone {
                                armature: o.name.clone(),
                                bone: String::new(),
                                rotation: None,
                                location: None,
                                scale: None,
                                reset: true,
                            });
                        }
                    });
                    ui.add_space(4.0);
                    for bone in &arm.bones {
                        let mut rot = bone.pose_rotation;
                        if forms::vector_row(ui, &bone.name, "Pose rotation (deg)", &mut rot, "rotation") {
                            self.change(
                                ui,
                                SceneOp::PoseBone {
                                    armature: o.name.clone(),
                                    bone: bone.name.clone(),
                                    rotation: Some(rot),
                                    location: None,
                                    scale: None,
                                    reset: false,
                                },
                            );
                        }
                    }
                });
            }
            ObjectKind::Empty => {}
        }
    }

    /// Changes settings by the names that commands have for them.
    fn set(&mut self, ui: &Ui, v: Value) {
        match Command::from_json(&v) {
            Ok(c) => self.change(ui, c),
            Err(e) => self.fail(e),
        }
    }

    fn world_fields(&mut self, ui: &mut Ui, w: rooter_core::scene::World) {
        let mut c = w.background;
        if forms::row(ui, "Background", "What is behind everything", |ui| forms::color(ui, &mut c)).changed() {
            self.set(ui, json!({"op": "set_world", "background": c}));
        }
        let mut x = w.light;
        if forms::row(ui, "Light", "How strong the light from all around is", |ui| ui.add(forms::number(&mut x, "light").range(0.0..=100.0))).changed() {
            self.set(ui, json!({"op": "set_world", "light": x}));
        }
        let mut exp = w.exposure;
        if forms::row(ui, "Exposure", "Camera brightness for AgX tone mapping", |ui| ui.add(forms::number(&mut exp, "exposure").range(0.05..=20.0))).changed() {
            self.set(ui, json!({"op": "set_world", "exposure": exp}));
        }
        let mut rot = w.rotation;
        if forms::row(ui, "Rotation", "Environment HDRI rotation in degrees", |ui| ui.add(forms::number(&mut rot, "angle").range(-360.0..=360.0))).changed() {
            self.set(ui, json!({"op": "set_world", "rotation": rot}));
        }
        ui.horizontal(|ui| {
            if ui.button("Load HDRI...").on_hover_text("Load a .hdr or panoramic environment image").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("HDRI", &["hdr", "png", "jpg", "jpeg"]).pick_file() {
                    self.set(ui, json!({"op": "load_hdri", "path": p.display().to_string(), "show_background": true}));
                }
            }
            if w.hdri.is_some() && ui.button("Clear").clicked() {
                self.set(ui, json!({"op": "set_world", "hdri": ""}));
            }
        });
        if let Some(name) = &w.hdri {
            let mut show = w.show_hdri;
            let tick = |ui: &mut Ui| ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.checkbox(&mut show, "")).inner;
            if forms::row(ui, "Show HDRI", &format!("Loaded: {name}"), tick).changed() {
                self.set(ui, json!({"op": "set_world", "show_hdri": show}));
            }
        }
        if !matches!(self.eye.shading, Shading::Rendered | Shading::PathTraced) {
            ui.label(RichText::new("Shows in rendered and path-traced shading.").small().color(theme::WEAK));
        }
    }

    fn transform_fields(&mut self, ui: &mut Ui, o: &Object) {
        let set = |location, rotation, scale, dimensions| SceneOp::SetTransform {
            object: o.name.clone(),
            location,
            rotation,
            scale,
            dimensions,
        };
        let mut v = o.location.to_array();
        if forms::vector_row(ui, "Location", "", &mut v, "location") {
            self.change(ui, set(Some(v), None, None, None));
        }
        let mut v = o.rotation.to_array();
        if forms::vector_row(ui, "Rotation", "Degrees around X, then Y, then Z", &mut v, "rotation") {
            self.change(ui, set(None, Some(v), None, None));
        }
        let mut v = o.scale.to_array();
        if forms::vector_row(ui, "Scale", "", &mut v, "scale") {
            self.change(ui, set(None, None, Some(v), None));
        }
        if let Some(size) = own_size(self, o.id) {
            let mut v = size.to_array();
            if forms::vector_row(ui, "Size", "The full size along its own axes, modifiers included", &mut v, "dimensions") {
                self.change(ui, set(None, None, None, Some(v)));
            }
        }
    }

    /// Where the middle of the selected elements is.
    fn selection_place_fields(&mut self, ui: &mut Ui) {
        let Some(c) = self.selection_place() else {
            ui.label(RichText::new("Nothing is selected. Click a vertex, edge or face.").color(theme::WEAK));
            return;
        };
        let mut v = c.to_array();
        if forms::vector_row(ui, "Middle", "Where the middle of the selection is in the world", &mut v, "location") {
            // A preview starts over from where the drag began, so what went before is added.
            let before = match self.live.as_deref() {
                Some([Command::Mesh { op: MeshOp::MoveElements { translate, .. }, .. }]) => Vec3::from(*translate),
                _ => Vec3::ZERO,
            };
            let translate = (before + Vec3::from(v) - c).to_array();
            self.change(ui, MeshOp::MoveElements { translate, rotate: [0.0; 3], scale: [1.0; 3], around: None });
        }
    }

    // ---- Materials

    fn material_fields(&mut self, ui: &mut Ui, scene: &Scene, o: &Object) {
        let names = forms::Names::of(scene).materials;
        let new = || unique("Material", |n| names.iter().any(|m| m == n));
        let give = |name: &str, objects: Option<&str>| {
            let v = json!({"op": "material", "name": name, "objects": objects.map(|o| [o])});
            Command::from_json(&v).expect("a command as it is written here")
        };
        if self.sculpting() {
            section("Sculpt brush").show_unindented(ui, |ui| {
                let mut r = self.sculpt.radius;
                if forms::row(ui, "Radius", "Brush radius in world units ([ / ])", |ui| {
                    ui.add(egui::Slider::new(&mut r, 0.01..=2.5).logarithmic(true).max_decimals(3))
                }).changed() {
                    self.sculpt.radius = r;
                }
                let mut st = self.sculpt.strength;
                if forms::row(ui, "Strength", "Brush intensity", |ui| slider(ui, &mut st)).changed() {
                    self.sculpt.strength = st;
                }
                let mut sym = self.sculpt.symmetry_x;
                if forms::row(ui, "Symmetry X", "Mirror strokes across local X = 0 (X)", |ui| ui.checkbox(&mut sym, "")).changed() {
                    self.sculpt.symmetry_x = sym;
                }
                let mut inv = self.sculpt.invert;
                if forms::row(ui, "Invert", "Carve/push inward instead of outward (or hold Ctrl)", |ui| ui.checkbox(&mut inv, "")).changed() {
                    self.sculpt.invert = inv;
                }
                let mut ffo = self.sculpt.front_faces_only;
                if forms::row(ui, "Front only", "Protect thin back walls", |ui| ui.checkbox(&mut ffo, "")).changed() {
                    self.sculpt.front_faces_only = ffo;
                }
                let mut det = self.sculpt.detail_size;
                if forms::row(ui, "Dyntopo", "0 = off; > 0 subdivides long edges along stroke", |ui| {
                    ui.add(forms::number(&mut det, "size").range(0.0..=1.0))
                }).changed() {
                    self.sculpt.detail_size = det;
                }
                if ui.button("Clear mask (Alt+M)").clicked() {
                    self.run(MeshOp::ClearSculptMask {});
                }
            });
        }
        if scene.editing().is_some() {
            let chosen = forms::row_of(ui, "Selected", "Gives the selected faces a material", |ui| {
                forms::choose(ui, "Material of the selected faces", None, &names, Some("Choose or make..."))
            });
            match chosen {
                Some(Some(material)) => self.run(MeshOp::AssignMaterial { material }),
                Some(None) => {
                    let material = new();
                    self.run_all(&[give(&material, None), MeshOp::AssignMaterial { material }.into()]);
                }
                None => {}
            }
        } else {
            let now = match o.materials.as_slice() {
                [] => None,
                [one] => Some(one.as_str()),
                _ => Some("Several"),
            };
            ui.horizontal(|ui| {
                let wide = ui.available_width() - 56.0;
                ui.allocate_ui_with_layout(vec2(wide, 21.0), Layout::left_to_right(Align::Center), |ui| {
                    if let Some(Some(name)) = forms::choose(ui, "Material of the object", now, &names, now.is_none().then_some("No material")) {
                        self.run(give(&name, Some(&o.name)));
                    }
                });
                if ui.add_sized(vec2(50.0, 21.0), Button::new("New")).on_hover_text("Make a new material for this object").clicked() {
                    self.run(give(&new(), Some(&o.name)));
                }
            });
        }
        let several = o.materials.len() > 1;
        for name in &o.materials {
            let Some(m) = scene.material(name) else { continue };
            let users = scene.objects.iter().filter(|x| x.materials.contains(name)).count();
            let mut body = |ui: &mut Ui| self.one_material(ui, m, users);
            if several {
                CollapsingHeader::new(name).id_salt(("slot", name)).show(ui, body);
            } else {
                ui.push_id(name, |ui| body(ui));
            }
        }
    }

    fn one_material(&mut self, ui: &mut Ui, m: &rooter_core::scene::Material, users: usize) {
        let set = |key: &str, v: Value| json!({"op": "material", "name": m.name, (key): v});
        let id = ui.make_persistent_id(("material name", &m.name));
        let mut draft = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| m.name.clone());
        let hint = if users > 1 { format!("{users} objects have this material and change with it") } else { String::new() };
        let r = forms::row(ui, "Name", &hint, |ui| ui.text_edit_singleline(&mut draft));
        if r.lost_focus() {
            ui.data_mut(|d| d.remove_temp::<String>(id));
            if draft.trim() != m.name && !draft.trim().is_empty() {
                self.run(SceneOp::RenameMaterial { material: m.name.clone(), name: draft });
                return;
            }
        } else if r.has_focus() {
            ui.data_mut(|d| d.insert_temp(id, draft));
        }
        let mut c = m.color;
        if forms::row(ui, "Color", "", |ui| forms::color(ui, &mut c)).changed() {
            self.set(ui, set("color", json!(c)));
        }
        let mut x = m.metallic;
        if forms::row(ui, "Metallic", "0 for most things, 1 for metal", |ui| slider(ui, &mut x)).changed() {
            self.set(ui, set("metallic", json!(x)));
        }
        let mut x = m.roughness;
        if forms::row(ui, "Roughness", "0 like a mirror, 1 matt", |ui| slider(ui, &mut x)).changed() {
            self.set(ui, set("roughness", json!(x)));
        }
        let mut x = m.emission_strength;
        if forms::row(ui, "Glow", "How strongly it shines by itself", |ui| ui.add(forms::number(&mut x, "strength_of_glow"))).changed() {
            self.set(ui, set("emission_strength", json!(x)));
        }
        if m.emission_strength > 0.0 {
            let mut c = m.emission;
            if forms::row(ui, "Glow color", "", |ui| forms::color(ui, &mut c)).changed() {
                self.set(ui, set("emission", json!(c)));
            }
        }
        let fine = m.subsurface > 0.0 || m.bump > 0.0 || m.hair;
        CollapsingHeader::new("Skin, relief and hair").id_salt(("fine", &m.name)).default_open(fine).show_unindented(ui, |ui| {
            let mut x = m.subsurface;
            let hint = "How much of the light goes into it and comes out beside: skin, wax, milk";
            if forms::row(ui, "Skin", hint, |ui| slider(ui, &mut x)).changed() {
                self.set(ui, set("subsurface", json!(x)));
            }
            if m.subsurface > 0.0 {
                let mut x = m.subsurface_radius;
                if forms::row(ui, "Depth", "How far the light goes in", |ui| ui.add(forms::number(&mut x, "size"))).changed() {
                    self.set(ui, set("subsurface_radius", json!(x)));
                }
            }
            let mut x = m.bump;
            if forms::row(ui, "Relief", "Fine unevenness, such as pores", |ui| slider(ui, &mut x)).changed() {
                self.set(ui, set("bump", json!(x)));
            }
            if m.bump > 0.0 {
                let mut v = m.bump_size;
                if forms::vector_row(ui, "Grain", "How large it is along each axis", &mut v, "size") {
                    self.set(ui, set("bump_size", json!(v)));
                }
            }
            let mut on = m.hair;
            let hint = "Shines along its strands, as hair does";
            let tick = |ui: &mut Ui| ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.checkbox(&mut on, "")).inner;
            if forms::row(ui, "Hair", hint, tick).changed() {
                self.set(ui, set("hair", json!(on)));
            }
        });
        let glass_coat = m.clearcoat > 0.0 || m.transmission > 0.0 || m.alpha < 0.999;
        CollapsingHeader::new("Clearcoat and glass").id_salt(("glass", &m.name)).default_open(glass_coat).show_unindented(ui, |ui| {
            let mut x = m.clearcoat;
            if forms::row(ui, "Clearcoat", "Glossy top coat for car paint and wet surfaces", |ui| slider(ui, &mut x)).changed() {
                self.set(ui, set("clearcoat", json!(x)));
            }
            if m.clearcoat > 0.0 {
                let mut r = m.clearcoat_roughness;
                if forms::row(ui, "Coat rough", "Sharpness of the clearcoat reflection", |ui| slider(ui, &mut r)).changed() {
                    self.set(ui, set("clearcoat_roughness", json!(r)));
                }
            }
            let mut tr = m.transmission;
            if forms::row(ui, "Glass", "0 opaque, 1 refractive glass/water", |ui| slider(ui, &mut tr)).changed() {
                self.set(ui, set("transmission", json!(tr)));
            }
            if m.transmission > 0.0 {
                let mut ior = m.ior;
                if forms::row(ui, "IOR", "Refraction index (1.5 glass, 1.33 water)", |ui| ui.add(forms::number(&mut ior, "ior").range(1.0..=3.0))).changed() {
                    self.set(ui, set("ior", json!(ior)));
                }
            }
            let mut a = m.alpha;
            if forms::row(ui, "Opacity", "1 opaque, < 1 transparent", |ui| slider(ui, &mut a)).changed() {
                self.set(ui, set("alpha", json!(a)));
            }
        });
        let has_maps = m.color_map.is_some() || m.normal_map.is_some() || m.roughness_map.is_some() || m.metallic_map.is_some() || m.ao_map.is_some();
        CollapsingHeader::new("PBR Textures").id_salt(("maps", &m.name)).default_open(has_maps).show_unindented(ui, |ui| {
            for (label, key, cur) in [
                ("Color map", "color_map", &m.color_map),
                ("Normal map", "normal_map", &m.normal_map),
                ("Roughness map", "roughness_map", &m.roughness_map),
                ("Metallic map", "metallic_map", &m.metallic_map),
                ("AO map", "ao_map", &m.ao_map),
                ("Alpha map", "alpha_map", &m.alpha_map),
            ] {
                ui.horizontal(|ui| {
                    ui.label(label);
                    if let Some(n) = cur {
                        ui.label(RichText::new(n).small().color(theme::WEAK));
                        if ui.small_button("X").clicked() {
                            self.set(ui, set(key, json!("")));
                        }
                    } else if ui.small_button("Load...").clicked() {
                        if let Some(p) = rfd::FileDialog::new().add_filter("Image", &["png", "jpg", "jpeg"]).pick_file() {
                            self.set(ui, set(key, json!(p.display().to_string())));
                        }
                    }
                });
            }
            if m.normal_map.is_some() {
                let mut ns = m.normal_strength;
                if forms::row(ui, "Normal depth", "Strength of normal map relief", |ui| ui.add(forms::number(&mut ns, "strength").range(0.0..=4.0))).changed() {
                    self.set(ui, set("normal_strength", json!(ns)));
                }
            }
            let mut tile = m.uv_scale[0];
            if forms::row(ui, "UV tiling", "Repeats texture across UVs", |ui| ui.add(forms::number(&mut tile, "scale").range(0.01..=100.0))).changed() {
                self.set(ui, set("uv_scale", json!([tile, tile])));
            }
        });
        if self.eye.shading == Shading::Wire {
            ui.label(RichText::new("Materials show in solid and rendered shading.").small().color(theme::WEAK));
        }
    }

    // ---- Modifiers

    fn modifier_fields(&mut self, ui: &mut Ui, scene: &Scene, o: &Object) {
        let names = forms::Names::of(scene);
        ui.menu_button("Add modifier", |ui| {
            ui.set_min_width(160.0);
            for e in help::MODIFIERS.iter() {
                if ui.button(help::title(&e.name)).on_hover_text(&e.doc).clicked() {
                    ui.close();
                    self.add_modifier(&e.name);
                }
            }
        });
        let errors = self.editor.evaluated(o.id).map(|e| e.errors.clone()).unwrap_or_default();
        let count = o.modifiers.len();
        for (index, m) in o.modifiers.iter().enumerate() {
            let object = Some(o.name.clone());
            let Ok(Value::Object(mut settings)) = serde_json::to_value(&m.kind) else { continue };
            let kind = settings.shift_remove("type").and_then(|t| t.as_str().map(str::to_owned)).unwrap_or_default();
            settings.retain(|_, v| !v.is_null());
            let Some(entry) = help::MODIFIERS.iter().find(|e| e.name == kind) else { continue };
            let id = ui.make_persistent_id(("modifier", o.id, index, &kind));
            let frame = egui::Frame::new().fill(ui.visuals().faint_bg_color).corner_radius(5).inner_margin(5);
            frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                let state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true);
                let mut run: Option<SceneOp> = None;
                let header = state.show_header(ui, |ui| {
                    ui.label(m.kind.label()).on_hover_text(&entry.doc);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 1.0;
                        if icon_button(ui, icons::CROSS, false, "Remove modifier", "Remove").clicked() {
                            run = Some(SceneOp::RemoveModifier { object: object.clone(), index });
                        }
                        if icon_button(ui, icons::CHECK, false, "Apply modifier", "Apply: make it part of the mesh for good").clicked() {
                            run = Some(SceneOp::ApplyModifiers { object: object.clone(), index: Some(index) });
                        }
                        if count > 1 {
                            if index + 1 < count && icon_button(ui, icons::DOWN, false, "Later", "Work after the next one").clicked() {
                                run = Some(SceneOp::MoveModifier { object: object.clone(), index, to: index + 1 });
                            }
                            if index > 0 && icon_button(ui, icons::UP, false, "Earlier", "Work before the one above").clicked() {
                                run = Some(SceneOp::MoveModifier { object: object.clone(), index, to: index - 1 });
                            }
                        }
                        let icon = if m.enabled { icons::EYE } else { icons::EYE_OFF };
                        if icon_button(ui, icon, false, "Modifier on or off", "On or off").clicked() {
                            let settings = Map::new();
                            run = Some(SceneOp::SetModifier { object: object.clone(), index, settings, enabled: Some(!m.enabled) });
                        }
                    });
                });
                header.body_unindented(|ui| {
                    let before = settings.clone();
                    if forms::fields(ui, &entry.params, &mut settings, &names, &|_| true, &|_| 1.0, &|_| None) {
                        settings.retain(|k, v| before.get(k) != Some(v));
                        let c = SceneOp::SetModifier { object: object.clone(), index, settings, enabled: None };
                        self.change(ui, c);
                    }
                });
                if let Some(Some(e)) = errors.get(index) {
                    ui.label(RichText::new(e).small().color(theme::ERROR));
                }
                if let Some(op) = run {
                    self.run(op);
                }
            });
        }
    }

    pub(crate) fn add_modifier(&mut self, kind: &str) {
        let scene = self.editor.scene().clone();
        let Some(o) = scene.active().filter(|o| o.mesh().is_some()) else {
            self.fail("Modifiers change meshes: select an object with a mesh first");
            return;
        };
        let mut settings = Map::new();
        if kind == "boolean" {
            // Another selected mesh, or else any.
            let others = || scene.objects.iter().filter(|x| x.id != o.id && x.mesh().is_some());
            let Some(tool) = others().find(|x| x.selected).or_else(|| others().next_back()) else {
                self.fail("A boolean needs a second object to cut with: add one first");
                return;
            };
            settings.insert("object".into(), tool.name.clone().into());
        } else if matches!(kind, "bevel" | "solidify" | "displace" | "wireframe") {
            // A tenth of a unit is nothing on a house and everything on a ring.
            if let Some(size) = own_size(self, o.id) {
                let amount = host::round(size.max_element() * 0.03);
                let name = match kind {
                    "bevel" => "width",
                    "displace" => "strength",
                    _ => "thickness",
                };
                settings.insert(name.into(), amount.into());
                if kind == "bevel" {
                    settings.insert("segments".into(), 3.into());
                }
            }
        }
        self.run(SceneOp::AddModifier { object: Some(o.name.clone()), kind: kind.into(), settings });
    }

    // ---- The last command, to be corrected

    pub(crate) fn adjust(&mut self, ui: &mut Ui, rect: Rect) {
        if self.drag.is_some() || self.loop_cuts.is_some() || self.live.is_some() {
            return;
        }
        let Some(c) = self.editor.last_command().cloned() else { return };
        let name = c.name();
        if !ADJUSTABLE.contains(&name.as_str()) {
            return;
        }
        let Some(entry) = help::SCENE_OPS.iter().chain(help::MESH_OPS.iter()).find(|e| e.name == name) else { return };
        let Value::Object(mut values) = c.to_json() else { return };
        let before = values.clone();
        let names = forms::Names::of(self.editor.scene());
        let place = rect.left_bottom() + vec2(12.0, -12.0);
        let mut changed = false;
        egui::Area::new(Id::unique("adjust")).order(Order::Middle).pivot(Align2::LEFT_BOTTOM).fixed_pos(place).show(ui.ctx(), |ui| {
            let fill = Color32::from_rgba_unmultiplied(38, 39, 44, 238);
            egui::Frame::new().fill(fill).corner_radius(7).inner_margin(8).show(ui, |ui| {
                ui.set_width(236.0);
                let title = Button::new(RichText::new(format!("     {}", c.label())).strong()).frame(false);
                let r = ui.add(title).on_hover_text("Change what the last command did");
                let arrow = Rect::from_center_size(r.rect.left_center() + vec2(7.0, 0.0), vec2(13.0, 13.0));
                icons::paint(ui.painter(), arrow, if self.adjust_open { icons::DOWN } else { icons::UP }, theme::TEXT);
                if r.clicked() {
                    self.adjust_open = !self.adjust_open;
                }
                if self.adjust_open {
                    // Each command has its own fields, so a number being typed doesn't jump to another.
                    ui.push_id((&name, self.editor.steps().count()), |ui| {
                        let useful = |p: &str| useful(&name, &before, p);
                        let guess = |p: &str| guess(&before, p);
                        let label = |p: &str| shape_word(&before, p);
                        changed = forms::fields(ui, &entry.params, &mut values, &names, &useful, &guess, &label);
                    });
                }
            });
        });
        if changed {
            let done = Command::from_json(&Value::Object(values)).and_then(|c| self.editor.adjust_last(&c));
            match done {
                Ok(_) => self.message = None,
                Err(e) => self.fail(e),
            }
        }
    }

    /// How an agent is connected.
    pub(crate) fn agents_page(ui: &mut Ui) {
        let exe = std::env::current_exe().unwrap_or_default().display().to_string();
        ui.set_width(520.0);
        ui.label(
            "An AI agent can work in this window with you: it does what you can do, sees the scene, and you see every change \
             at once and can undo it.",
        );
        let code = |ui: &mut Ui, text: String| {
            ui.horizontal(|ui| {
                let mut shown = text.as_str();
                ui.add(egui::TextEdit::multiline(&mut shown).code_editor().desired_rows(1).desired_width(440.0));
                if ui.button("Copy").clicked() {
                    ui.ctx().copy_text(text.clone());
                }
            });
        };
        ui.add_space(8.0);
        ui.label(RichText::new("Claude Code").strong());
        ui.label("Run this once in a terminal:");
        code(ui, format!("claude mcp add --scope user rooter -- \"{exe}\" mcp"));
        ui.add_space(8.0);
        ui.label(RichText::new("Google Antigravity").strong());
        ui.label("Agent panel, menu ..., MCP Servers, Manage MCP Servers, View raw config. Then put this in:");
        let v = serde_json::json!({"mcpServers": {"rooter": {"command": exe, "args": ["mcp"]}}});
        code(ui, serde_json::to_string_pretty(&v).unwrap_or_default());
        ui.add_space(8.0);
        ui.label(RichText::new("If Rooter isn't open, the agent opens it.").color(theme::WEAK));
    }
}

/// A number from 0 to 1 as a bar.
pub(crate) fn slider(ui: &mut Ui, x: &mut f32) -> Response {
    ui.spacing_mut().slider_width = (ui.available_width() - 52.0).max(40.0);
    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
        ui.add(egui::Slider::new(x, 0.0..=1.0).max_decimals(2).update_while_editing(false))
    })
    .inner
}

fn select_all(ui: &Ui, id: Id, text: &str) {
    let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    let range = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(text.chars().count()));
    state.cursor.set_char_range(Some(range));
    state.store(ui.ctx(), id);
}

/// Which settings of a command matter to someone who has just run it.
fn useful(op: &str, values: &Map<String, Value>, param: &str) -> bool {
    let has = |k: &str| values.get(k).is_some_and(|v| !v.is_null());
    match op {
        "add" => {
            let shape = values.get("shape").and_then(Value::as_str).unwrap_or_default();
            match param {
                "size" => !has("dimensions"),
                "location" | "rotation" => true,
                "height" => matches!(shape, "cylinder" | "cone") && !has("dimensions"),
                "segments" => !matches!(shape, "cube" | "plane" | "monkey" | "ico_sphere"),
                "rings" => matches!(shape, "uv_sphere" | "ico_sphere" | "torus" | "grid"),
                "size2" => matches!(shape, "cone" | "torus"),
                "smooth" => !matches!(shape, "cube" | "plane" | "grid" | "circle"),
                _ => false,
            }
        }
        "add_light" | "add_camera" => matches!(param, "power" | "color" | "location" | "fov"),
        "loop_cut" => param == "cuts" || param == "slide" && values.get("cuts").and_then(Value::as_u64) == Some(1),
        "extrude" => match param {
            "distance" => !has("offset"),
            "offset" => has("offset"),
            _ => true,
        },
        "transform" | "move_elements" => {
            let changed = |k: &str, rest: f64| {
                values.get(k).and_then(Value::as_array).is_some_and(|a| a.iter().any(|x| x.as_f64() != Some(rest)))
            };
            match param {
                "translate" => changed("translate", 0.0) || !changed("rotate", 0.0) && !changed("scale", 1.0),
                "rotate" => changed("rotate", 0.0),
                "scale" => changed("scale", 1.0),
                "pivot" => changed("rotate", 0.0) || changed("scale", 1.0),
                _ => false,
            }
        }
        "merge" => has("distance"),
        "boolean" => param == "operation",
        _ => true,
    }
}

/// What a setting is for this shape, where the command has one name for all shapes.
fn shape_word(values: &Map<String, Value>, param: &str) -> Option<&'static str> {
    match (param, values.get("shape").and_then(Value::as_str)?) {
        ("size2", "torus") => Some("Tube width"),
        ("size2", "cone") => Some("Top width"),
        ("size", "torus" | "cone" | "cylinder" | "circle") => Some("Width"),
        ("rings", "ico_sphere") => Some("Detail"),
        ("rings", "torus") => Some("Tube sides"),
        ("segments", "cylinder" | "cone" | "circle") => Some("Sides"),
        _ => None,
    }
}

/// What a number that was left out comes to.
fn guess(values: &Map<String, Value>, param: &str) -> f64 {
    let shape = values.get("shape").and_then(Value::as_str).unwrap_or_default();
    let size = values.get("size").and_then(Value::as_f64).unwrap_or(1.0);
    match (param, shape) {
        ("segments", "torus") => 48.0,
        ("segments" | "rings", "grid") => 10.0,
        ("segments", _) => 32.0,
        ("rings", "ico_sphere") => 3.0,
        ("rings", "torus") => 12.0,
        ("rings", _) => 16.0,
        ("height", _) => size,
        ("size2", "torus") => size * 0.2,
        ("size2", _) => 0.0,
        ("power", _) => 1000.0,
        ("fov", _) => 39.6,
        _ => 0.0,
    }
}
