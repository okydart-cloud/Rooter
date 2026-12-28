//! Fields for the settings of commands and modifiers, made from what the help knows about them. A
//! new command needs no window code to be adjustable.

use crate::theme;
use egui::{Align, ComboBox, DragValue, Layout, Rect, Response, Ui, pos2, vec2};
use rooter_core::Scene;
use rooter_core::command::{Color, to_srgb};
use rooter_core::help::{Param, title};
use serde_json::{Map, Value};
use std::ops::RangeInclusive;

/// What there is to choose from.
pub struct Names {
    pub objects: Vec<String>,
    pub materials: Vec<String>,
}

impl Names {
    #[must_use]
    pub fn of(scene: &Scene) -> Self {
        Self {
            objects: scene.objects.iter().map(|o| o.name.clone()).collect(),
            materials: scene.materials.iter().map(|m| m.name.clone()).collect(),
        }
    }
}

const LABEL: f32 = 78.0;

/// A name on the left and a widget filling the rest.
pub fn row(ui: &mut Ui, label: &str, hint: &str, add: impl FnOnce(&mut Ui) -> Response) -> Response {
    row_of(ui, label, hint, add).accessible_name(label)
}

/// The same for what isn't one widget.
pub fn row_of<R>(ui: &mut Ui, label: &str, hint: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let (rect, resp) = ui.allocate_exact_size(vec2(LABEL, ui.spacing().interact_size.y), egui::Sense::hover());
        let font = egui::TextStyle::Body.resolve(ui.style());
        let g = ui.painter().layout_no_wrap(label.to_owned(), font, theme::WEAK);
        let at = pos2(rect.left(), rect.center().y - g.size().y / 2.0);
        ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).galley(at, g, theme::WEAK);
        if !hint.is_empty() {
            resp.on_hover_text(hint);
        }
        ui.with_layout(Layout::left_to_right(Align::Center).with_main_justify(true), add).inner
    })
    .inner
}

/// What a number may be, so that dragging stays in it.
fn range(name: &str, int: bool) -> RangeInclusive<f64> {
    match name {
        "ratio" | "profile" | "metallic" | "roughness" | "factor" | "smooth" => 0.0..=1.0,
        "slide" => -1.0..=1.0,
        "levels" => 1.0..=6.0,
        "cuts" => 1.0..=100.0,
        "segments" | "rings" | "steps" => 1.0..=512.0,
        "count" | "turns" | "repeat" => 1.0..=1000.0,
        "width" | "size" | "size2" | "height" | "power" | "strength_of_glow" => 0.0..=1e6,
        "distance" if !int => -1e6..=1e6,
        "twist" => -256.0..=256.0,
        _ if int => 0.0..=1e6,
        _ => -1e6..=1e6,
    }
}

fn is_angle(name: &str) -> bool {
    matches!(name, "angle" | "fov" | "rotation" | "rotate")
}

/// A number that can be dragged or typed. Small numbers move in small steps.
pub fn number<'a>(value: &'a mut f32, name: &str) -> DragValue<'a> {
    let angle = is_angle(name);
    let speed = if angle { 0.5 } else { (f64::from(value.abs()) * 0.012).clamp(0.002, 50.0) };
    DragValue::new(value)
        .speed(speed)
        .range(range(name, false))
        .max_decimals(if angle { 2 } else { 4 })
        .suffix(if angle { "°" } else { "" })
        .update_while_editing(false)
}

/// Three numbers in a row, marked with the colours of the axes.
pub fn vector_row(ui: &mut Ui, label: &str, hint: &str, v: &mut [f32; 3], name: &str) -> bool {
    row_of(ui, label, hint, |ui| vector(ui, v, label, name))
}

fn vector(ui: &mut Ui, v: &mut [f32; 3], label: &str, name: &str) -> bool {
    let width = (ui.available_width() - 8.0) / 3.0;
    let mut changed = false;
    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.spacing_mut().button_padding.x = 2.0;
        for (i, x) in v.iter_mut().enumerate() {
            let height = ui.spacing().interact_size.y;
            let field = number(x, name).max_decimals(if is_angle(name) { 1 } else { 3 }).clip_text(true);
            let r = ui.add_sized(vec2(width, height), field).accessible_name(format!("{label} {}", ["X", "Y", "Z"][i]));
            let bar = Rect::from_min_size(r.rect.left_top() + vec2(0.0, 4.0), vec2(2.0, r.rect.height() - 8.0));
            ui.painter().rect_filled(bar, 1.0, theme::AXES[i]);
            changed |= r.changed();
        }
    });
    changed
}

/// A list to choose one of. `none` adds a line for nothing.
pub fn choose(ui: &mut Ui, label: &str, now: Option<&str>, list: &[String], none: Option<&str>) -> Option<Option<String>> {
    let mut chosen = None;
    let text = now.or(none).unwrap_or("Choose...").to_owned();
    let shown = ComboBox::from_id_salt(label).selected_text(text).width(ui.available_width()).truncate().show_ui(ui, |ui| {
        if let Some(n) = none
            && ui.selectable_label(now.is_none(), n).clicked()
        {
            chosen = Some(None);
        }
        for x in list {
            if ui.selectable_label(now == Some(x), x).clicked() {
                chosen = Some(Some(x.clone()));
            }
        }
    });
    shown.response.accessible_name(label);
    chosen
}

