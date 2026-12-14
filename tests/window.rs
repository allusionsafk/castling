//! Drives the real window, off screen, against the stand-in phone.
//! Set CASTLING_PICTURES to a folder to keep a picture of every step.

mod support;

use castling::library;
use castling::model::GIB;
use castling::ui::App;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use support::FakePhone;

struct Desk {
    root: PathBuf,
    fake: FakePhone,
    window: Harness<'static, App>,
}

impl Desk {
    fn new(name: &str, folders: bool) -> Self {
        let mut desk = Self::open(name, folders, false);
        desk.until("the phone to be read", App::settled);
        desk
    }
    fn open(name: &str, folders: bool, absent: bool) -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = fs::remove_dir_all(&root);
        let fake = FakePhone::start(&root.join("sdcard"));
        fake.faults.free.store(60 * GIB, Ordering::SeqCst);
        fake.faults.absent.store(absent, Ordering::SeqCst);
        fs::create_dir_all(root.join("pc/Summer 2026 footage")).unwrap();
        fs::create_dir_all(fake.sdcard.join("Film scans")).unwrap();
        fs::create_dir_all(fake.sdcard.join("DCIM")).unwrap();
        for i in 0..12_u8 {
            fs::write(root.join(format!("pc/Summer 2026 footage/clip {i}.mov")), vec![i; 6 << 20]).unwrap();
            fs::write(fake.sdcard.join(format!("Film scans/scan {i}.tif")), vec![i; 4 << 20]).unwrap();
        }
        let (state, port) = (root.join("state"), fake.port);
        let window =
            Harness::builder().with_size([1120.0, 760.0]).with_max_steps(2000).build_eframe(|cc| App::new(&cc.egui_ctx, state, port, None));
        let mut desk = Self { root, fake, window };
        if folders {
            let pc = desk.root.join("pc");
            desk.window.state_mut().add_pc_folder(&pc.join("Summer 2026 footage"));
            desk.window.state_mut().add_phone_folder("/sdcard/Film scans", &pc);
        }
        desk
    }
    fn until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let began = Instant::now();
        while !done(self.window.state()) {
            if began.elapsed() > Duration::from_secs(40) {
                self.picture("stuck");
                panic!("still waiting for {what}: {:?}", self.window.state().trouble());
            }
            std::thread::sleep(Duration::from_millis(15));
            self.window.step();
        }
        self.window.run_steps(40);
    }
    fn press(&mut self, label: &str) {
        self.window.get_by_label(label).click();
        self.window.run_steps(40);
    }
    fn sees(&self, text: &str) -> bool {
        self.window.query_all_by_label_contains(text).next().is_some()
    }
    fn picture(&mut self, name: &str) {
        if let Some(dir) = std::env::var_os("CASTLING_PICTURES") {
            self.window.render().unwrap().save(Path::new(&dir).join(format!("{name}.png"))).unwrap();
        }
    }
}

#[test]
fn a_first_visit_explains_itself() {
    let mut desk = Desk::new("window-first", false);
    assert!(desk.sees("Start with a large folder"));
    desk.picture("first");
}

