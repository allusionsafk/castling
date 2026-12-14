//! The two halves, and the folders that sit on them.

use super::theme::{self, AMBER, INK, Skin, body, strong};
use super::widgets::{Part, bar, focus_ring, link, one_line, primary, quiet, say};
use super::{App, Found, Job, Link};
use crate::library::PHONE_HOME;
use crate::meter::{Crossing, Phase};
use crate::model::{Folder, Side, check_phone_root, count, size};
use crate::pc;
use eframe::egui::{
    self, Align, Align2, Color32, Id, Layout, Margin, Rect, RichText, Sense, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2,
};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const CARD: f32 = 74.0;
const GET_ADB: &str = "https://developer.android.com/tools/releases/platform-tools";
/// Text on an amber card.
const ON_AMBER: Color32 = Color32::from_rgb(0x4A, 0x35, 0x05);

fn skin(side: Side) -> Skin {
    if side == Side::Pc { theme::PC } else { theme::PHONE }
}
fn name_of(side: Side) -> &'static str {
    if side == Side::Pc { "PC" } else { "phone" }
}
fn drive_name(path: &Path) -> String {
    path.display().to_string().trim_end_matches('\\').to_owned()
}

impl App {
    pub(super) fn board(&mut self, ui: &mut Ui, rect: Rect) {
        let (left, right) = rect.split_left_right_at_fraction(0.5);
        ui.painter().rect_filled(left, 0, theme::PC.ground);
        ui.painter().rect_filled(right, 0, theme::PHONE.ground);
        let mut toggled = None;
        for (side, half) in [(Side::Pc, left), (Side::Phone, right)] {
            let inner = half.shrink2(vec2(32.0, 26.0));
            let mut child = ui.new_child(UiBuilder::new().id_salt(name_of(side)).max_rect(inner).layout(Layout::top_down(Align::LEFT)));
            child.set_clip_rect(half);
            self.header(&mut child, side);
            child.add_space(14.0);
            egui::ScrollArea::vertical().id_salt("cards").auto_shrink([false, false]).show(&mut child, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                if side == Side::Phone && self.device().is_none() && !self.busy() {
                    self.connect_help(ui);
                    ui.add_space(10.0);
                }
                self.cards(ui, side, rect, &mut toggled);
                self.add_buttons(ui, side);
            });
        }
        self.track(ui, rect);
        // Only once both halves are drawn, or the card would appear on each.
        if let Some(name) = toggled {
            if !self.moving.remove(&name) {
                self.moving.insert(name);
            }
            if matches!(self.job, Job::Done { .. }) {
                self.job = Job::Idle;
            }
        }
    }

    fn header(&mut self, ui: &mut Ui, side: Side) {
        let skin = skin(side);
        ui.horizontal(|ui| {
            let title = match (side, &self.link, &self.phone_name) {
                (Side::Pc, ..) => "This PC".to_owned(),
                (_, Link::Ready(_), Some(name)) => name.clone(),
                (_, Link::Ready(d), None) => d.model.clone(),
                _ => "Phone".into(),
            };
            say(ui, title, strong(27.0), skin.ink);
            if side == Side::Phone
                && let Some(mbps) = self.device().and_then(|d| d.link_mbps)
            {
                let slow = mbps < 1000;
                let text = format!("USB {}", super::clock::link_speed(mbps));
                say(ui, text, body(14.0), if slow { AMBER } else { skin.soft }).on_hover_text(if slow {
                    "This is a USB 2 connection. A USB 3 cable in a faster port can be several times quicker."
                } else {
                    "What the cable and both ports agreed on. Real copies are always slower."
                });
            }
        });
        let drives: Vec<PathBuf> = match side {
            Side::Pc => {
                let mut set: BTreeSet<PathBuf> = self.library.folders.iter().map(|f| pc::volume(&f.pc)).collect();
                if set.is_empty() {
                    set.insert(pc::volume(&self.state));
                }
                set.into_iter().collect()
            }
            Side::Phone => vec![PathBuf::new()],
        };
        for drive in drives.iter().take(3) {
            let space = if side == Side::Pc { pc::space(drive).ok() } else { self.phone_space };
            let Some(space) = space.filter(|s| s.total > 0) else { continue };
            let (mut ours, mut leaving, mut arriving) = (0, 0, 0);
            if !self.busy() && self.unfinished.is_none() {
                for folder in self.library.folders.iter().filter(|f| side == Side::Phone || pc::volume(&f.pc) == *drive) {
                    let Some(seen) = self.place(folder) else { continue };
                    let moves = self.moving.contains(&folder.name);
                    if seen.on == side {
                        ours += seen.bytes;
                        leaving += if moves { seen.bytes } else { 0 };
                    } else if moves {
                        arriving += seen.bytes;
                    }
                }
            }
            let used = space.total - space.free;
            let share = |b: u64| b as f32 / space.total as f32;
            let changing = leaving + arriving > 0;
            let after = (used + arriving).saturating_sub(leaving);
            let place = if side == Side::Pc { format!(" on {}", drive_name(drive)) } else { String::new() };
            ui.horizontal(|ui| {
                say(ui, format!("{} free{place} of {}", size(space.free), size(space.total)), body(15.0), skin.soft);
                if changing {
                    let free = space.total.saturating_sub(after);
                    let text = if after > space.total { "Won't fit".into() } else { format!("{} after the swap", size(free)) };
                    say(ui, text, strong(15.0), if side == Side::Pc { INK } else { AMBER });
                }
            });
            let other = used.saturating_sub(ours);
            let parts = [Part { share: share(other), color: skin.soft.gamma_multiply(0.7) }, Part { share: share(ours), color: skin.ink }];
            bar(ui, 12.0, skin, &parts, changing.then(|| share(after))).on_hover_text(format!(
                "Folders in Castling: {}\nEverything else: {}\nFree: {}",
                size(ours),
                size(other),
                size(space.free)
            ));
        }
    }

    fn cards(&mut self, ui: &mut Ui, side: Side, board: Rect, toggled: &mut Option<String>) {
        // During a swap, show what is crossing instead of what could.
        let crossings = match &self.job {
            Job::Running { meter, .. } => meter.view().crossings,
            Job::Stopped { view, .. } => view.crossings.clone(),
            _ => Vec::new(),
        };
        if !crossings.is_empty() {
            crossings.iter().for_each(|c| crossing(ui, side, c));
            return;
        }
        if let Some(journal) = &self.unfinished {
            for (folder, to) in journal.moves().filter(|(_, to)| *to == side) {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), CARD), Sense::hover());
                plate(ui, rect, skin(side), AMBER);
                label(ui, rect, &folder.name, &format!("On its way to the {}", name_of(to)), skin(side), 0.0);
            }
            return;
        }
        for folder in self.library.folders.clone() {
            let Some(seen) = self.place(&folder) else {
                if side == Side::Pc {
                    self.lost_card(ui, &folder);
                }
                continue;
            };
            let moving = self.moving.contains(&folder.name);
            let at = if moving { seen.on.other() } else { seen.on };
            if side == at {
                self.card(ui, &folder, side, moving, board, toggled);
            } else if moving {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
                dashed(ui, rect, skin(side).soft.gamma_multiply(0.6));
                let text =
                    elide(ui.painter(), &format!("{} leaves from here", folder.name), body(14.0), skin(side).soft, rect.width() - 36.0);
                ui.painter().galley(rect.left_center() + vec2(18.0, -text.size().y / 2.0), text, skin(side).soft);
            }
        }
    }

    fn card(&mut self, ui: &mut Ui, folder: &Folder, side: Side, moving: bool, board: Rect, toggled: &mut Option<String>) {
        let Some(seen) = self.place(folder) else { return };
        let skin = skin(side);
        let id = Id::unique(("card", &folder.name));
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), CARD), Sense::hover());
        let fresh = matches!(self.found.get(&folder.name), Some(Found::At(_)));
        let can_move = fresh && self.device().is_some() && matches!(self.job, Job::Idle | Job::Done { .. });

        // Slide across from the side it came from.
        let t = ui.ctx().animate_bool_with_time(id.with("side"), moving, if self.motion { 0.28 } else { 0.0 });
        let travel = if moving { 1.0 - t } else { t };
        let offset = if side == Side::Phone { -travel } else { travel } * board.width() / 2.0;
        let response = ui.interact(rect, id, if can_move { Sense::drag() } else { Sense::hover() });
        // A press on the button reaches the card too, so a few points of movement don't count.
        let dragged = response.dragged() && response.total_drag_delta().is_some_and(|d| d.length() > 6.0);
        let shift = if dragged { response.total_drag_delta().unwrap_or_default() } else { vec2(offset, 0.0) };
        let drawn = rect.translate(shift);
        let in_flight = dragged || travel > 0.01;

        let layer = if in_flight { egui::LayerId::new(egui::Order::Foreground, id.with("flying")) } else { ui.layer_id() };
        let painter = egui::Painter::new(ui.ctx().clone(), layer, if in_flight { board } else { ui.clip_rect() });
        if dragged {
            dashed(ui, rect, skin.soft.gamma_multiply(0.6));
        }
        let lit = moving || dragged;
        let (fill, edge, ink, soft) = if lit { (AMBER, AMBER, INK, ON_AMBER) } else { (skin.card, skin.line, skin.ink, skin.soft) };
        painter.rect(drawn, 12, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
        let name = elide(&painter, &folder.name, strong(17.0), ink, rect.width() - 170.0);
        painter.galley(drawn.left_top() + vec2(18.0, 15.0), name, ink);
        let detail = match self.found.get(&folder.name) {
            Some(Found::Looking) => "Measuring…".into(),
            Some(Found::Away) => format!("{} on the phone when last seen", size(seen.bytes)),
            _ => format!("{} · {}", size(seen.bytes), count(seen.files, "file", "files")),
        };
        painter.text(drawn.left_top() + vec2(18.0, 41.0), Align2::LEFT_TOP, detail, body(14.0), soft);

        if !in_flight {
            let text = match (moving, side) {
                (true, _) => "Undo",
                (false, Side::Pc) => "To phone →",
                (false, Side::Phone) => "← To PC",
            };
            let area = Rect::from_min_max(pos2(rect.right() - 150.0, rect.top()), rect.right_bottom() - vec2(14.0, 0.0));
            let mut child =
                ui.new_child(UiBuilder::new().id_salt(("move", &folder.name)).max_rect(area).layout(Layout::right_to_left(Align::Center)));
            let colors = Skin { ink, line: if lit { INK.gamma_multiply(0.35) } else { skin.line }, ..skin };
            let button = child.add_enabled_ui(can_move, |ui| quiet(ui, text, colors)).inner;
            button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, can_move, format!("{text}: {}", folder.name)));
            if button.clicked() {
                *toggled = Some(folder.name.clone());
            }
        }
        if dragged {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if response.hovered() && can_move {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        if response.drag_stopped()
            && let Some(at) = response.interact_pointer_pos()
            && (at.x < board.center().x) != (side == Side::Pc)
        {
            *toggled = Some(folder.name.clone());
        }
        response.context_menu(|ui| {
            if seen.on == Side::Pc && ui.button("Show in File Explorer").clicked() {
                let _ = std::process::Command::new("explorer").arg(&folder.pc).spawn();
                ui.close();
            }
            if ui.button("Remove from this list (files stay)").clicked() {
                self.forget(&folder.name);
                ui.close();
            }
        });
        if !dragged {
            let place =
                if seen.on == Side::Pc { folder.pc.display().to_string() } else { folder.phone.replace("/sdcard", "Internal storage") };
            response.clone().on_hover_text(format!("{place}\nDrag it across, or use the button. Right-click for more."));
        }
        focus_ring(ui, &response);
    }

    /// Folders that can't be placed still deserve an explanation.
    fn lost_card(&mut self, ui: &mut Ui, folder: &Folder) {
        let text = match self.found.get(&folder.name) {
            None | Some(Found::Looking) => "Measuring…".to_owned(),
            Some(Found::Away) => "Connect the phone to find this folder.".into(),
            Some(Found::Split) => "There are files on both the PC and the phone. Keep one copy, then choose Measure again.".into(),
            Some(Found::Missing) => "Not found on this PC or this phone.".into(),
            Some(Found::Trouble(e)) => e.clone(),
            Some(Found::At(_)) => return,
        };
        let mut forget = false;
        egui::Frame::new().fill(theme::PC.bar).corner_radius(12).inner_margin(Margin::symmetric(18, 12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            one_line(ui, &folder.name, strong(17.0), theme::PC.ink);
            say(ui, text, body(14.0), theme::PC.soft);
            forget = link(ui, "Remove from this list", theme::PC).clicked();
        });
        if forget {
            self.forget(&folder.name);
        }
    }

    fn add_buttons(&mut self, ui: &mut Ui, side: Side) {
        if self.busy() || self.unfinished.is_some() {
            return;
        }
        let skin = skin(side);
        if side == Side::Pc {
            if self.library.folders.is_empty() {
                say(ui, "Start with a large folder", strong(20.0), skin.ink);
                say(
                    ui,
                    "A game you aren't playing, old footage, a photo archive. Add one here, or drop it on this window.",
                    body(16.0),
                    skin.soft,
                );
                ui.add_space(4.0);
            }
            ui.horizontal(|ui| {
                if quiet(ui, "Add a PC folder…", skin).clicked() {
                    self.add_pc();
                }
                if !self.library.folders.is_empty() && link(ui, "Measure again", skin).clicked() {
                    self.look();
                }
            });
        } else if self.device().is_some() && quiet(ui, "Add a phone folder…", skin).clicked() {
            self.list_phone(ui.ctx());
        }
    }

    fn connect_help(&mut self, ui: &mut Ui) {
        let skin = theme::PHONE;
        let trouble;
        let steps: &[&str] = match &self.link {
            Link::Waiting => &["Looking for your phone…"],
            Link::Ready(_) => &[],
            Link::Trouble(e) => {
                trouble = e.clone();
                &[trouble.as_str()]
            }
            Link::Locked => &["Unlock your phone.", "Tap Allow when it asks about USB debugging."],
            Link::Several => &["More than one Android device is connected. Leave only the phone you want to use."],
            Link::Wireless => &["This phone is connected over Wi-Fi. Use a USB cable instead: it is faster and steadier."],
            Link::Nobody => &[
                "Connect your Android phone with a USB 3 data cable.",
                "On the phone, open Settings, then About phone, and tap Build number seven times.",
                "In Developer options, turn on USB debugging.",
            ],
            Link::NoAdb => {
                say(ui, "Castling needs Google's free platform-tools to talk to your phone.", body(16.0), skin.ink);
                let mut picked = None;
                ui.horizontal_wrapped(|ui| {
                    if primary(ui, "Get them from Google").clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(GET_ADB));
                    }
                    if quiet(ui, "I have adb.exe…", skin).clicked() {
                        picked = rfd::FileDialog::new().set_title("Choose adb.exe").add_filter("adb.exe", &["exe"]).pick_file();
                    }
                });
                if let Some(path) = picked {
                    self.library.adb = Some(path.clone());
                    if let Ok(mut adb) = self.adb.lock() {
                        *adb = Some(path);
                    }
                    self.save();
                }
                &["Unzip the download, then choose adb.exe inside it."]
            }
        };
        for (i, step) in steps.iter().enumerate() {
            ui.horizontal_top(|ui| {
                if steps.len() > 1 {
                    say(ui, (i + 1).to_string(), strong(16.0), AMBER);
                }
                ui.add(egui::Label::new(RichText::new(*step).font(body(16.0)).color(skin.ink)).wrap());
            });
        }
    }

    /// Pieces crossing the middle, at a pace set by the real speed.
    fn track(&self, ui: &Ui, board: Rect) {
        let Job::Running { meter, .. } = &self.job else { return };
        let view = meter.view();
        let (Phase::Copying, Some(from), Some(speed)) = (view.phase, view.from, view.current) else { return };
        let y = board.bottom() - 26.0;
        let (a, b) = (board.center().x - 110.0, board.center().x + 110.0);
        let pace = (speed / (200.0 * 1_048_576.0)).clamp(0.08, 2.5);
        let phase = if self.motion { (ui.input(|i| i.time) * pace).fract() as f32 } else { 0.5 };
        for i in 0..6 {
            let t = (i as f32 + phase) / 6.0;
            let x = if from == Side::Pc { egui::lerp(a..=b, t) } else { egui::lerp(b..=a, t) };
            let fade = (t * (1.0 - t) * 4.0).clamp(0.0, 1.0);
            let color = if x < board.center().x { theme::GREEN } else { theme::MIST };
            ui.painter().rect_filled(Rect::from_center_size(pos2(x, y), vec2(14.0, 14.0)), 3, color.gamma_multiply(fade));
        }
    }

    pub(super) fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some(list) = self.phone_folders.clone() {
            let mut chosen = None;
            let closed = modal(ctx, "phone-folders", 440.0, |ui| {
                say(ui, "Choose a phone folder", strong(22.0), INK);
                say(ui, "Next, you choose where it should live on this PC.", body(15.0), theme::PC.soft);
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    for name in &list {
                        let path = format!("/sdcard/{name}");
                        if path == PHONE_HOME || check_phone_root(&path).is_err() {
                            continue;
                        }
                        let text = RichText::new(name).font(body(16.0)).color(INK);
                        if ui
                            .add_sized([ui.available_width(), 38.0], egui::Button::new(text).fill(theme::PC.ground).corner_radius(8))
                            .clicked()
                        {
                            chosen = Some(name.clone());
                        }
                    }
                });
                quiet(ui, "Cancel", theme::PC).clicked()
            });
            if let Some(name) = chosen {
                self.phone_folders = None;
                if let Some(parent) =
                    rfd::FileDialog::new().set_title(format!("Choose the PC folder that should contain {name}")).pick_folder()
                {
                    self.added(|l| l.add_from_phone(&format!("/sdcard/{name}"), &parent));
                }
            } else if closed {
                self.phone_folders = None;
            }
        }
        if self.confirm_back {
            let mut go = false;
            let closed = modal(ctx, "back", 460.0, |ui| {
                say(ui, "Put everything back?", strong(22.0), INK);
                say(ui, "Files that already crossed return to where they started. They are checked again on the way.", body(16.0), INK);
                ui.horizontal(|ui| {
                    go = primary(ui, "Put everything back").clicked();
                    quiet(ui, "Cancel", theme::PC).clicked()
                })
                .inner
            });
            if go {
                self.start(ctx, None, true);
            }
            if go || closed {
                self.confirm_back = false;
            }
        }
        self.review(ctx);
        if let Some(text) = self.message.clone()
            && modal(ctx, "message", 460.0, |ui| {
                say(ui, text, body(17.0), INK);
                primary(ui, "OK").clicked()
            })
        {
            self.message = None;
        }
    }

    fn review(&mut self, ctx: &egui::Context) {
        let Job::Review(plan) = &self.job else { return };
        let plan = plan.clone();
        let estimate = self.estimate(plan.to_phone, plan.to_pc);
        let mut go = false;
        let closed = modal(ctx, "review", 540.0, |ui| {
            say(ui, "Ready to swap", strong(24.0), INK);
            for (folder, to, bytes) in plan.moves() {
                let fill = if to == Side::Phone { theme::GREEN } else { theme::MIST };
                let ink = if to == Side::Phone { theme::PHONE.ink } else { INK };
                egui::Frame::new().fill(fill).corner_radius(8).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                    let row = vec2(ui.available_width(), 24.0);
                    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                        say(ui, format!("{} to the {}", size(bytes), name_of(to)), body(15.0), ink);
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| one_line(ui, &folder.name, strong(16.0), ink));
                    });
                });
            }
            let mut free: Vec<String> = plan.pc_after.iter().map(|(d, s)| format!("{} on {}", size(s.free), drive_name(d))).collect();
            free.push(format!("{} on the phone", size(plan.phone_after.free)));
            say(ui, format!("Free afterwards: {}.", free.join(", ")), body(15.5), INK);
            if let Some(e) = &estimate {
                say(ui, super::clock::promise(e), body(15.5), INK);
            }
            say(
                ui,
                "Each original is deleted only after its copy matches by SHA-256. You can pause or unplug and resume later.",
                body(15.5),
                INK,
            );
            say(ui, "Launchers won't find a game while it's on the phone. Bring it back here before you play.", body(14.5), theme::PC.soft);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                go = primary(ui, "Start the swap").clicked();
                quiet(ui, "Not yet", theme::PC).clicked()
            })
            .inner
        });
        if go {
            self.start(ctx, Some(&plan), false);
        } else if closed {
            self.job = Job::Idle;
        }
    }
}

