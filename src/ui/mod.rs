//! The window. All slow work happens on other threads; this only draws and listens.

mod board;
mod clock;
mod guide;
pub mod theme;
mod widgets;

use crate::adb::{self, Device, Phone, Space, State};
use crate::engine::{self, Journal, Plan, Report};
use crate::error::{Fail, Result};
use crate::library::Library;
use crate::meter::{Estimate, Meter, View};
use crate::model::{Folder, MIB, Seen, Side};
use crate::pc;
use eframe::egui;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// What the cable is telling us.
#[derive(Clone, Debug, PartialEq)]
enum Link {
    Waiting,
    NoAdb,
    Trouble(String),
    Nobody,
    Locked,
    Several,
    Wireless,
    Ready(Device),
}

#[derive(Clone, Debug, PartialEq)]
enum Found {
    Looking,
    At(Seen),
    /// Files on both devices that Castling isn't in the middle of moving.
    Split,
    Missing,
    /// The phone has to be here before we can say.
    Away,
    Trouble(String),
}

enum Job {
    Idle,
    Preparing,
    Review(Box<Plan>),
    Testing(Arc<Meter>),
    Running { meter: Arc<Meter>, back: bool },
    Stopped { why: Fail, view: Box<View> },
    Done { report: Report, view: Box<View> },
}

enum News {
    Link(Link),
    Plugged(Option<pc::Maker>),
    Phone(String, Option<String>, Option<Space>),
    /// The round of looking it belongs to, the folder, and where it was.
    Folder(u64, Folder, Found),
    Planned(Result<Plan>),
    Ended(Result<Report>),
    Speed(Result<(f64, f64)>),
    PhoneFolders(Result<Vec<String>>),
}

pub struct App {
    state: PathBuf,
    port: u16,
    library: Library,
    adb: Arc<Mutex<Option<PathBuf>>>,
    send: Sender<News>,
    news: Receiver<News>,
    link: Link,
    /// The phone Windows sees on a USB cable, whether or not it lets Castling in.
    plugged: Option<pc::Maker>,
    /// The phone the person chose in the guide.
    maker: Option<pc::Maker>,
    why_not_mtp: bool,
    phone_name: Option<String>,
    phone_space: Option<Space>,
    found: BTreeMap<String, Found>,
    /// Counts rounds of looking, so an answer from before the phone connected can't replace a newer one.
    round: u64,
    /// Folders chosen to change sides.
    moving: BTreeSet<String>,
    job: Job,
    worker: Option<JoinHandle<()>>,
    unfinished: Option<Journal>,
    message: Option<String>,
    phone_folders: Option<Vec<String>>,
    confirm_back: bool,
    /// Seconds spent before the last pause, or `None` if that was before Castling opened.
    spent: Option<f64>,
    closing: bool,
    motion: bool,
    _lock: Option<std::fs::File>,
}

impl App {
    pub fn new(ctx: &egui::Context, state: PathBuf, port: u16, lock: Option<std::fs::File>) -> Self {
        theme::install(ctx);
        let library = Library::load(&state);
        let (send, news) = channel();
        let adb = Arc::new(Mutex::new(adb::find_adb(library.adb.as_deref())));
        let (unfinished, message) = match Journal::load(&state) {
            Ok(journal) => (journal, None),
            Err(e) => (None, Some(e.to_string())),
        };
        let mut app = Self {
            state,
            port,
            library,
            adb: adb.clone(),
            send: send.clone(),
            news,
            link: Link::Waiting,
            plugged: None,
            maker: None,
            why_not_mtp: false,
            phone_name: None,
            phone_space: None,
            found: BTreeMap::new(),
            round: 0,
            moving: BTreeSet::new(),
            job: Job::Idle,
            worker: None,
            spent: if unfinished.is_some() { None } else { Some(0.0) },
            unfinished,
            message,
            phone_folders: None,
            confirm_back: false,
            closing: false,
            motion: theme::motion_allowed(),
            _lock: lock,
        };
        app.look();
        let ctx = ctx.clone();
        std::thread::spawn(move || watch(&ctx, port, &adb, &send));
        app
    }