/// A colour, linear.
pub fn color(ui: &mut Ui, c: &mut [f32; 3]) -> Response {
    ui.spacing_mut().interact_size.x = ui.available_width();
    let hex = c.map(|x| (to_srgb(x.clamp(0.0, 1.0)) * 255.0).round() as u8);
    let r = ui.color_edit_button_rgb(c);
    r.on_hover_text(format!("#{:02x}{:02x}{:02x}", hex[0], hex[1], hex[2]))
}

fn as_vector(v: &Value) -> Option<[f32; 3]> {
    serde_json::from_value(v.clone()).ok()
}

/// Whether a parameter has a field at all: not lists, selections and places in data.
fn has_field(p: &Param) -> bool {
    matches!(p.ty.as_str(), "num" | "int" | "bool" | "string" | "color" | "[num,num,num]") || p.ty.contains('|') && !p.ty.contains('[')
}

/// A field for each parameter that `useful` lets through. `guess` stands in for numbers that were left
/// out, which show as "auto". Returns whether something changed.
pub fn fields(
    ui: &mut Ui,
    params: &[Param],
    values: &mut Map<String, Value>,
    names: &Names,
    useful: &dyn Fn(&str) -> bool,
    guess: &dyn Fn(&str) -> f64,
    word: &dyn Fn(&str) -> Option<&'static str>,
) -> bool {
    let mut changed = false;
    for p in params.iter().filter(|p| has_field(p) && useful(&p.name)) {
        let label = word(&p.name).map_or_else(|| title(&p.name), str::to_owned);
        let now = values.get(&p.name).cloned();
        let set = |values: &mut Map<String, Value>, v: Value| {
            values.insert(p.name.clone(), v);
        };
        let new = row_of(ui, &label, &p.doc, |ui| match p.ty.as_str() {
            "bool" => {
                let mut b = now.as_ref().and_then(Value::as_bool).unwrap_or(false);
                let r = ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.checkbox(&mut b, "")).inner;
                r.accessible_name(&label).changed().then_some(Value::Bool(b))
            }
            "num" | "int" => {
                let int = p.ty == "int";
                let auto = now.is_none();
                let mut x = now.as_ref().and_then(Value::as_f64).unwrap_or_else(|| guess(&p.name));
                let speed = match (int, is_angle(&p.name)) {
                    (true, _) => 0.08,
                    (_, true) => 0.5,
                    _ => (x.abs() * 0.012).clamp(0.002, 50.0),
                };
                let mut field = DragValue::new(&mut x)
                    .speed(speed)
                    .range(range(&p.name, int))
                    .max_decimals(if int { 0 } else { 4 })
                    .suffix(if is_angle(&p.name) { "°" } else { "" })
                    .update_while_editing(false);
                if auto {
                    field = field.custom_formatter(|_, _| "auto".into());
                }
                let r = ui.add(field).accessible_name(&label);
                r.changed().then(|| if int { Value::from(x.round() as i64) } else { Value::from(x) })
            }
            "[num,num,num]" => {
                let mut v = now.as_ref().and_then(as_vector).unwrap_or_default();
                vector(ui, &mut v, &label, &p.name).then(|| Value::from(v.to_vec()))
            }
            "color" => {
                let mut c = now
                    .as_ref()
                    .and_then(|v| serde_json::from_value::<Color>(v.clone()).ok())
                    .and_then(|c| c.linear().ok())
                    .unwrap_or([1.0; 3]);
                color(ui, &mut c).accessible_name(&label).changed().then(|| Value::from(c.to_vec()))
            }
            "string" => {
                let list = match p.name.as_str() {
                    "object" | "tool" | "around" | "offset_object" | "parent" | "into" => Some(&names.objects),
                    "material" => Some(&names.materials),
                    _ => None,
                };
                let text = now.as_ref().and_then(Value::as_str).unwrap_or_default().to_owned();
                match list {
                    Some(list) => {
                        let none = (!p.required).then_some("None");
                        let now = Some(text.as_str()).filter(|t| !t.is_empty());
                        choose(ui, &label, now, list, none).map(|c| c.map_or(Value::Null, Value::from))
                    }
                    None => {
                        // Kept while it is being written; taken when done.
                        let id = ui.make_persistent_id(("text", &p.name));
                        let mut draft = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| text.clone());
                        let r = ui.text_edit_singleline(&mut draft).accessible_name(&label);
                        if r.lost_focus() {
                            ui.data_mut(|d| d.remove_temp::<String>(id));
                            (draft != text).then(|| Value::from(draft))
                        } else {
                            if r.has_focus() {
                                ui.data_mut(|d| d.insert_temp(id, draft));
                            }
                            None
                        }
                    }
                }
            }
            choices => {
                let text = now.as_ref().and_then(Value::as_str).unwrap_or_default().to_owned();
                let mut chosen = None;
                let list = ComboBox::from_id_salt(&p.name).selected_text(title(&text)).width(ui.available_width());
                let shown = list.show_ui(ui, |ui| {
                    for c in choices.split('|') {
                        if ui.selectable_label(c == text, title(c)).clicked() {
                            chosen = Some(Value::from(c));
                        }
                    }
                });
                shown.response.accessible_name(&label);
                chosen
            }
        });
        if let Some(v) = new {
            set(values, v);
            changed = true;
        }
    }
    changed
}
