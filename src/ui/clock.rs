//! The strip below the board: what it will take, what it is doing, how it went.

use super::theme::{ALARM, AMBER, CLOCK, RETURN, body, strong};
use super::widgets::{Part, bar, one_line, primary, quiet, reading, say};
use super::{App, Job};
use crate::engine::Report;
use crate::error::Fail;
use crate::meter::{Basis, Estimate, Phase, View};
use crate::model::{Side, count, duration, size, speed};
use eframe::egui::{self, Align, Align2, Color32, Layout, Pos2, Rect, Sense, Shape, Stroke, Ui, UiBuilder, pos2, vec2};

const NONE: &str = "–";

pub fn link_speed(mbps: u32) -> String {
    if mbps < 1000 { format!("{mbps} Mbps") } else { format!("{} Gbps", mbps / 1000) }
}
pub fn promise(e: &Estimate) -> String {
    let (time, pace) = (duration(e.seconds), speed(e.speed));
    match e.basis {
        Basis::Measured => format!("Estimated time: {time}, at {pace}. Based on this phone's last measured speed."),
        Basis::Link(_) => format!("Estimated time: {time}, at {pace}. A rough guess from the USB connection."),
    }
}

impl App {
    pub(super) fn clock(&mut self, ui: &mut Ui, rect: Rect) {
        ui.painter().rect_filled(rect, 0, CLOCK.ground);
        let inner = rect.shrink2(vec2(32.0, 20.0));
        let mut child = ui.new_child(UiBuilder::new().id_salt("clock").max_rect(inner).layout(Layout::top_down(Align::LEFT)));
        child.set_clip_rect(rect);
        let ui = &mut child;
        match &self.job {
            Job::Running { meter, back } => {
                let (meter, view) = (meter.clone(), meter.view());
                let title = if meter.pausing() { "Pausing safely…".into() } else { doing(&view, *back) };
                if live(ui, inner, &view, &title, Some("Pause")) {
                    meter.pause();
                }
            }
            Job::Testing(meter) => {
                let (meter, view) = (meter.clone(), meter.view());
                let title = if view.phase == Phase::Looking {
                    "Preparing a throwaway test file…"
                } else {
                    "Measuring speed with a throwaway file"
                };
                if live(ui, inner, &view, title, Some("Stop")) {
                    meter.pause();
                }
            }
            Job::Stopped { why, view } => {
                let (why, view) = (why.clone(), view.clone());
                live(ui, inner, &view, "", None);
                self.stopped_row(ui, inner, &why);
            }
            Job::Done { report, view } => {
                let (report, view) = (report.clone(), view.clone());
                self.done_strip(ui, &report, &view);
            }
            _ if self.unfinished.is_some() => {
                let ready = self.device().is_some();
                say(ui, "A swap is waiting to be finished", strong(22.0), CLOCK.ink);
                ui.horizontal(|ui| {
                    let text = if ready {
                        "Nothing was lost. Carry on from where it stopped."
                    } else {
                        "Nothing was lost. Reconnect the phone to carry on."
                    };
                    say(ui, text, body(15.5), CLOCK.soft);
                    self.resume_buttons(ui, ready);
                });
            }
            _ => self.idle(ui, inner),
        }
    }