    fn phone(&self) -> Option<Phone> {
        self.device().map(|d| Phone::new(&d.serial, self.port))
    }
    fn device(&self) -> Option<&Device> {
        if let Link::Ready(d) = &self.link { Some(d) } else { None }
    }
    fn busy(&self) -> bool {
        matches!(self.job, Job::Running { .. } | Job::Testing(_) | Job::Preparing)
    }
    fn folder(&self, name: &str) -> Option<&Folder> {
        self.library.folders.iter().find(|f| f.name == name)
    }
    /// Where a folder is now, from fresh knowledge or from last time.
    fn place(&self, folder: &Folder) -> Option<Seen> {
        match self.found.get(&folder.name) {
            Some(Found::At(seen)) => Some(*seen),
            Some(Found::Looking | Found::Away) | None => folder.last,
            _ => None,
        }
    }
    /// Bytes chosen to go to the phone, and to the PC.
    fn chosen(&self) -> (u64, u64) {
        let mut sums = (0, 0);
        for seen in self.moving.iter().filter_map(|n| self.folder(n)).filter_map(|f| self.place(f)) {
            *(if seen.on == Side::Pc { &mut sums.0 } else { &mut sums.1 }) += seen.bytes;
        }
        sums
    }
    fn estimate(&self, up: u64, down: u64) -> Option<Estimate> {
        let device = self.device()?;
        self.library.speeds.estimate(&device.serial, device.link_mbps, up, down)
    }
    fn save(&mut self) {
        if let Err(e) = self.library.save(&self.state) {
            self.message = Some(format!("Your folder list could not be saved: {e}"));
        }
    }

    fn work(&mut self, ctx: &egui::Context, job: impl FnOnce() -> News + Send + 'static) {
        let (send, ctx) = (self.send.clone(), ctx.clone());
        self.worker = Some(std::thread::spawn(move || {
            let _ = send.send(job());
            ctx.request_repaint();
        }));
    }

