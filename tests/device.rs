//! A whole swap on a real Android device, using only folders it makes itself.
//!
//! Connect one device, then run:
//!   cargo test --test device -- --ignored --nocapture

use castling::adb::{self, Phone, State};
use castling::engine;
use castling::error::Fail;
use castling::meter::Meter;
use castling::model::{Folder, MIB, Side, duration, size, speed};
use castling::pc;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const THERE: &str = "/sdcard/Castling device test";

fn noise(seed: u64, bytes: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..bytes.div_ceil(8))
        .flat_map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()
        })
        .take(bytes as usize)
        .collect()
}
/// An emulator can drop its connection. A real phone on a cable should not, so none is allowed there.
fn reconnecting<T>(mut work: impl FnMut() -> Result<T, Fail>) -> Result<T, Fail> {
    let mut spare: u32 = std::env::var("CASTLING_DEVICE_RECONNECTS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    loop {
        match work() {
            Err(Fail::Disconnected(why)) if spare > 0 => {
                spare -= 1;
                println!("  connection lost, trying again: {why}");
                let ready = |_: &u32| adb::devices(adb::port()).is_ok_and(|d| d.iter().any(|d| d.state == State::Ready));
                (0..60).inspect(|_| std::thread::sleep(Duration::from_secs(1))).find(ready).expect("the device did not come back");
            }
            other => return other,
        }
    }
}
fn fill(root: &Path, seed: u64, big: u64) {
    let put = |path: &str, bytes: &[u8]| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    put("big.bin", &noise(seed, big));
    for i in 0..300 {
        put(&format!("levels/area {}/it's $HOME (1) & `x`; {i}.dat", i % 7), &noise(seed + i, i * 331));
    }
    put("empty.txt", b"");
    put("ছবি/été – 写真.txt", "unicode".as_bytes());
    put("-starts with a dash", b"dash");
    std::fs::create_dir_all(root.join("saves/empty folder")).unwrap();
}
fn fingerprints(root: &Path) -> BTreeMap<String, String> {
    let tree = pc::scan(root).unwrap();
    tree.files.keys().map(|p| (p.clone(), pc::hash(&pc::locate(root, p).unwrap(), &|_| Ok(())).unwrap())).collect()
}

