//! The strip under the view: playing, going to a frame, and the keys of what is selected.

use crate::actions::Do;
use crate::app::App;
use crate::panels::icon_button;
use crate::{forms, icons, theme};
use egui::{Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};
use rooter_core::anim;
use rooter_core::command::SceneOp;

/// How high the strip is.
pub(crate) const HEIGHT: f32 = 58.0;

/// Playing: which frame it began with, and when by the clock of the window.
#[derive(Clone, Copy, Debug)]
pub struct Play {
    from: f32,
    since: f64,
}

/// Keys that are being dragged along the strip.
#[derive(Clone, Copy, Debug)]
pub(crate) struct KeyDrag {
    from: f32,
    to: f32,
}

impl App {
    #[must_use]
    pub fn is_playing(&self) -> bool {
        self.play.is_some()
    }

    pub(crate) fn toggle_play(&mut self, now: f64) {
        if std::mem::take(&mut self.play_soon) || self.play.take().is_some() {
            return;
        }
        let c = self.editor.scene().clock;
        // From the start again when it is over, or outside.
        let from = if c.frame >= c.end - 0.5 || c.frame < c.start { c.start } else { c.frame };
        self.play = Some(Play { from, since: now });
        self.show.stop();
    }

    /// Goes on with what is playing. Only whole frames are shown, so the graphics card does no more
    /// than it has to.
    pub(crate) fn go_on_playing(&mut self, ui: &Ui) {
        let now = ui.input(|i| i.time);
        let c = self.editor.scene().clock;
        if self.play_soon && !self.show.playing() {
            self.play_soon = false;
            self.play = Some(Play { from: c.start, since: now });
        }
        let Some(p) = self.play else { return };
        let length = (c.end - c.start).max(1.0);
        let passed = ((now - p.since) * f64::from(c.fps)) as f32;
        let mut at = p.from + passed;
        if at >= c.end + 1.0 {
            // It starts over.
            at = c.start + (at - c.start).rem_euclid(length + 1.0);
            self.play = Some(Play { from: at, since: now });
        }
        let frame = at.floor();
        if frame != c.frame {
            self.editor.go_to(frame);
        }
        ui.ctx().request_repaint();
    }

    pub(crate) fn go_to_frame(&mut self, frame: f32) {
        self.play = None;
        self.show.stop();
        let frame = frame.max(0.0).round();
        if frame != self.editor.scene().clock.frame {
            self.editor.go_to(frame);
        }
    }

    /// The frame of the nearest key before or after this one.
    pub(crate) fn go_to_key(&mut self, after: bool) {
        let now = self.editor.scene().clock.frame;
        let frames = self.key_frames();
        let next = if after {
            frames.into_iter().find(|f| *f > now + 0.01)
        } else {
            frames.into_iter().rfind(|f| *f < now - 0.01)
        };
        match next {
            Some(f) => self.go_to_frame(f),
            None => self.say("There is no key further on"),
        }
    }

    /// The keys that are shown: of the selected objects and what moves with them, or of all when
    /// nothing is selected.
    fn key_frames(&self) -> Vec<f32> {
        let scene = self.editor.scene();
        let chosen = scene.selected();
        let family = scene.family(&chosen);
        anim::frames(scene, |o| chosen.is_empty() || family.contains(&o.id))
    }

    /// Makes keys of what is selected as it is now.
    pub(crate) fn insert_key(&mut self) {
        if self.editor.scene().selected().is_empty() {
            self.fail("Select what the key is for first");
        } else {
            self.run(SceneOp::Key { objects: None, what: Vec::new() });
        }
    }

    pub(crate) fn delete_key(&mut self) {
        let f = self.editor.scene().clock.frame;
        if self.editor.scene().selected().is_empty() {
            self.fail("Select what the key belongs to first");
        } else {
            self.run(SceneOp::DeleteKeys { objects: None, what: Vec::new(), from: Some(f - 0.4), to: Some(f + 0.4) });
        }
    }