    /// Measures every folder again, without blocking the window.
    fn look(&mut self) {
        if self.busy() || self.unfinished.is_some() {
            return;
        }
        self.round += 1;
        let (round, phone) = (self.round, self.phone());
        for folder in self.library.folders.clone() {
            self.found.insert(folder.name.clone(), Found::Looking);
            let (send, phone) = (self.send.clone(), phone.clone());
            std::thread::spawn(move || {
                let found = find(phone.as_ref(), &folder).unwrap_or_else(|e| Found::Trouble(e.to_string()));
                let _ = send.send(News::Folder(round, folder, found));
            });
        }
    }
    fn ask_phone(&self, ctx: &egui::Context) {
        let Some(phone) = self.phone() else { return };
        let (send, ctx) = (self.send.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = send.send(News::Phone(phone.serial.clone(), phone.name(), phone.space().ok()));
            ctx.request_repaint();
        });
    }

    fn listen(&mut self, ctx: &egui::Context) {
        while let Ok(news) = self.news.try_recv() {
            match news {
                News::Link(link) => {
                    self.link = link;
                    if self.device().is_some() {
                        self.ask_phone(ctx);
                        self.look();
                    } else {
                        self.phone_folders = None;
                        self.phone_space = None;
                        self.moving.clear();
                        if matches!(self.job, Job::Review(_)) {
                            self.job = Job::Idle;
                        }
                    }
                }
                News::Plugged(plugged) => self.plugged = plugged,
                News::Phone(serial, name, space) => {
                    if self.device().is_some_and(|d| d.serial == serial) {
                        self.phone_name = name;
                        self.phone_space = space;
                    }
                }
                News::Folder(round, _, _) if round != self.round => {}
                News::Folder(_, folder, found) => {
                    if let Found::At(seen) = found
                        && let Some(known) = self.library.folders.iter_mut().find(|f| f.name == folder.name && f.pc == folder.pc)
                        && known.last != Some(seen)
                    {
                        known.last = Some(seen);
                        self.save();
                    }
                    if !matches!(found, Found::At(_)) {
                        self.moving.remove(&folder.name);
                    }
                    self.found.insert(folder.name, found);
                }
                News::Planned(Ok(plan)) => {
                    self.job = if self.device().is_some() { Job::Review(Box::new(plan)) } else { Job::Idle };
                }
                News::Planned(Err(e)) => {
                    self.job = Job::Idle;
                    self.message = Some(e.to_string());
                }
                News::Speed(result) => {
                    self.job = Job::Idle;
                    match (result, self.device().map(|d| d.serial.clone())) {
                        (Ok((up, down)), Some(serial)) => {
                            self.library.speeds.learn(&serial, Side::Pc, Some(up), None);
                            self.library.speeds.learn(&serial, Side::Phone, Some(down), None);
                            self.save();
                        }
                        (Err(Fail::Paused), _) | (Ok(_), None) => {}
                        (Err(e), _) => self.message = Some(e.to_string()),
                    }
                }
                News::PhoneFolders(Ok(list)) => self.phone_folders = Some(list),
                News::PhoneFolders(Err(e)) => self.message = Some(e.to_string()),
                News::Ended(result) => self.ended(ctx, result),
            }
        }
    }

    fn ended(&mut self, ctx: &egui::Context, result: Result<Report>) {
        let Job::Running { meter, .. } = &self.job else { return };
        let mut view = Box::new(meter.view());
        view.current = None;
        self.spent = self.spent.map(|s| s + view.elapsed);
        // Remember this pace for next time, in each direction it was used.
        let (copy, check) = meter.learned();
        if let Some(serial) = self.device().map(|d| d.serial.clone())
            && view.done > 256 * MIB
        {
            for side in [Side::Pc, Side::Phone] {
                if view.crossings.iter().any(|c| c.to == Some(side.other())) {
                    self.library.speeds.learn(&serial, side, copy, check);
                }
            }
            self.save();
        }
        self.unfinished = Journal::load(&self.state).unwrap_or_default();
        self.moving.clear();
        let calm = matches!(result, Ok(_) | Err(Fail::Paused));
        self.job = match result {
            Ok(report) => {
                for c in &view.crossings {
                    if let (Some(f), Some(to)) = (self.library.folders.iter_mut().find(|f| f.name == c.name), c.to)
                        && let Some(last) = &mut f.last
                    {
                        last.on = to;
                    }
                }
                self.found.clear();
                Job::Done { report, view }
            }
            Err(why) => Job::Stopped { why, view },
        };
        self.ask_phone(ctx);
        self.look();
        let attention = if calm { egui::UserAttentionType::Informational } else { egui::UserAttentionType::Critical };
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(attention));
    }

    fn prepare(&mut self, ctx: &egui::Context) {
        let Some(phone) = self.phone() else { return };
        let moves: Vec<(Folder, Side)> =
            self.moving.iter().filter_map(|n| self.folder(n)).filter_map(|f| Some((f.clone(), self.place(f)?.on.other()))).collect();
        self.job = Job::Preparing;
        self.work(ctx, move || News::Planned(engine::prepare(&phone, &moves)));
    }
    fn start(&mut self, ctx: &egui::Context, plan: Option<&Plan>, back: bool) {
        let Some(phone) = self.phone() else { return };
        if let Some(plan) = plan
            && let Err(e) = engine::begin(&self.state, plan)
        {
            self.job = Job::Idle;
            self.message = Some(e.to_string());
            return;
        }
        let amounts = plan.map(|p| (p.to_phone, p.to_pc)).or_else(|| self.unfinished.as_ref().map(|j| (j.bytes() / 2, j.bytes() / 2)));
        if plan.is_some() {
            self.spent = Some(0.0);
        }
        let expected = amounts.and_then(|(up, down)| self.estimate(up, down)).map(|e| e.speed);
        let meter = Arc::new(Meter::new(expected));
        self.job = Job::Running { meter: meter.clone(), back };
        let state = self.state.clone();
        self.work(ctx, move || {
            let turned = if back { engine::turn_back(&phone, &state) } else { Ok(()) };
            News::Ended(turned.and_then(|()| engine::run(&phone, &state, &meter)))
        });
    }
    fn test_speed(&mut self, ctx: &egui::Context) {
        let Some(phone) = self.phone() else { return };
        let meter = Arc::new(Meter::new(None));
        self.job = Job::Testing(meter.clone());
        self.work(ctx, move || News::Speed(engine::speed_check(&phone, &meter, 512 * MIB)));
    }
    fn list_phone(&mut self, ctx: &egui::Context) {
        let Some(phone) = self.phone() else { return };
        let (send, ctx) = (self.send.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = send.send(News::PhoneFolders(phone.list("/sdcard")));
            ctx.request_repaint();
        });
    }
    fn add_pc(&mut self) {
        if let Some(path) = rfd::FileDialog::new().set_title("Choose a folder to add to Castling").pick_folder() {
            self.added(|l| l.add_from_pc(&path));
        }
    }
    fn added(&mut self, add: impl FnOnce(&mut Library) -> Result<()>) {
        match add(&mut self.library) {
            Ok(()) => {
                self.save();
                self.look();
            }
            Err(e) => self.message = Some(e.to_string()),
        }
    }
    /// Takes a folder off the list. Its files stay where they are.
    fn forget(&mut self, name: &str) {
        self.library.folders.retain(|f| f.name != name);
        self.moving.remove(name);
        self.found.remove(name);
        self.save();
    }

    /// Closing mid-swap pauses first, so the last block is written cleanly.
    fn handle_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested())
            && !self.closing
            && let Job::Running { meter, .. } | Job::Testing(meter) = &self.job
        {
            meter.pause();
            self.closing = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        if self.closing && !self.busy() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn window(&mut self, ui: &mut egui::Ui) {
        let all = ui.max_rect();
        let strip = match self.job {
            Job::Running { .. } | Job::Testing(_) | Job::Stopped { .. } => 288.0,
            Job::Done { .. } => 216.0,
            _ => 128.0,
        };
        let strip = ui.ctx().animate_value_with_time(egui::Id::unique("strip"), strip, if self.motion { 0.25 } else { 0.0 });
        let (board, clock) = all.split_top_bottom_at_y(all.bottom() - strip);
        self.board(ui, board);
        self.clock(ui, clock);
        self.dialogs(ui.ctx());
    }
}

