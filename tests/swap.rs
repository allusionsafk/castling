mod support;

use castling::adb::Phone;
use castling::engine::{self, Journal};
use castling::error::Fail;
use castling::meter::{Meter, Phase};
use castling::model::{Folder, GIB, Side};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use support::FakePhone;

struct World {
    root: PathBuf,
    fake: FakePhone,
    phone: Phone,
    state: PathBuf,
    a: Folder,
    b: Folder,
    before: BTreeMap<String, Vec<u8>>,
}

fn body(seed: u8, size: usize) -> Vec<u8> {
    let mut x = u32::from(seed) + 1;
    (0..size)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}
fn write(root: &Path, path: &str, bytes: &[u8]) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}
fn read(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut waiting = vec![root.to_owned()];
    while let Some(dir) = waiting.pop() {
        for item in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = item.path();
            if path.is_dir() {
                waiting.push(path);
            } else {
                out.insert(path.strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/"), fs::read(path).unwrap());
            }
        }
    }
    out
}

impl World {
    /// Alpha starts on the PC and Beta starts on the phone.
    fn new(name: &str, big: usize) -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = fs::remove_dir_all(&root);
        let fake = FakePhone::start(&root.join("sdcard"));
        fake.faults.free.store(60 * GIB, Ordering::SeqCst);
        let folder =
            |name: &str, phone: &str| Folder { name: name.into(), pc: root.join("pc").join(name), phone: phone.into(), last: None };
        let (a, b) = (folder("Alpha", "/sdcard/Castling/Alpha"), folder("Beta", "/sdcard/Beta"));
        write(&a.pc, "game.bin", &body(1, big));
        for i in 0..30 {
            write(&a.pc, &format!("data/level {i}/it's $HOME (1) & `x`.txt"), &body(i, 900 + usize::from(i)));
        }
        write(&a.pc, "empty.txt", b"");
        write(&a.pc, "ছবি/été.png", b"unicode");
        fs::create_dir_all(a.pc.join("saves/empty folder")).unwrap();
        write(&fake.sdcard, "Beta/world.pak", &body(2, 3_000_000));
        write(&fake.sdcard, "Beta/a/b/c.txt", b"deep");
        write(&fake.sdcard, "Photos/mine.jpg", b"not Castling's");
        let mut before = read(&a.pc);
        before.extend(read(&fake.sdcard.join("Beta")));
        let phone = Phone::new("FAKE01", fake.port);
        Self { state: root.join("state"), root, fake, phone, a, b, before }
    }
    fn begin(&self) {
        let plan = engine::prepare(&self.phone, &[(self.a.clone(), Side::Phone), (self.b.clone(), Side::Pc)]).unwrap();
        engine::begin(&self.state, &plan).unwrap();
    }
    fn run(&self) -> Result<engine::Report, Fail> {
        engine::run(&self.phone, &self.state, &Meter::new(None))
    }
    fn on_phone(&self, f: &Folder) -> PathBuf {
        self.fake.sdcard.join(f.phone.strip_prefix("/sdcard/").unwrap())
    }
    /// Whatever happened, every byte must still exist somewhere.
    fn nothing_lost(&self) {
        let mut copies = Vec::new();
        for f in [&self.a, &self.b] {
            copies.push(read(&f.pc));
            copies.push(read(&self.on_phone(f)));
        }
        for (path, bytes) in &self.before {
            assert!(copies.iter().any(|c| c.get(path) == Some(bytes)), "{path} was lost");
        }
        assert_eq!(fs::read(self.fake.sdcard.join("Photos/mine.jpg")).unwrap(), b"not Castling's");
    }
    fn swapped(&self) {
        self.nothing_lost();
        let (a, b) = (read(&self.on_phone(&self.a)), read(&self.b.pc));
        assert_eq!(a.len() + b.len(), self.before.len());
        assert!(a.iter().chain(&b).all(|(p, bytes)| self.before[p] == *bytes));
        assert!(!self.a.pc.exists(), "the empty PC folder should be gone");
        assert!(!self.on_phone(&self.b).exists(), "the empty phone folder should be gone");
        assert!(Journal::load(&self.state).unwrap().is_none());
    }
}
impl Drop for World {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

#[test]
fn two_folders_trade_places() {
    let w = World::new("trade", 5_000_000);
    w.begin();
    let report = w.run().unwrap();
    assert_eq!(report.files, w.before.len());
    assert_eq!(report.notes, Vec::<String>::new());
    w.swapped();
    assert!(w.on_phone(&w.a).join("saves/empty folder").is_dir());
    assert!(w.fake.sdcard.join("Castling/.nomedia").is_file());

    // And back again, with dates intact.
    let plan = engine::prepare(&w.phone, &[(w.a.clone(), Side::Pc), (w.b.clone(), Side::Phone)]).unwrap();
    engine::begin(&w.state, &plan).unwrap();
    w.run().unwrap();
    let mut now = read(&w.a.pc);
    now.extend(read(&w.on_phone(&w.b)));
    assert_eq!(now, w.before);
    assert!(w.a.pc.join("saves/empty folder").is_dir());
}

#[test]
fn a_pulled_cable_never_loses_a_file_wherever_it_happens() {
    for cut in [1, 70_000, 2_000_000, 4_999_999, 5_010_000, 6_000_000, 8_000_000] {
        let w = World::new(&format!("cut{cut}"), 5_000_000);
        w.begin();
        w.fake.faults.cut_after.store(cut, Ordering::SeqCst);
        assert!(matches!(w.run(), Err(Fail::Disconnected(_))), "cut at {cut} went unnoticed");
        w.nothing_lost();
        w.run().unwrap();
        w.swapped();
    }
}

/// Cuts the cable at every single command of a swap, before it runs or just after it ran,
/// and expects the next run to finish the job with every byte intact.
fn cut_every_command(name: &str, answer_only: bool) {
    let mut cuts = 0;
    loop {
        let w = World::new(&format!("{name}{cuts}"), 200_000);
        w.begin();
        w.fake.faults.cut_answer.store(answer_only, Ordering::SeqCst);
        w.fake.faults.cut_request.store(cuts, Ordering::SeqCst);
        let first = w.run();
        let reached = w.fake.faults.cut_request.swap(-1, Ordering::SeqCst) < 0;
        w.nothing_lost();
        if first.is_err() {
            assert!(matches!(first, Err(Fail::Disconnected(_))), "cut {cuts}: {first:?}");
            w.run().unwrap_or_else(|e| panic!("cut {cuts} could not be resumed: {e}"));
        }
        w.swapped();
        if !reached {
            break;
        }
        cuts += 1;
    }
    assert!(cuts > 15, "only {cuts} commands were cut");
}

#[test]
fn a_cable_pulled_before_any_command_never_loses_a_file() {
    cut_every_command("before", false);
}

#[test]
fn an_answer_lost_after_any_command_never_loses_a_file() {
    cut_every_command("after", true);
}

#[test]
fn a_pc_original_cannot_be_edited_between_its_check_and_its_removal() {
    let w = World::new("late-edit", 60 << 20);
    w.begin();
    let meter = Meter::new(None);
    let game = w.a.pc.join("game.bin");
    let mut tried = 0;
    std::thread::scope(|scope| {
        let swap = scope.spawn(|| engine::run(&w.phone, &w.state, &meter));
        while !swap.is_finished() {
            let view = meter.view();
            if matches!(view.phase, Phase::Checking | Phase::Releasing) && view.from == Some(Side::Pc) && game.exists() {
                tried += 1;
                assert!(fs::OpenOptions::new().append(true).open(&game).is_err(), "edited during {:?}", view.phase);
            }
            std::thread::yield_now();
        }
        swap.join().unwrap().unwrap();
    });
    assert!(tried > 0, "the check was never observed");
    w.swapped();
}

#[test]
fn a_large_file_continues_where_it_stopped() {
    let w = World::new("resume", 100 << 20);
    w.begin();
    w.fake.faults.cut_after.store(80 << 20, Ordering::SeqCst);
    assert!(matches!(w.run(), Err(Fail::Disconnected(_))));
    w.nothing_lost();
    assert!(fs::metadata(w.on_phone(&w.a).join("game.bin")).unwrap().len() >= 70 << 20);
    let meter = Meter::new(None);
    // Only the missing tail should cross again: a second cut at 90 MB must never trigger.
    w.fake.faults.cut_after.store(90 << 20, Ordering::SeqCst);
    engine::run(&w.phone, &w.state, &meter).unwrap();
    w.fake.faults.cut_after.store(-1, Ordering::SeqCst);
    w.swapped();

    // The same in the other direction.
    let plan = engine::prepare(&w.phone, &[(w.a.clone(), Side::Pc)]).unwrap();
    engine::begin(&w.state, &plan).unwrap();
    w.fake.faults.cut_after.store(80 << 20, Ordering::SeqCst);
    assert!(matches!(w.run(), Err(Fail::Disconnected(_))));
    w.fake.faults.cut_after.store(90 << 20, Ordering::SeqCst);
    w.run().unwrap();
    assert_eq!(read(&w.a.pc)["game.bin"], w.before["game.bin"]);
}

#[test]
fn a_damaged_copy_is_preserved_until_moved_aside() {
    let w = World::new("corrupt", 5_000_000);
    w.begin();
    w.fake.faults.corrupt_next.store(true, Ordering::SeqCst);
    assert!(w.run().unwrap_err().to_string().contains("Recovery required"));
    w.nothing_lost();
    let destination = w.on_phone(&w.a);
    let files = read(&destination);
    let damaged = files.iter().find(|(path, data)| w.before.get(*path) != Some(*data)).unwrap().0;
    assert!(engine::turn_back(&w.phone, &w.state).is_err());
    fs::rename(destination.join(damaged), w.root.join("saved-conflict")).unwrap();
    w.run().unwrap();
    w.swapped();
}

#[test]
fn pausing_is_safe_and_turning_back_restores_everything() {
    let w = World::new("back", 5_000_000);
    w.begin();
    w.fake.faults.cut_after.store(5_020_000, Ordering::SeqCst);
    assert!(w.run().is_err());
    let paused = Meter::new(None);
    paused.pause();
    assert_eq!(engine::run(&w.phone, &w.state, &paused).unwrap_err(), Fail::Paused);
    w.nothing_lost();
    engine::turn_back(&w.phone, &w.state).unwrap();
    w.run().unwrap();
    let mut now = read(&w.a.pc);
    now.extend(read(&w.on_phone(&w.b)));
    assert_eq!(now, w.before);
    assert!(read(&w.on_phone(&w.a)).is_empty() && read(&w.b.pc).is_empty());
}

#[test]
fn existing_files_at_the_destination_stop_the_swap_before_it_starts() {
    let w = World::new("occupied", 1000);
    write(&w.on_phone(&w.a), "keep.txt", b"already here");
    let error = engine::prepare(&w.phone, &[(w.a.clone(), Side::Phone)]).unwrap_err();
    assert!(error.to_string().contains("never writes over"), "{error}");
}

#[test]
fn a_file_in_use_stops_the_swap_before_it_starts() {
    let w = World::new("busy", 1000);
    let _open = fs::File::open(w.a.pc.join("game.bin")).unwrap();
    let error = engine::prepare(&w.phone, &[(w.a.clone(), Side::Phone)]).unwrap_err();
    assert!(error.to_string().contains("Another program is using Alpha"), "{error}");
}

#[test]
fn too_little_space_is_refused_with_a_number() {
    let w = World::new("full", 3_000_000);
    w.fake.faults.free.store(GIB, Ordering::SeqCst);
    let error = engine::prepare(&w.phone, &[(w.a.clone(), Side::Phone)]).unwrap_err();
    assert!(error.to_string().starts_with("This won't fit. Free 3 MB more"), "{error}");
}

#[test]
fn files_added_or_edited_mid_swap_are_respected() {
    let w = World::new("edited", 5_000_000);
    w.begin();
    w.fake.faults.cut_after.store(2_000_000, Ordering::SeqCst);
    assert!(w.run().is_err());
    write(&w.a.pc, "new save.dat", b"written while paused");
    write(&w.a.pc, "game.bin", &body(9, 4_000_000));
    let partial = w.on_phone(&w.a).join("game.bin");
    if partial.exists() && partial.metadata().unwrap().len() > 0 {
        let previous = fs::read(&partial).unwrap();
        assert!(w.run().is_err());
        assert_eq!(fs::read(&partial).unwrap(), previous);
        fs::rename(&partial, w.root.join("saved-partial")).unwrap();
    }
    let report = w.run().unwrap();
    assert_eq!(fs::read(w.on_phone(&w.a).join("game.bin")).unwrap(), body(9, 4_000_000));
    assert_eq!(fs::read(w.a.pc.join("new save.dat")).unwrap(), b"written while paused");
    assert!(report.notes.iter().any(|n| n.contains("1 new file appeared in Alpha")), "{:?}", report.notes);
}

#[test]
fn links_are_never_followed() {
    let w = World::new("links", 1000);
    let outside = w.root.join("outside");
    write(&outside, "precious.txt", b"precious");
    let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(w.a.pc.join("shortcut")).arg(&outside).output().unwrap();
    assert!(made.status.success());
    assert!(engine::prepare(&w.phone, &[(w.a.clone(), Side::Phone)]).is_err());
    assert!(outside.join("precious.txt").is_file());
    fs::remove_dir(w.a.pc.join("shortcut")).unwrap();
}

#[test]
fn a_different_phone_cannot_continue_the_swap() {
    let w = World::new("stranger", 1000);
    w.begin();
    let stranger = Phone::new("OTHER", w.fake.port);
    assert!(engine::run(&stranger, &w.state, &Meter::new(None)).is_err());
    assert!(engine::turn_back(&stranger, &w.state).is_err());
}

#[test]
fn the_speed_check_measures_both_ways_and_cleans_up() {
    let w = World::new("speed", 1000);
    let meter = Meter::new(None);
    let (up, down) = engine::speed_check(&w.phone, &meter, 16 << 20).unwrap();
    assert!(up > 0.0 && down > 0.0);
    assert!(!w.fake.sdcard.join("Castling/.speed-check").exists());
}

#[test]
fn a_delete_list_cut_short_deletes_nothing() {
    let world = World::new("cut-list", 1024);
    let there = "/sdcard/names";
    write(&world.fake.sdcard, "names/data1", b"keep me");
    write(&world.fake.sdcard, "names/data10", b"copied already");
    // Losing "0" and the final separator turns data10 into data1.
    world.fake.faults.lost_input.store(2, Ordering::SeqCst);
    assert!(world.phone.remove(there, &["data10".into()]).is_err());
    world.fake.faults.lost_input.store(0, Ordering::SeqCst);
    assert_eq!(read(&world.fake.sdcard.join("names")).len(), 2);
    world.phone.remove(there, &["data10".into()]).unwrap();
    assert_eq!(read(&world.fake.sdcard.join("names")).into_keys().collect::<Vec<_>>(), ["data1"]);
}

#[test]
fn devices_are_listed_with_their_link_speed() {
    let w = World::new("devices", 1000);
    let found = castling::adb::devices(w.fake.port).unwrap();
    assert_eq!((found[0].model.as_str(), found[0].link_mbps), ("Demo phone", Some(5000)));
    assert_eq!(w.phone.list("/sdcard").unwrap(), ["Beta", "Photos"]);
}

#[test]
fn missing_on_both_sides_retains_the_journal() {
    let w = World::new("missing-both", 1000);
    w.begin();
    fs::remove_file(w.a.pc.join("game.bin")).unwrap();
    assert!(w.run().unwrap_err().to_string().contains("missing from both"));
    assert!(engine::Journal::load(&w.state).unwrap().is_some());
}

#[test]
fn reversal_preserves_an_independently_replaced_destination() {
    let w = World::new("conflicting-reversal", 5_000_000);
    w.begin();
    w.fake.faults.cut_after.store(2_000_000, Ordering::SeqCst);
    assert!(w.run().is_err());
    let destination = w.on_phone(&w.a);
    write(&destination, "game.bin", &body(8, 5_000_000));
    assert!(engine::turn_back(&w.phone, &w.state).is_err());
    assert!(w.run().is_err());
    assert_eq!(fs::read(destination.join("game.bin")).unwrap(), body(8, 5_000_000));
    assert_eq!(fs::read(w.a.pc.join("game.bin")).unwrap(), body(1, 5_000_000));
    assert!(engine::Journal::load(&w.state).unwrap().is_some());
}