struct Bench {
    phone: Phone,
    state: PathBuf,
    a: Folder,
    b: Folder,
    root: PathBuf,
}
impl Bench {
    fn open() -> (Self, u64) {
        adb::ensure_server(adb::find_adb(None).as_deref(), adb::port()).unwrap();
        let devices = adb::devices(adb::port()).unwrap();
        let [device] = &devices[..] else { panic!("connect exactly one device; found {}", devices.len()) };
        assert_eq!(device.state, State::Ready, "unlock the device and allow USB debugging");
        let phone = Phone::new(&device.serial, adb::port());
        let space = phone.space().unwrap();
        println!("{}: link {:?} Mbps, {} free of {}", device.model, device.link_mbps, size(space.free), size(space.total));

        let root = std::env::temp_dir().join(format!("castling-device-{}", std::process::id()));
        let folder = |name: &str| Folder { name: name.into(), pc: root.join(name), phone: format!("{THERE}/{name}"), last: None };
        let bench = Self { phone, state: root.join("state"), a: folder("Alpha"), b: folder("Beta"), root: root.clone() };
        assert!(bench.empty_there(&bench.a) && bench.empty_there(&bench.b), "{THERE} already holds files; remove it first");
        let megabytes = std::env::var("CASTLING_DEVICE_MB").ok().and_then(|v| v.parse().ok()).unwrap_or(200);
        fill(&bench.a.pc, 11, megabytes * MIB);
        fill(&bench.b.pc, 22, megabytes * MIB / 2);
        (bench, megabytes)
    }
    fn close(self) {
        self.phone.prune(THERE).unwrap();
        let left = self.phone.list("/sdcard").unwrap();
        assert!(!left.iter().any(|n| n.contains("device test") || n.contains("speed-check")), "left behind: {left:?}");
        std::fs::remove_dir_all(&self.root).unwrap();
    }
    /// Every file must still have a complete, matching copy on one side or the other.
    fn all_accounted_for(&self, folder: &Folder, expected: &BTreeMap<String, String>) {
        let here = if folder.pc.exists() { fingerprints(&folder.pc) } else { BTreeMap::new() };
        let away: Vec<String> = expected.iter().filter(|(p, h)| here.get(*p) != Some(*h)).map(|(p, _)| p.clone()).collect();
        let there = self.phone.stat(&folder.phone, &away).unwrap();
        let found: Vec<String> = there.keys().cloned().collect();
        let there = self.phone.hashes(&folder.phone, &found, &|_| Ok(())).unwrap();
        for path in &away {
            assert!(there.get(path) == expected.get(path), "{}/{path} has no complete copy", folder.name);
        }
        println!("  {}: {} files whole on the PC, {} on the phone", folder.name, expected.len() - away.len(), away.len());
    }
    fn swap(&self, what: &str, moves: &[(Folder, Side)], pause_after: Option<Duration>) -> Result<(), Fail> {
        let meter = Meter::new(None);
        if !moves.is_empty() {
            engine::begin(&self.state, &engine::prepare(&self.phone, moves)?)?;
        }
        let result = std::thread::scope(|s| {
            if let Some(wait) = pause_after {
                let meter = &meter;
                s.spawn(move || {
                    std::thread::sleep(wait);
                    meter.pause();
                });
            }
            reconnecting(|| engine::run(&self.phone, &self.state, &meter))
        });
        let v = meter.view();
        let pace = |s: Option<f64>| s.map_or("-".into(), speed);
        println!("{what}: {} in {}, average {}, fastest {}", size(v.done), duration(v.elapsed), pace(v.average), pace(v.fastest));
        for note in result.as_ref().map(|r| r.notes.clone()).unwrap_or_default() {
            println!("  note: {note}");
        }
        result.map(|_| ())
    }
    fn empty_here(&self, folder: &Folder) -> bool {
        pc::scan(&folder.pc).unwrap().files.is_empty()
    }
    fn empty_there(&self, folder: &Folder) -> bool {
        self.phone.scan(&folder.phone).unwrap().files.is_empty()
    }
}

#[test]
#[ignore = "needs a connected Android device"]
fn a_real_device_swaps_pauses_resumes_and_returns_every_byte() {
    let (bench, megabytes) = Bench::open();
    let before = (fingerprints(&bench.a.pc), fingerprints(&bench.b.pc));

    let (up, down) = reconnecting(|| engine::speed_check(&bench.phone, &Meter::new(None), megabytes * MIB)).unwrap();
    println!("speed check: {} to the device, {} back", speed(up), speed(down));

    // Beta goes over first, so the main event is a true two-way swap.
    bench.swap("one way", &[(bench.b.clone(), Side::Phone)], None).unwrap();
    assert!(bench.empty_here(&bench.b));
    let both = [(bench.a.clone(), Side::Phone), (bench.b.clone(), Side::Pc)];
    match bench.swap("swap, paused", &both, Some(Duration::from_millis(400))) {
        Ok(()) => println!("  too quick to pause"),
        Err(Fail::Paused) => bench.swap("swap, resumed", &[], None).unwrap(),
        Err(e) => panic!("{e}"),
    }
    assert!(bench.empty_here(&bench.a) && bench.empty_there(&bench.b));
    assert!(fingerprints(&bench.b.pc) == before.1, "Beta came back changed");

    // Change our mind half way through bringing Alpha home, then bring it home properly.
    if let Err(Fail::Paused) = bench.swap("return, paused", &[(bench.a.clone(), Side::Pc)], Some(Duration::from_millis(400))) {
        engine::turn_back(&bench.phone, &bench.state).unwrap();
        bench.swap("turned back", &[], None).unwrap();
        assert!(bench.empty_here(&bench.a));
        bench.swap("return", &[(bench.a.clone(), Side::Pc)], None).unwrap();
    }
    assert!(bench.empty_there(&bench.a));
    assert!(fingerprints(&bench.a.pc) == before.0, "Alpha came back changed");
    assert!(bench.a.pc.join("saves/empty folder").is_dir());

    bench.close();
}