#[test]
fn choose_review_swap_and_finish() {
    let mut desk = Desk::new("window-swap", true);
    desk.picture("ready");
    desk.press("To phone →: Summer 2026 footage");
    desk.press("← To PC: Film scans");
    desk.picture("chosen");
    assert!(desk.sees("Estimated speed: "), "the estimate is shown before starting");
    desk.press("Review swap");
    desk.until("the plan", App::reviewing);
    assert!(desk.sees("deleted only after its copy matches"));
    desk.picture("review");

    desk.fake.faults.throttle.store(16 << 20, Ordering::SeqCst);
    desk.press("Start the swap");
    desk.until("live speed", |a| a.progress().is_some_and(|v| v.current.is_some() && v.samples.len() > 8));
    assert!(desk.sees("Speed now: ") && desk.sees("Average: ") && desk.sees("Estimated: ") && desk.sees("Time left: "));
    let speed = desk.window.state().progress().unwrap().current.unwrap() / f64::from(1 << 20);
    assert!((8.0..40.0).contains(&speed), "shown {speed} MB/s while the cable allows 16");
    desk.picture("running");

    desk.press("Pause");
    desk.until("the pause", App::stopped);
    assert!(desk.sees("safe to unplug"));
    desk.picture("paused");
    desk.press("Resume");
    desk.until("the second half", |a| a.progress().is_some_and(|v| v.from == Some(castling::model::Side::Phone) && v.current.is_some()));
    desk.picture("returning");
    desk.until("the end", App::done);
    desk.picture("done");
    desk.press("Done");

    assert_eq!(fs::read_dir(desk.root.join("pc/Film scans")).unwrap().count(), 12);
    assert!(!desk.root.join("pc/Summer 2026 footage/clip 0.mov").exists());
    let there = desk.fake.sdcard.join("Castling/Summer 2026 footage");
    assert_eq!(fs::read(there.join("clip 7.mov")).unwrap(), vec![7; 6 << 20]);
    desk.until("the folders to be measured again", App::settled);
    assert!(desk.sees("← To PC: Summer 2026 footage"));
    let seen = library::Library::load(&desk.root.join("state"));
    assert_eq!(seen.folders.len(), 2);
}

#[test]
fn a_pulled_cable_is_explained_and_resumed() {
    let mut desk = Desk::new("window-cable", true);
    desk.press("To phone →: Summer 2026 footage");
    desk.press("Review swap");
    desk.until("the plan", App::reviewing);
    desk.fake.faults.cut_after.store(20 << 20, Ordering::SeqCst);
    desk.press("Start the swap");
    desk.until("the cable to be pulled", App::stopped);
    assert!(desk.sees("phone"));
    desk.picture("unplugged");
    desk.press("Resume");
    desk.until("the end", App::done);
    assert_eq!(fs::read_dir(desk.fake.sdcard.join("Castling/Summer 2026 footage")).unwrap().count(), 12);
}

#[test]
fn measuring_speed_leaves_nothing_behind() {
    let mut desk = Desk::new("window-speed", true);
    desk.press("Measure speed");
    desk.until("the measurement", |a| a.settled() && a.measured());
    desk.picture("measured");
    assert!(desk.sees("Last measured: "));
    let left: Vec<_> = fs::read_dir(&desk.fake.sdcard).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left, ["DCIM", "Film scans"]);
}

#[test]
fn the_guide_fits_the_phone_in_your_hand() {
    let mut desk = Desk::open("window-guide", true, true);
    desk.until("no phone", App::alone);
    desk.press("Samsung");
    assert!(desk.sees("Auto Blocker: turn it off") && desk.sees("turn on USB debugging") && desk.sees("Turn Auto Blocker back on"));
    desk.picture("guide-samsung");
    desk.press("Why not the normal file connection (MTP)?");
    assert!(desk.sees("It can't check a copy on the phone"));
    desk.picture("guide-mtp");
    desk.press("Other Android");
    assert!(desk.sees("tap Build number seven times") && !desk.sees("Auto Blocker"));
    desk.picture("guide-android");
    desk.press("iPhone");
    assert!(desk.sees("Castling can't swap with an iPhone") && !desk.sees("turn on USB debugging"));
    desk.picture("guide-iphone");
    desk.fake.faults.absent.store(false, Ordering::SeqCst);
    desk.until("the phone to be read", App::settled);
    assert!(!desk.sees("iPhone") && desk.sees("← To PC: Film scans"), "a working phone needs no guide");
}