fn find(phone: Option<&Phone>, folder: &Folder) -> Result<Found> {
    let on = |side, tree: &crate::model::Tree| Found::At(Seen { on: side, bytes: tree.bytes(), files: tree.files.len() });
    let here = pc::scan(&folder.pc)?;
    let Some(phone) = phone else {
        return Ok(if here.files.is_empty() { Found::Away } else { on(Side::Pc, &here) });
    };
    let there = phone.scan(&folder.phone)?;
    Ok(match (here.files.is_empty(), there.files.is_empty()) {
        (false, true) => on(Side::Pc, &here),
        (true, false) => on(Side::Phone, &there),
        (true, true) => Found::Missing,
        (false, false) => Found::Split,
    })
}

fn watch(ctx: &egui::Context, port: u16, adb: &Mutex<Option<PathBuf>>, send: &Sender<News>) {
    let (mut last, mut plugged) = (Link::Waiting, None);
    loop {
        let seen = pc::plugged_phone();
        if seen != plugged {
            plugged = seen;
            let _ = send.send(News::Plugged(seen));
            ctx.request_repaint();
        }
        let path = adb.lock().ok().and_then(|p| p.clone());
        let now = match adb::ensure_server(path.as_deref(), port).and_then(|()| adb::devices(port)) {
            Err(_) if path.is_none() => Link::NoAdb,
            Err(e) => Link::Trouble(e.to_string()),
            Ok(devices) => match &devices[..] {
                [] => Link::Nobody,
                [d] if d.wireless() => Link::Wireless,
                [d] => match d.state {
                    State::Ready => Link::Ready(d.clone()),
                    State::Locked => Link::Locked,
                    State::Offline => Link::Nobody,
                },
                _ => Link::Several,
            },
        };
        if now != last {
            last = now.clone();
            if send.send(News::Link(now)).is_err() {
                return;
            }
            ctx.request_repaint();
        }
        std::thread::sleep(Duration::from_millis(1200));
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.listen(&ctx);
        self.handle_close(&ctx);
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !dropped.is_empty() && !self.busy() && self.unfinished.is_none() {
            dropped.iter().for_each(|path| self.added(|l| l.add_from_pc(path)));
        }
        let title = match &self.job {
            Job::Running { meter, .. } => {
                let v = meter.view();
                format!("{:.0}% · Castling", v.done as f64 / v.total.max(1) as f64 * 100.0)
            }
            Job::Stopped { .. } => "Paused · Castling".into(),
            Job::Done { .. } => "Done · Castling".into(),
            _ => "Castling".to_owned(),
        };
        let id = egui::Id::unique("title");
        if ctx.data(|d| d.get_temp::<String>(id)).as_ref() != Some(&title) {
            ctx.data_mut(|d| d.insert_temp(id, title.clone()));
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
        self.window(ui);
        if self.busy() {
            ctx.request_repaint_after(Duration::from_millis(if self.motion { 33 } else { 250 }));
        }
    }
    fn on_exit(&mut self) {
        if let Job::Running { meter, .. } | Job::Testing(meter) = &self.job {
            meter.pause();
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }
}

/// Hooks for the tests, which drive the real window without showing it.
impl App {
    pub fn alone(&self) -> bool {
        self.link == Link::Nobody
    }
    pub fn settled(&self) -> bool {
        self.device().is_some() && self.phone_space.is_some() && !self.found.values().any(|f| *f == Found::Looking)
    }
    pub fn add_pc_folder(&mut self, pc: &Path) {
        self.added(|l| l.add_from_pc(pc));
    }
    pub fn add_phone_folder(&mut self, phone: &str, parent: &Path) {
        self.added(|l| l.add_from_phone(phone, parent));
    }
    pub fn progress(&self) -> Option<View> {
        if let Job::Running { meter, .. } = &self.job { Some(meter.view()) } else { None }
    }
    pub fn done(&self) -> bool {
        matches!(self.job, Job::Done { .. })
    }
    pub fn stopped(&self) -> bool {
        matches!(self.job, Job::Stopped { .. })
    }
    pub fn reviewing(&self) -> bool {
        matches!(self.job, Job::Review(_))
    }
    /// Idle, with a measured speed for this phone.
    pub fn measured(&self) -> bool {
        matches!(self.job, Job::Idle) && self.device().is_some_and(|d| self.library.speeds.seen(&d.serial).to_pc.is_some())
    }
    pub fn trouble(&self) -> Option<&str> {
        self.message.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_answer_does_not_replace_a_newer_one() {
        let state = std::env::temp_dir().join(format!("castling-late-{}", std::process::id()));
        // Accepts and never answers, so the app neither sees a phone nor starts a real ADB.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, state.clone(), silent.local_addr().unwrap().port(), None);
        let folder = Folder { name: "Film scans".into(), pc: state.join("Film scans"), phone: "/sdcard/Film scans".into(), last: None };
        let there = Found::At(Seen { on: Side::Phone, bytes: 48, files: 12 });
        app.look();
        let (before, now) = (app.round - 1, app.round);
        app.send.send(News::Folder(now, folder.clone(), there.clone())).unwrap();
        app.send.send(News::Folder(before, folder, Found::Away)).unwrap();
        app.listen(&ctx);
        let _ = std::fs::remove_dir_all(&state);
        assert!(app.found["Film scans"] == there);
    }
}
