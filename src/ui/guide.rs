//! How to connect a phone: one short list for the phone in your hand, and the truth about iPhones.

use super::theme::{self, AMBER, body, strong};
use super::widgets::{choice, link, primary, quiet, say};
use super::{App, Link};
use crate::pc::Maker;
use eframe::egui::{self, Label, RichText, Stroke, Ui, pos2, vec2};

const GET_ADB: &str = "https://developer.android.com/tools/releases/platform-tools";
const APPLE_FILES: &str = "https://support.apple.com/120402";

impl App {
    pub(super) fn guide(&mut self, ui: &mut Ui) {
        match self.link.clone() {
            Link::Ready(_) => {}
            Link::Waiting => text(ui, "Looking for your phone…"),
            Link::Trouble(e) => text(ui, &e),
            Link::Several => text(ui, "More than one Android device is connected. Leave only the phone you want to use."),
            Link::Wireless => text(ui, "This phone is connected over Wi-Fi. Use a USB cable instead: it is faster and steadier."),
            Link::Locked => {
                say(ui, "Almost there", strong(19.0), theme::PHONE.ink);
                text(ui, "Unlock your phone and tap Allow when it asks about USB debugging.");
                soft(ui, "No question on the screen? Unplug the cable and plug it in again.");
            }
            Link::NoAdb => {
                self.get_adb(ui);
                ui.add_space(10.0);
                self.phones(ui);
            }
            Link::Nobody => self.phones(ui),
        }
    }

    fn phones(&mut self, ui: &mut Ui) {
        let names = [(Maker::Samsung, "Samsung"), (Maker::Android, "Other Android"), (Maker::Apple, "iPhone")];
        // What is plugged in decides, until the person says otherwise.
        let mut maker = self.maker.or(self.plugged).unwrap_or(Maker::Samsung);
        if choice(ui, &names, &mut maker, theme::PHONE) {
            self.maker = Some(maker);
        }
        ui.add_space(4.0);
        if maker == Maker::Apple {
            return iphone(ui);
        }
        let plugged = self.plugged.is_some_and(|p| p != Maker::Apple);
        if plugged && self.link == Link::Nobody {
            text(ui, "Your phone is plugged in, but only for ordinary file copying. Turn on USB debugging to let Castling in.");
        }
        let steps: &[&str] = if maker == Maker::Samsung {
            &[
                "Plug the phone in with a USB data cable.",
                "Settings › Security and privacy › Auto Blocker: turn it off. It blocks USB debugging.",
                "Settings › About phone › Software information: tap Build number seven times.",
                "Settings › Developer options: turn on USB debugging.",
                "Unlock the phone and tap Allow.",
            ]
        } else {
            &[
                "Plug the phone in with a USB data cable.",
                "Settings › About phone: tap Build number seven times.",
                "Settings › Developer options, often under System: turn on USB debugging.",
                "Unlock the phone and tap Allow.",
            ]
        };
        for (i, step) in steps.iter().enumerate() {
            self::step(ui, i + 1, step, i == 0 && plugged);
        }
        ui.add_space(4.0);
        soft(
            ui,
            if maker == Maker::Samsung {
                "Turn Auto Blocker back on when you finish. Some phones do that themselves after about 30 minutes. If it stops a swap, turn it off and choose Resume."
            } else {
                "If USB debugging is greyed out, a security setting is blocking it. Turn that back on when you finish."
            },
        );
        if link(ui, "Why not the normal file connection (MTP)?", theme::PHONE).clicked() {
            self.why_not_mtp = !self.why_not_mtp;
        }
        if self.why_not_mtp {
            soft(
                ui,
                "MTP is how Explorer opens a phone. It can't check a copy on the phone, or carry on part-way through a large file. Castling needs both before it may delete an original, so it uses USB debugging.",
            );
        }
    }

    fn get_adb(&mut self, ui: &mut Ui) {
        text(ui, "Castling needs Google's free platform-tools to talk to your phone.");
        let mut picked = None;
        ui.horizontal_wrapped(|ui| {
            if primary(ui, "Get them from Google").clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(GET_ADB));
            }
            if quiet(ui, "I have adb.exe…", theme::PHONE).clicked() {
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
        text(ui, "Unzip the download, then choose adb.exe inside it.");
    }
}

fn iphone(ui: &mut Ui) {
    say(ui, "Castling can't swap with an iPhone", strong(19.0), theme::PHONE.ink);
    text(ui, "An iPhone has no USB debugging, and it doesn't let a PC move whole folders in and out.");
    ui.add_space(4.0);
    text(ui, "Photos and videos: import them with the Photos app in Windows.");
    text(ui, "Files inside apps: open Apple Devices on the PC, choose your iPhone, then Files. Only apps that share files appear there.");
    if link(ui, "Apple's guide to sharing files", theme::PHONE).clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(APPLE_FILES));
    }
}

fn text(ui: &mut Ui, text: &str) {
    ui.add(Label::new(RichText::new(text).font(body(16.0)).color(theme::PHONE.ink)).wrap());
}
fn soft(ui: &mut Ui, text: &str) {
    ui.add(Label::new(RichText::new(text).font(body(14.5)).color(theme::PHONE.soft)).wrap());
}
fn step(ui: &mut Ui, number: usize, words: &str, done: bool) {
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(18.0, 20.0), egui::Sense::hover());
        if done {
            let at = |x: f32, y: f32| pos2(rect.left() + x, rect.top() + y);
            ui.painter().line(vec![at(0.0, 10.0), at(4.5, 14.5), at(13.0, 4.5)], Stroke::new(2.2, theme::RETURN));
        } else {
            ui.painter().text(rect.left_top(), egui::Align2::LEFT_TOP, number.to_string(), strong(16.0), AMBER);
        }
        let color = if done { theme::PHONE.soft } else { theme::PHONE.ink };
        ui.add(Label::new(RichText::new(words).font(body(16.0)).color(color)).wrap());
    });
}