    fn idle(&mut self, ui: &mut Ui, inner: Rect) {
        let preparing = matches!(self.job, Job::Preparing);
        let ready = self.device().is_some();
        let mut right = ui.new_child(UiBuilder::new().id_salt("go").max_rect(inner).layout(Layout::right_to_left(Align::Center)));
        let (up, down) = self.chosen();
        if self.moving.is_empty() {
            let title = if self.library.folders.is_empty() { "Trade places, not storage" } else { "Choose what changes sides" };
            say(ui, title, strong(22.0), CLOCK.ink);
            let seen = self.device().map(|d| self.library.speeds.seen(&d.serial)).unwrap_or_default();
            let text = match (seen.to_phone, seen.to_pc) {
                (Some(up), Some(down)) => format!("Last measured: {} to the phone, {} to the PC.", speed(up), speed(down)),
                _ if ready && !self.library.folders.is_empty() => "Drag a folder across the middle, or use its button.".into(),
                _ => "Swaps large folders between a PC and a phone, even when neither has room for both.".to_owned(),
            };
            say(ui, text, body(15.5), CLOCK.soft);
        } else {
            let column = |x: f32, w: f32| Rect::from_min_size(inner.min + vec2(x, 0.0), vec2(w, 66.0));
            reading(ui, column(0.0, 160.0), "To move", &size(up + down), 38.0, CLOCK.ink, CLOCK);
            if let Some(e) = self.estimate(up, down) {
                reading(ui, column(178.0, 190.0), "Estimated speed", &speed(e.speed), 38.0, CLOCK.ink, CLOCK);
                reading(ui, column(390.0, 190.0), "Estimated time", &duration(e.seconds), 38.0, AMBER, CLOCK);
                let basis = match e.basis {
                    Basis::Measured => "Based on this phone's last measured speed".to_owned(),
                    Basis::Link(mbps) => format!("A rough guess from the {} connection", link_speed(mbps)),
                };
                ui.painter().text(pos2(inner.left() + 178.0, inner.bottom() + 4.0), Align2::LEFT_BOTTOM, basis, body(13.5), CLOCK.soft);
            } else {
                ui.painter().text(
                    inner.min + vec2(178.0, 32.0),
                    Align2::LEFT_TOP,
                    "Measure speed for an estimate.",
                    body(15.0),
                    CLOCK.soft,
                );
            }
            right.add_enabled_ui(ready && !preparing, |ui| {
                if primary(ui, if preparing { "Checking both sides…" } else { "Review swap" }).clicked() {
                    self.prepare(ui.ctx());
                }
            });
        }
        if ready && !preparing {
            let hint = "Sends a 512 MB throwaway file both ways, then deletes it.";
            if quiet(&mut right, "Measure speed", CLOCK).on_hover_text(hint).clicked() {
                self.test_speed(right.ctx());
            }
        }
    }

    fn resume_buttons(&mut self, ui: &mut Ui, ready: bool) {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_enabled_ui(ready, |ui| {
                if primary(ui, "Resume").clicked() {
                    self.start(ui.ctx(), None, false);
                }
                if quiet(ui, "Put everything back", CLOCK).clicked() {
                    self.confirm_back = true;
                }
            });
        });
    }
    fn stopped_row(&mut self, ui: &mut Ui, inner: Rect, why: &Fail) {
        let ready = self.device().is_some();
        let row = Rect::from_min_size(inner.min, vec2(inner.width(), 42.0));
        let mut buttons = ui.new_child(UiBuilder::new().id_salt("stopped").max_rect(row).layout(Layout::left_to_right(Align::Center)));
        self.resume_buttons(&mut buttons, ready);
        let room = Rect::from_min_size(inner.min, vec2(inner.width() - 320.0, 42.0));
        let mut text = ui.new_child(UiBuilder::new().id_salt("why").max_rect(room).layout(Layout::left_to_right(Align::Center)));
        match why {
            Fail::Paused => say(&mut text, "Paused. It's safe to unplug.", strong(19.0), CLOCK.ink),
            Fail::Disconnected(_) if ready => say(&mut text, "The phone is back. Resume when you're ready.", strong(19.0), CLOCK.ink),
            Fail::Disconnected(_) => {
                say(&mut text, "The phone was disconnected. Nothing was lost. Reconnect it to carry on.", strong(16.0), ALARM)
            }
            Fail::Other(e) => say(&mut text, e.clone(), body(16.0), ALARM),
        };
    }

    fn done_strip(&mut self, ui: &mut Ui, report: &Report, view: &View) {
        ui.horizontal(|ui| {
            say(ui, "Swap complete", strong(24.0), CLOCK.ink);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary(ui, "Done").clicked() {
                    self.job = Job::Idle;
                }
            });
        });
        let top = ui.cursor().min + vec2(0.0, 4.0);
        let pace = |v: Option<f64>| v.map_or(NONE.into(), speed);
        let values = [
            ("Moved", size(report.bytes)),
            (if self.spent.is_some() { "Time" } else { "Time since resuming" }, duration(self.spent.unwrap_or(view.elapsed))),
            ("Average speed", pace(view.average)),
            ("Fastest", pace(view.fastest)),
            ("Files matched by SHA-256", report.files.to_string()),
        ];
        let step = (ui.available_width() / values.len() as f32).min(200.0);
        for (i, (label, value)) in values.into_iter().enumerate() {
            let color = if i == 0 { AMBER } else { CLOCK.ink };
            reading(ui, Rect::from_min_size(top + vec2(step * i as f32, 0.0), vec2(step - 8.0, 60.0)), label, &value, 30.0, color, CLOCK);
        }
        ui.add_space(72.0);
        egui::ScrollArea::vertical().id_salt("notes").max_height(48.0).show(ui, |ui| {
            for note in &report.notes {
                say(ui, note, body(14.5), CLOCK.ink);
            }
            if report.notes.is_empty() {
                say(ui, "You can unplug the phone. If you won't swap again soon, turn USB debugging off, and Auto Blocker back on if you use it.", body(14.5), CLOCK.soft);
            }
        });
    }
}