/// Returns true when the dialog should close.
fn modal(ctx: &egui::Context, id: &str, width: f32, content: impl FnOnce(&mut Ui) -> bool) -> bool {
    let frame = egui::Frame::new().fill(Color32::WHITE).corner_radius(14).inner_margin(26);
    let response = egui::Modal::new(Id::unique(id)).frame(frame).backdrop_color(INK.gamma_multiply(0.6)).show(ctx, |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 12.0;
        content(ui)
    });
    response.inner || response.should_close()
}

fn plate(ui: &Ui, rect: Rect, skin: Skin, edge: Color32) {
    ui.painter().rect(rect, 12, skin.card, Stroke::new(1.0, edge), StrokeKind::Inside);
}
fn label(ui: &Ui, rect: Rect, name: &str, detail: &str, skin: Skin, lift: f32) {
    let galley = elide(ui.painter(), name, strong(17.0), skin.ink, rect.width() - 36.0);
    ui.painter().galley(rect.left_top() + vec2(18.0, 15.0 - lift), galley, skin.ink);
    ui.painter().text(rect.left_top() + vec2(18.0, 41.0 - lift), Align2::LEFT_TOP, detail, body(14.0), skin.soft);
}
fn elide(painter: &egui::Painter, text: &str, font: egui::FontId, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    painter.layout_job(job)
}
fn dashed(ui: &Ui, rect: Rect, color: Color32) {
    let r = rect.shrink(1.0);
    let path = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
    ui.painter().extend(egui::Shape::dashed_line(&path, Stroke::new(1.5, color), 7.0, 5.0));
}

fn crossing(ui: &mut Ui, side: Side, c: &Crossing) {
    let skin = skin(side);
    let arriving = c.to == Some(side);
    let amount = if arriving { c.crossed } else { c.total.saturating_sub(c.crossed) };
    let detail = match (arriving, amount) {
        (true, 0) => format!("Waiting for {}", size(c.total)),
        (true, n) if n == c.total => format!("All {} here", size(n)),
        (true, n) => format!("{} of {} here", size(n), size(c.total)),
        (false, 0) => "Everything has crossed".into(),
        (false, n) => format!("{} still to go", size(n)),
    };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), CARD + 8.0), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, format!("{}: {detail}", c.name)));
    plate(ui, rect, skin, skin.line);
    label(ui, rect, &c.name, &detail, skin, 3.0);
    let strip = Rect::from_min_max(rect.left_bottom() + vec2(18.0, -15.0), rect.right_bottom() + vec2(-18.0, -9.0));
    ui.painter().rect_filled(strip, 3, skin.bar);
    let fill = Rect::from_min_size(strip.min, vec2(strip.width() * amount as f32 / c.total.max(1) as f32, strip.height()));
    ui.painter().rect_filled(fill, 3, if arriving { skin.ink } else { skin.soft });
}
