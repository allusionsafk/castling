use super::theme::{AMBER, INK, Skin, body, digits, strong};
use eframe::egui::{self, Align2, Color32, CornerRadius, Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

/// The one thing to do next.
pub fn primary(ui: &mut Ui, text: &str) -> Response {
    styled(ui, text, AMBER, INK, Stroke::NONE)
}
pub fn quiet(ui: &mut Ui, text: &str, skin: Skin) -> Response {
    styled(ui, text, Color32::TRANSPARENT, skin.ink, Stroke::new(1.0, skin.line))
}
fn styled(ui: &mut Ui, text: &str, fill: Color32, ink: Color32, stroke: Stroke) -> Response {
    let label = RichText::new(text).font(strong(14.5)).color(ink);
    let response = ui.add(egui::Button::new(label).fill(fill).stroke(stroke).corner_radius(8).min_size(vec2(44.0, 38.0)));
    if ui.is_enabled() && response.hovered() {
        ui.painter().rect_filled(response.rect, 8, ink.gamma_multiply(0.09));
    }
    focus_ring(ui, &response);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
/// Text-only button for small actions.
pub fn link(ui: &mut Ui, text: &str, skin: Skin) -> Response {
    let label = RichText::new(text).font(body(14.0)).color(skin.soft).underline();
    let response = ui.add(egui::Button::new(label).frame(false).min_size(vec2(24.0, 28.0)));
    focus_ring(ui, &response);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
/// One of a few, side by side. Returns whether it changed.
pub fn choice<T: Copy + PartialEq>(ui: &mut Ui, options: &[(T, &str)], chosen: &mut T, skin: Skin) -> bool {
    let before = *chosen;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (value, name) in options {
            let on = *value == *chosen;
            let (fill, ink) = if on { (skin.ink, skin.ground) } else { (Color32::TRANSPARENT, skin.ink) };
            let response = styled(ui, name, fill, ink, Stroke::new(1.0, skin.line));
            response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, *name));
            if response.clicked() {
                *chosen = *value;
            }
        }
    });
    *chosen != before
}
pub fn focus_ring(ui: &Ui, response: &Response) {
    if response.has_focus() {
        ui.painter().rect_stroke(response.rect.expand(3.0), 10, Stroke::new(2.0, AMBER), StrokeKind::Outside);
    }
}

pub fn say(ui: &mut Ui, text: impl Into<String>, font: egui::FontId, color: Color32) -> Response {
    ui.label(RichText::new(text).font(font).color(color))
}
/// One line that shortens instead of wrapping, with the whole text on hover.
pub fn one_line(ui: &mut Ui, text: &str, font: egui::FontId, color: Color32) -> Response {
    ui.add(egui::Label::new(RichText::new(text).font(font).color(color)).truncate())
}

/// Numbers whose digits all take the same room, so a live value never jitters.
/// Units are set smaller, on the same baseline.
fn number(ui: &Ui, left_top: Pos2, text: &str, size: f32, color: Color32) {
    let painter = ui.painter();
    let lay = |c: char, size: f32| painter.layout_no_wrap(c.to_string(), digits(size), color);
    let ascent = |g: &egui::Galley| g.rows.first().and_then(|r| r.glyphs.first()).map_or(0.0, |g| g.pos.y);
    let baseline = ascent(&lay('0', size));
    let mut x = left_top.x;
    for c in text.chars() {
        let small = c.is_alphabetic() || c == '/';
        let size = if small { size * 0.52 } else { size };
        let galley = lay(c, size);
        let width = if c.is_ascii_digit() { "0468".chars().map(|d| lay(d, size).size().x).fold(0.0, f32::max) } else { galley.size().x };
        let at = pos2(x + (width - galley.size().x) / 2.0, left_top.y + baseline - ascent(&galley));
        painter.galley(at, galley, color);
        x += if c == ' ' { size * 0.14 } else { width };
    }
}

/// A labelled reading. Screen readers hear it as one sentence.
pub fn reading(ui: &mut Ui, rect: Rect, label: &str, value: &str, size: f32, color: Color32, skin: Skin) {
    let response = ui.interact(rect, ui.scope_id().with(("reading", label)), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{label}: {value}")));
    ui.painter().text(rect.left_top(), Align2::LEFT_TOP, label, body(13.5), skin.soft);
    number(ui, rect.left_top() + vec2(0.0, 18.0), value, size, color);
}

pub struct Part {
    pub share: f32,
    pub color: Color32,
}
/// A storage bar. `after` marks where the used part will end once the swap is done.
pub fn bar(ui: &mut Ui, height: f32, skin: Skin, parts: &[Part], after: Option<f32>) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let radius = CornerRadius::same((height / 2.0).min(6.0) as u8);
    ui.painter().rect_filled(rect, radius, skin.bar);
    let mut x = rect.left();
    for part in parts {
        let next = (x + rect.width() * part.share).min(rect.right());
        if next - x > 0.5 {
            let clip = Rect::from_min_max(pos2(x, rect.top()), pos2(next, rect.bottom()));
            ui.painter().with_clip_rect(clip).rect_filled(rect, radius, part.color);
        }
        x = next;
    }
    if let Some(after) = after {
        let x = rect.left() + rect.width() * after.clamp(0.0, 1.0);
        ui.painter().vline(x, rect.expand2(vec2(0.0, 5.0)).y_range(), Stroke::new(3.0, skin.ink));
        ui.painter().vline(x, rect.expand2(vec2(0.0, 4.0)).y_range(), Stroke::new(1.5, AMBER));
    }
    response
}