fn doing(view: &View, back: bool) -> String {
    match view.phase {
        Phase::Looking if back => "Turning back…".into(),
        Phase::Looking => "Looking at both devices…".into(),
        Phase::Copying => format!("Copying {} to the {}", view.folder, if view.from == Some(Side::Pc) { "phone" } else { "PC" }),
        Phase::Checking => "Comparing both copies by SHA-256".into(),
        Phase::Releasing => "Copies match. Removing those originals".into(),
        Phase::Finishing => "Finishing…".into(),
    }
}

/// The running display. Returns true when its button is pressed.
fn live(ui: &mut Ui, inner: Rect, view: &View, title: &str, button: Option<&str>) -> bool {
    let mut pressed = false;
    if let Some(text) = button {
        let row = Rect::from_min_size(inner.min, vec2(inner.width(), 40.0));
        let mut row = ui.new_child(UiBuilder::new().id_salt("title").max_rect(row).layout(Layout::right_to_left(Align::Center)));
        pressed = quiet(&mut row, text, CLOCK).clicked();
        row.with_layout(Layout::left_to_right(Align::Center), |ui| one_line(ui, title, strong(19.0), CLOCK.ink));
    }
    let top = inner.top() + 50.0;
    let color = if view.from == Some(Side::Phone) { RETURN } else { AMBER };
    let pace = |v: Option<f64>| v.map_or(NONE.into(), speed);
    let at = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(pos2(inner.left() + x, top + y), vec2(w, h));
    let right = 200.0;
    reading(ui, at(0.0, 0.0, 210.0, 84.0), "Speed now", &pace(view.current), 54.0, color, CLOCK);
    reading(ui, at(0.0, 92.0, 100.0, 46.0), "Average", &pace(view.average), 21.0, CLOCK.ink, CLOCK);
    reading(ui, at(112.0, 92.0, 100.0, 46.0), "Estimated", &pace(view.expected), 21.0, CLOCK.ink, CLOCK);
    reading(
        ui,
        at(inner.width() - right, 0.0, right, 84.0),
        "Time left",
        &view.seconds_left.map_or(NONE.into(), duration),
        42.0,
        CLOCK.ink,
        CLOCK,
    );
    reading(ui, at(inner.width() - right, 92.0, 92.0, 46.0), "Elapsed", &duration(view.elapsed), 21.0, CLOCK.ink, CLOCK);
    reading(ui, at(inner.width() - right + 104.0, 92.0, 96.0, 46.0), "Fastest", &pace(view.fastest), 21.0, CLOCK.ink, CLOCK);
    graph(ui, at(236.0, 0.0, inner.width() - right - 236.0 - 28.0, 140.0), view);

    let rest = Rect::from_min_max(pos2(inner.left(), top + 154.0), inner.max);
    let mut row = ui.new_child(UiBuilder::new().id_salt("total").max_rect(rest));
    let share = |b: u64| b as f32 / view.total.max(1) as f32;
    let copied = view.done.saturating_sub(view.settled);
    let parts = [Part { share: share(view.settled), color: CLOCK.ink }, Part { share: share(copied), color }];
    bar(&mut row, 10.0, CLOCK, &parts, None).on_hover_text(format!(
        "{} moved and matched\n{} copied, not checked yet",
        size(view.settled),
        size(copied)
    ));
    row.horizontal(|ui| {
        say(ui, format!("{:.0}%", (share(view.done) * 100.0).floor()), strong(14.5), CLOCK.ink);
        let files = format!("{} of {}", view.files_settled, count(view.files_total, "file", "files"));
        say(ui, format!("{} of {} copied · {files} finished", size(view.done), size(view.total)), body(14.5), CLOCK.soft);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| one_line(ui, &view.file, body(13.5), CLOCK.soft));
    });
    pressed
}