#[test]
fn folders_can_be_dragged_across_and_back() {
    let mut desk = Desk::new("window-drag", true);
    let card =
        |desk: &Desk| desk.window.get_by_label("To phone →: Summer 2026 footage").rect().left_center() - eframe::egui::vec2(200.0, 0.0);
    let from = card(&desk);
    let over = from + eframe::egui::vec2(560.0, 60.0);
    let carry = |desk: &mut Desk, from: eframe::egui::Pos2, to: eframe::egui::Pos2, name: &str| {
        desk.window.drag_at(from);
        desk.window.step();
        for i in 1..=8 {
            desk.window.hover_at(from.lerp(to, i as f32 / 8.0));
            desk.window.step();
        }
        desk.picture(name);
        desk.window.drop_at(to);
        desk.window.run_steps(40);
    };
    carry(&mut desk, from, over, "dragging");
    assert!(desk.sees("Undo: Summer 2026 footage"));
    // Dropped where it already is: nothing changes.
    let there = desk.window.get_by_label("Undo: Summer 2026 footage").rect().left_center() - eframe::egui::vec2(200.0, 0.0);
    carry(&mut desk, there, there + eframe::egui::vec2(30.0, 90.0), "dropped-in-place");
    assert!(desk.sees("Undo: Summer 2026 footage"));
    carry(&mut desk, there, from, "back");
    assert!(desk.sees("To phone →: Summer 2026 footage"));
}

/// Makes the pictures for the README and website, with large pretend folders:
///   cargo test --release --test window -- --ignored pictures
#[test]
#[ignore = "copies several gigabytes"]
fn pictures() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("pictures");
    let _ = fs::remove_dir_all(&root);
    let fake = FakePhone::start(&root.join("sdcard"));
    fake.faults.free.store(31 * GIB, Ordering::SeqCst);
    // Files with a size but no contents, so the disk holds almost nothing.
    let hollow = |dir: PathBuf, stem: &str, ext: &str, sizes: &[u64]| {
        fs::create_dir_all(&dir).unwrap();
        for (i, mb) in sizes.iter().enumerate() {
            let path = dir.join(format!("{stem} {:02}.{ext}", i + 1));
            fs::write(&path, b"").unwrap();
            assert!(std::process::Command::new("fsutil").args(["sparse", "setflag"]).arg(&path).output().unwrap().status.success());
            fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(mb << 20).unwrap();
        }
    };
    let pc = root.join("pc");
    hollow(pc.join("Summer 2026 footage"), "Clip", "mov", &[900; 46]);
    hollow(pc.join("Flight simulator"), "Scenery", "pak", &[2100; 31]);
    hollow(fake.sdcard.join("Film scans"), "Roll 12 frame", "tif", &[260; 210]);
    let (state, port) = (root.join("state"), fake.port);
    let window = Harness::builder()
        .with_size([1120.0, 700.0])
        .with_pixels_per_point(2.0)
        .with_render_cursor(false)
        .build_eframe(|cc| App::new(&cc.egui_ctx, state, port, None));
    let mut desk = Desk { root, fake, window };
    desk.window.state_mut().add_pc_folder(&pc.join("Summer 2026 footage"));
    desk.window.state_mut().add_pc_folder(&pc.join("Flight simulator"));
    desk.window.state_mut().add_phone_folder("/sdcard/Film scans", &pc);
    desk.until("the phone to be read", App::settled);
    desk.press("To phone →: Summer 2026 footage");
    desk.press("← To PC: Film scans");
    desk.window.remove_cursor();
    desk.window.run_steps(5);
    desk.picture("castling-plan");
    desk.press("Review swap");
    desk.until("the plan", App::reviewing);
    desk.fake.faults.throttle.store(240 << 20, Ordering::SeqCst);
    desk.press("Start the swap");
    desk.window.remove_cursor();
    desk.until("a story to tell", |a| a.progress().is_some_and(|v| v.elapsed > 34.0 && v.current.is_some()));
    desk.picture("castling-swap");
    desk.press("Pause");
    desk.until("the pause", App::stopped);
    fs::remove_dir_all(&desk.root).unwrap();
}