/// Swaps back and forth until the cable has been pulled `CASTLING_PULLS` times (2 unless set), and
/// checks after each pull that nothing was lost. Pull at any moment, wait a few seconds, plug back in:
///   cargo test --release --test device -- --ignored --nocapture a_pulled_cable
#[test]
#[ignore = "needs a connected Android device and someone to pull its cable"]
fn a_pulled_cable_costs_nothing() {
    let wanted: usize = std::env::var("CASTLING_PULLS").ok().and_then(|v| v.parse().ok()).unwrap_or(2);
    let (bench, _) = Bench::open();
    let before = (fingerprints(&bench.a.pc), fingerprints(&bench.b.pc));
    bench.swap("set up", &[(bench.b.clone(), Side::Phone)], None).unwrap();

    let mut pulls = 0;
    for round in 1..=10 {
        // Odd rounds take Alpha to the phone and bring Beta back; even rounds undo it.
        let (a, b) = if round % 2 == 1 { (Side::Phone, Side::Pc) } else { (Side::Pc, Side::Phone) };
        engine::begin(&bench.state, &engine::prepare(&bench.phone, &[(bench.a.clone(), a), (bench.b.clone(), b)]).unwrap()).unwrap();
        println!("round {round}: PULL THE CABLE NOW ({pulls} of {wanted} done)");
        loop {
            let meter = Meter::new(None);
            let result = engine::run(&bench.phone, &bench.state, &meter);
            let v = meter.view();
            match result {
                Ok(report) => {
                    println!("  finished{}", report.notes.iter().map(|n| format!("; note: {n}")).collect::<String>());
                    break;
                }
                Err(Fail::Disconnected(why)) => {
                    pulls += 1;
                    println!("  PULLED during {:?}, from {:?}, {} of {}: {}", v.phase, v.from, size(v.done), size(v.total), v.file);
                    println!("  the app says: {why}");
                    println!("  PLUG IT BACK IN");
                    let back = |_: &u32| {
                        let all = adb::devices(adb::port()).unwrap_or_default();
                        all.iter().any(|d| d.state == State::Ready && d.serial == bench.phone.serial)
                    };
                    (0..600).inspect(|_| std::thread::sleep(Duration::from_secs(1))).find(back).expect("the phone did not come back");
                    println!("  it is back; checking every file before resuming");
                    bench.all_accounted_for(&bench.a, &before.0);
                    bench.all_accounted_for(&bench.b, &before.1);
                }
                Err(e) => panic!("{e}"),
            }
        }
        let (home, away) = if a == Side::Phone { ((&bench.b, &before.1), &bench.a) } else { ((&bench.a, &before.0), &bench.b) };
        assert!(fingerprints(&home.0.pc) == *home.1, "{} came back changed", home.0.name);
        assert!(bench.empty_here(away) && bench.empty_there(home.0));
        if pulls >= wanted && round % 2 == 0 {
            break;
        }
    }
    bench.swap("home", &[(bench.b.clone(), Side::Pc)], None).unwrap();
    assert!(fingerprints(&bench.a.pc) == before.0 && fingerprints(&bench.b.pc) == before.1, "something came back changed");
    bench.close();
    assert!(pulls >= wanted, "the cable was pulled {pulls} times, not {wanted}");
    println!("PASSED: {pulls} pulls, every byte home");
}