/// Speed over the whole run. Point at it to read any moment.
fn graph(ui: &Ui, rect: Rect, view: &View) {
    if rect.width() < 120.0 {
        return;
    }
    let response = ui.interact(rect, ui.scope_id().with("graph"), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Speed over time"));
    let painter = ui.painter().with_clip_rect(rect.expand(6.0));
    let plot = Rect::from_min_max(rect.min + vec2(0.0, 10.0), rect.max - vec2(0.0, 18.0));
    let top = view.fastest.unwrap_or(0.0).max(view.expected.unwrap_or(0.0)).max(1.0) * 1.14;
    let end = view.samples.last().map_or(0.0, |s| s.at).max(10.0);
    let spot = |at: f64, speed: f64| -> Pos2 {
        pos2(plot.left() + plot.width() * (at / end) as f32, plot.bottom() - plot.height() * (speed / top) as f32)
    };
    for pair in view.samples.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if a.speed <= 0.0 && b.speed <= 0.0 {
            continue;
        }
        let color = if b.from == Some(Side::Phone) { RETURN } else { AMBER };
        let (p, q) = (spot(a.at, a.speed), spot(b.at, b.speed));
        let area = vec![p, q, pos2(q.x, plot.bottom()), pos2(p.x, plot.bottom())];
        painter.add(Shape::convex_polygon(area, color.gamma_multiply(0.2), Stroke::NONE));
        painter.line_segment([p, q], Stroke::new(2.0, color));
    }
    painter.hline(plot.x_range(), plot.bottom(), Stroke::new(1.0, CLOCK.line));
    let guide = |value: f64, text: &str, color: Color32, align: Align2, x: f32| {
        let y = spot(0.0, value).y;
        painter.extend(Shape::dashed_line(&[pos2(plot.left(), y), pos2(plot.right(), y)], Stroke::new(1.0, color), 5.0, 5.0));
        painter.text(pos2(x, y - 2.0), align, text, body(12.5), color);
    };
    if let Some(v) = view.expected {
        guide(v, "estimated", CLOCK.soft, Align2::LEFT_BOTTOM, plot.left());
    }
    if let Some(v) = view.average.filter(|_| view.samples.len() > 4) {
        guide(v, "average", CLOCK.ink, Align2::RIGHT_BOTTOM, plot.right());
    }
    painter.text(rect.left_bottom(), Align2::LEFT_BOTTOM, "Speed since the start", body(12.5), CLOCK.soft);
    painter.text(rect.right_bottom(), Align2::RIGHT_BOTTOM, duration(end), body(12.5), CLOCK.soft);

    if let Some(at) = response.hover_pos() {
        let time = f64::from((at.x - plot.left()) / plot.width()) * end;
        if let Some(s) = view.samples.iter().min_by(|a, b| (a.at - time).abs().total_cmp(&(b.at - time).abs())) {
            let p = spot(s.at, s.speed);
            painter.vline(p.x, plot.y_range(), Stroke::new(1.0, CLOCK.ink));
            painter.circle_filled(p, 4.0, CLOCK.ink);
            let what = match (s.speed > 0.0, s.from) {
                (false, _) => "Not copying".to_owned(),
                (_, Some(Side::Phone)) => format!("{} to the PC", speed(s.speed)),
                _ => format!("{} to the phone", speed(s.speed)),
            };
            response.on_hover_text_at_pointer(format!("{what}\n{} in", duration(s.at)));
        }
    }
}
