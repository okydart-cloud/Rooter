//! Colours and spacing: a quiet grey so that the model is what stands out, and one accent.

use egui::{Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle, vec2};

pub const ACCENT: Color32 = Color32::from_rgb(236, 138, 56);
pub const TEXT: Color32 = Color32::from_rgb(214, 216, 221);
pub const WEAK: Color32 = Color32::from_rgb(146, 151, 161);
pub const ERROR: Color32 = Color32::from_rgb(255, 120, 110);
/// X, Y and Z, as in the viewport.
pub const AXES: [Color32; 3] =
    [Color32::from_rgb(238, 78, 92), Color32::from_rgb(132, 204, 60), Color32::from_rgb(76, 148, 250)];

const PANEL: Color32 = Color32::from_rgb(36, 37, 41);
const FIELD: Color32 = Color32::from_rgb(26, 27, 30);
const BUTTON: Color32 = Color32::from_rgb(52, 54, 60);
const HOVER: Color32 = Color32::from_rgb(66, 69, 77);
const LINE: Color32 = Color32::from_rgb(24, 25, 28);

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.options_mut(|o| {
        // Ctrl with plus and minus grows and shrinks the selection.
        o.zoom_with_keyboard = false;
    });
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Small, 11.0),
            (TextStyle::Body, 13.0),
            (TextStyle::Button, 13.0),
            (TextStyle::Heading, 15.0),
        ]
        .map(|(t, size)| (t, FontId::new(size, FontFamily::Proportional)))
        .into_iter()
        .chain([(TextStyle::Monospace, FontId::new(12.0, FontFamily::Monospace))])
        .collect();
        s.spacing.item_spacing = vec2(6.0, 5.0);
        s.spacing.button_padding = vec2(8.0, 3.0);
        s.spacing.interact_size = vec2(36.0, 21.0);
        s.spacing.indent = 14.0;
        s.interaction.selectable_labels = false;
        let v = &mut s.visuals;
        v.panel_fill = PANEL;
        v.window_fill = Color32::from_rgb(42, 43, 48);
        v.window_stroke = Stroke::new(1.0, Color32::from_rgb(62, 64, 71));
        v.window_corner_radius = CornerRadius::same(7);
        v.menu_corner_radius = CornerRadius::same(7);
        v.extreme_bg_color = FIELD;
        v.faint_bg_color = Color32::from_rgb(41, 42, 47);
        v.selection.bg_fill = Color32::from_rgb(124, 76, 34);
        v.selection.stroke = Stroke::new(1.0, Color32::from_rgb(255, 214, 178));
        v.hyperlink_color = ACCENT;
        v.weak_text_color = Some(WEAK);
        let w = &mut v.widgets;
        w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        for (state, fill, text) in [
            (&mut w.inactive, BUTTON, TEXT),
            (&mut w.hovered, HOVER, Color32::WHITE),
            (&mut w.active, Color32::from_rgb(80, 84, 94), Color32::WHITE),
            (&mut w.open, HOVER, Color32::WHITE),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke = Stroke::new(1.0, text);
            state.expansion = 0.0;
        }
        for state in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
            state.corner_radius = CornerRadius::same(4);
        }
    });
}