    pub(crate) fn timeline(&mut self, ui: &mut Ui) {
        let clock = self.editor.scene().clock;
        let ctx = ui.ctx().clone();
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if icon_button(ui, icons::TO_START, false, "To the start", "To the first frame (Shift+Left)").clicked() {
                self.perform(&ctx, Do::ToStart);
            }
            if icon_button(ui, icons::KEY_BEFORE, false, "Key before", "To the key before (Down)").clicked() {
                self.perform(&ctx, Do::KeyBefore);
            }
            let (icon, label, hint) = if self.is_playing() {
                (icons::PAUSE, "Pause", "Stop here (Space)")
            } else {
                (icons::PLAY, "Play", "Play the animation (Space)")
            };
            if icon_button(ui, icon, self.is_playing(), label, hint).clicked() {
                self.perform(&ctx, Do::Play);
            }
            if icon_button(ui, icons::KEY_AFTER, false, "Key after", "To the next key (Up)").clicked() {
                self.perform(&ctx, Do::KeyAfter);
            }
            ui.add_space(8.0);
            let hint = "Keeps the selected objects as they are now at this frame (K). Move on in time, change them, and they go \
                        from one to the other. What has keys gets new ones by itself whenever you change it";
            if ui.add(egui::Button::new("      Key").min_size(vec2(56.0, 21.0))).on_hover_text(hint).clicked() {
                self.perform(&ctx, Do::InsertKey);
            }
            let r = ui.min_rect();
            diamond(ui.painter(), pos2(r.right() - 42.0, r.center().y), 4.6, theme::ACCENT);
            ui.add_space(12.0);
            let number = |ui: &mut Ui, label: &str, hint: &str, x: f32, range: std::ops::RangeInclusive<f32>| {
                let mut v = x;
                ui.label(egui::RichText::new(label).size(12.0).color(theme::WEAK));
                let field = egui::DragValue::new(&mut v).speed(0.3).max_decimals(0).range(range).update_while_editing(false);
                let r = ui.add_sized(vec2(48.0, 20.0), field).accessible_name(label).on_hover_text(hint);
                ui.add_space(6.0);
                r.changed().then_some(v)
            };
            if let Some(f) = number(ui, "Frame", "The frame that is shown", clock.frame.round(), 0.0..=1e6) {
                self.go_to_frame(f);
            }
            let set = |start, end, fps| SceneOp::SetTime { frame: None, start, end, fps };
            if let Some(f) = number(ui, "Start", "Playing starts here", clock.start, 0.0..=(clock.end - 1.0)) {
                self.change(ui, set(Some(f), None, None));
            }
            if let Some(f) = number(ui, "End", "Playing ends here and starts over", clock.end, (clock.start + 1.0)..=1e6) {
                self.change(ui, set(None, Some(f), None));
            }
            if let Some(f) = number(ui, "Per second", "How many frames a second has", clock.fps, 1.0..=120.0) {
                self.change(ui, set(None, None, Some(f)));
            }
            let (now, all) = (clock.seconds(clock.frame), clock.seconds(clock.end));
            ui.label(egui::RichText::new(format!("{now:.1} s of {all:.1} s")).size(12.0).color(theme::WEAK));
        });
        self.strip(ui);
    }

    /// The time from left to right, with the keys and the present frame.
    fn strip(&mut self, ui: &mut Ui) {
        let c = self.editor.scene().clock;
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click_and_drag());
        let resp = resp.on_hover_cursor(CursorIcon::ResizeHorizontal);
        let enabled = ui.is_enabled();
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, enabled, "Time"));
        // A little more than what plays, so that both ends can be reached.
        let (lo, hi) = (c.start, c.end.max(c.start + 1.0));
        let inner = rect.shrink2(vec2(10.0, 0.0));
        let x = |f: f32| inner.left() + (f - lo) / (hi - lo) * inner.width();
        let frame_at = |p: Pos2| (lo + (p.x - inner.left()) / inner.width() * (hi - lo)).round().clamp(lo, hi);

        let frames = self.key_frames();
        let near = |p: Pos2| frames.iter().copied().filter(|f| (x(*f) - p.x).abs() < 6.0).min_by(|a, b| (x(*a) - p.x).abs().total_cmp(&(x(*b) - p.x).abs()));
        let low = |p: Pos2| p.y > rect.top() + 11.0;
        if resp.drag_started()
            && let Some(p) = ui.input(|i| i.pointer.press_origin())
            && low(p)
            && let Some(from) = near(p)
            && !self.editor.scene().selected().is_empty()
        {
            self.key_drag = Some(KeyDrag { from, to: from });
        }
        if let Some(d) = &mut self.key_drag {
            if let Some(p) = resp.interact_pointer_pos() {
                d.to = frame_at(p);
            }
            let d = *d;
            if resp.drag_stopped() {
                self.key_drag = None;
                if d.to != d.from {
                    self.run(SceneOp::MoveKeys {
                        objects: None,
                        what: Vec::new(),
                        from: Some(d.from - 0.01),
                        to: Some(d.from + 0.01),
                        by: d.to - d.from,
                        stretch: 1.0,
                        copy: false,
                    });
                }
            }
        } else if (resp.is_pointer_button_down_on() || resp.clicked())
            && let Some(p) = resp.interact_pointer_pos()
        {
            // A click on a key goes exactly there, once it is clear that it isn't a drag.
            match near(p).filter(|_| low(p)) {
                Some(f) if resp.clicked() => self.go_to_frame(f),
                Some(_) => {}
                None => self.go_to_frame(frame_at(p)),
            }
        }

        let p = ui.painter_at(rect);
        p.rect_filled(rect, CornerRadius::same(4), ui.visuals().extreme_bg_color);
        // Marks as close as they can be read: 1, 2, 5, 10, 20, 50 frames and so on.
        let room = 46.0 / (inner.width() / (hi - lo)).max(1e-6);
        let ten = 10f32.powf(room.log10().floor());
        let step = [1.0, 2.0, 5.0, 10.0].into_iter().map(|k| k * ten).find(|s| *s >= room).unwrap_or(ten * 10.0).max(1.0);
        let mut f = (lo / step).ceil() * step;
        while f <= hi {
            let at = x(f);
            p.line_segment([pos2(at, rect.top()), pos2(at, rect.top() + 4.0)], Stroke::new(1.0, Color32::from_gray(80)));
            p.text(pos2(at + 3.0, rect.top()), Align2::LEFT_TOP, format!("{f}"), FontId::proportional(9.5), theme::WEAK);
            f += step;
        }
        let y = rect.bottom() - 7.0;
        for f in &frames {
            if (lo..=hi).contains(f) {
                let moved = self.key_drag.filter(|d| (d.from - f).abs() < 0.01).map(|d| d.to);
                diamond(&p, pos2(x(moved.unwrap_or(*f)), y), 4.2, if moved.is_some() { Color32::WHITE } else { theme::ACCENT });
            }
        }
        let now = x(c.frame);
        if (lo..=hi).contains(&c.frame) {
            p.line_segment([pos2(now, rect.top()), pos2(now, rect.bottom())], Stroke::new(1.6, Color32::WHITE));
            let label = p.layout_no_wrap(format!("{}", c.frame.round()), FontId::proportional(10.5), Color32::BLACK);
            let r = Rect::from_center_size(pos2(now, rect.top() + 5.5), label.size() + vec2(8.0, 0.0));
            let r = r.translate(vec2((rect.left() - r.left()).max(0.0) - (r.right() - rect.right()).max(0.0), 0.0));
            p.rect_filled(r, CornerRadius::same(3), Color32::WHITE);
            p.galley(r.min + vec2(4.0, 0.0), label, Color32::BLACK);
        }
    }

    /// Sliders for the shapes of a mesh.
    pub(crate) fn shape_fields(&mut self, ui: &mut Ui, o: &rooter_core::Object) {
        let Some(m) = o.mesh() else { return };
        let object = Some(o.name.clone());
        if let Some(name) = rooter_core::shapes::making(m).map(str::to_owned) {
            let text = format!("Change the mesh now. What you move becomes the shape \"{name}\", and the mesh itself goes back.");
            ui.label(egui::RichText::new(text).color(theme::ACCENT));
            ui.horizontal(|ui| {
                if ui.button("Done").on_hover_text("Keep what was changed as the shape").clicked() {
                    self.run_all(&[
                        SceneOp::SetMode { mode: rooter_core::scene::Mode::Object, object: None }.into(),
                        SceneOp::EndShape { object: object.clone(), keep: true }.into(),
                    ]);
                }
                if ui.button("Throw away").on_hover_text("The shape stays what it was").clicked() {
                    self.run(SceneOp::EndShape { object: object.clone(), keep: false });
                }
            });
            return;
        }
        let names: Vec<String> = rooter_core::shapes::names(m).map(str::to_owned).collect();
        for name in &names {
            let mut v = o.shape(name);
            let r = forms::row(ui, name, name, |ui| crate::panels::slider(ui, &mut v));
            if r.changed() {
                self.change(
                    ui,
                    SceneOp::Pose { objects: Some(vec![o.name.clone()]), shapes: [(name.clone(), v)].into(), only: false },
                );
            }
        }
        ui.horizontal(|ui| {
            let id = Id::unique(("new shape", o.id));
            ui.menu_button("New shape", |ui| {
                ui.set_min_width(190.0);
                let mut draft = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_default();
                ui.label("Name of the shape");
                let r = ui.add(egui::TextEdit::singleline(&mut draft).hint_text("Smile")).accessible_name("Name of the shape");
                r.request_focus();
                let go = ui.button("Make it").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter));
                if go && !draft.trim().is_empty() {
                    let begin = SceneOp::BeginShape { object: object.clone(), name: draft.trim().to_owned() };
                    self.run_all(&[
                        SceneOp::Select { objects: Some(vec![o.name.clone()]), action: Default::default() }.into(),
                        begin.into(),
                        SceneOp::SetMode { mode: rooter_core::scene::Mode::Edit, object: None }.into(),
                    ]);
                    draft.clear();
                    ui.close();
                }
                ui.data_mut(|d| d.insert_temp(id, draft));
            })
            .response
            .on_hover_text("Shapes are ways the mesh can change, such as a smile. Name one, move vertices, and press Done");
            if names.is_empty() {
                return;
            }
            let mut op = None;
            ui.menu_button("Change", |ui| {
                for n in &names {
                    if ui.button(n).clicked() {
                        ui.close();
                        op = Some(SceneOp::BeginShape { object: object.clone(), name: n.clone() });
                    }
                }
            });
            ui.menu_button("Delete", |ui| {
                for n in &names {
                    if ui.button(n).clicked() {
                        ui.close();
                        op = Some(SceneOp::DeleteShape { object: object.clone(), name: n.clone() });
                    }
                }
            });
            if ui.button("All off").clicked() {
                op = Some(SceneOp::Pose { objects: Some(vec![o.name.clone()]), shapes: Default::default(), only: true });
            }
            match op {
                Some(op @ SceneOp::BeginShape { .. }) => {
                    self.run_all(&[op.into(), SceneOp::SetMode { mode: rooter_core::scene::Mode::Edit, object: None }.into()]);
                }
                Some(op) => self.run(op),
                None => {}
            }
        });
    }

    /// What an object stays turned towards.
    pub(crate) fn aim_fields(&mut self, ui: &mut Ui, scene: &rooter_core::Scene, o: &rooter_core::Object) {
        let others: Vec<String> = scene.objects.iter().filter(|x| x.id != o.id).map(|x| x.name.clone()).collect();
        let now = o.aim.as_ref().map(|a| a.at.as_str());
        let limit = o.aim.as_ref().map_or(180.0, |a| a.limit);
        let objects = Some(vec![o.name.clone()]);
        let chosen = forms::row_of(ui, "Follows", "It stays turned towards this object, as eyes follow a thing", |ui| {
            forms::choose(ui, "Follows", now, &others, Some("Nothing"))
        });
        if let Some(target) = chosen {
            self.run(SceneOp::AimAt { objects, target, limit });
        } else if let Some(a) = &o.aim {
            let mut limit = a.limit;
            let hint = "How far it turns from its own rotation at most. For eyes about 30";
            let field = |ui: &mut Ui| ui.add(forms::number(&mut limit, "angle").range(0.0..=180.0));
            if forms::row(ui, "At most", hint, field).changed() {
                self.change(ui, SceneOp::AimAt { objects, target: Some(a.at.clone()), limit });
            }
        }
    }
}

fn diamond(p: &egui::Painter, at: Pos2, r: f32, color: Color32) {
    let points = vec![at + vec2(0.0, -r), at + vec2(r, 0.0), at + vec2(0.0, r), at + vec2(-r, 0.0)];
    p.add(Shape::convex_polygon(points, color, Stroke::new(1.0, Color32::from_black_alpha(120))));
}
