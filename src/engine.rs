//! Moves folders in small verified steps.
//!
//! Each step copies a batch, reads the copy back on the receiving device, compares
//! SHA-256, writes the result to disk, and only then deletes those originals. Recovery stops
//! when the saved evidence no longer agrees with the files.

use crate::adb::{Phone, Space};
use crate::error::{Fail, Result, ensure, fail};
use crate::library::PHONE_HOME;
use crate::meter::{Crossing, Meter, Phase};
use crate::model::{Files, Folder, Hashes, MIB, Side, Tree, check_phone_root, check_remote, count, size, total};
use crate::pc;
use crate::plan::{self, PC_RESERVE, PHONE_RESERVE, Room, Verdict, Work};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Files smaller than this are simply sent again after an interruption.
const RESUME_FROM: u64 = 64 * MIB;

/// What was agreed when the swap started. Written once.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Journal {
    version: u32,
    pub serial: String,
    pub items: Vec<Item>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub folder: Folder,
    pub to: Side,
    files: BTreeMap<String, u64>,
    dirs: Vec<String>,
}
/// The step in hand. Rewritten as the swap goes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Step {
    batch: Option<Batch>,
    notes: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Batch {
    item: usize,
    files: Files,
    /// Receipts: these originals may be gone, because their copies matched.
    verified: Hashes,
}

impl Journal {
    fn path(state: &Path) -> PathBuf {
        state.join("swap.json")
    }
    pub fn load(state: &Path) -> Result<Option<Self>> {
        let path = Self::path(state);
        if !path.try_exists()? {
            return Ok(None);
        }
        let journal: Self = serde_json::from_slice(&fs::read(&path)?)?;
        ensure(journal.version == 1, || "This swap was started by a different version of Castling.".into())?;
        Ok(Some(journal))
    }
    /// Where each folder is going, for showing an unfinished swap.
    pub fn moves(&self) -> impl Iterator<Item = (&Folder, Side)> {
        self.items.iter().map(|i| (&i.folder, i.to))
    }
    pub fn bytes(&self) -> u64 {
        self.items.iter().flat_map(|i| i.files.values()).sum()
    }
}
impl Step {
    fn path(state: &Path) -> PathBuf {
        state.join("step.json")
    }
    fn load(state: &Path) -> Result<Self> {
        let path = Self::path(state);
        if path.try_exists()? { Ok(serde_json::from_slice(&fs::read(path)?)?) } else { Ok(Self::default()) }
    }
    fn save(&self, state: &Path) -> Result<()> {
        pc::save(&Self::path(state), self)
    }
}

/// A checked proposal. Nothing has been changed yet.
#[derive(Clone, Debug)]
pub struct Plan {
    journal: Journal,
    pub to_phone: u64,
    pub to_pc: u64,
    pub files: usize,
    pub steps: usize,
    pub pc_after: Vec<(PathBuf, Space)>,
    pub phone_after: Space,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub files: usize,
    pub bytes: u64,
    /// Things worth knowing that didn't stop the swap.
    pub notes: Vec<String>,
}

impl Plan {
    pub fn moves(&self) -> impl Iterator<Item = (&Folder, Side, u64)> {
        self.journal.items.iter().map(|i| (&i.folder, i.to, i.files.values().sum()))
    }
}

pub fn scan(phone: &Phone, folder: &Folder, side: Side) -> Result<Tree> {
    match side {
        Side::Pc => pc::scan(&folder.pc),
        Side::Phone => phone.scan(&folder.phone),
    }
}
fn stat(phone: &Phone, folder: &Folder, side: Side, paths: &[String]) -> Result<Files> {
    match side {
        Side::Pc => pc::stat(&folder.pc, paths),
        Side::Phone => phone.stat(&folder.phone, paths),
    }
}

fn drives<'a>(folders: impl Iterator<Item = &'a Folder>) -> Vec<PathBuf> {
    folders.map(|f| pc::volume(&f.pc)).collect::<BTreeSet<_>>().into_iter().collect()
}
fn drive_of(drives: &[PathBuf], folder: &Folder) -> usize {
    drives.iter().position(|d| *d == pc::volume(&folder.pc)).unwrap_or(0)
}
fn room(phone: &Phone, drives: &[PathBuf]) -> Result<(Room, Vec<Space>, Space)> {
    let pc: Vec<Space> = drives.iter().map(|d| pc::space(d)).collect::<Result<_>>()?;
    let phone = phone.space()?;
    let room = Room { pc: pc.iter().map(|s| s.free.saturating_sub(PC_RESERVE)).collect(), phone: phone.free.saturating_sub(PHONE_RESERVE) };
    Ok((room, pc, phone))
}

/// Looks at everything and refuses early, while refusing is still free.
pub fn prepare(phone: &Phone, moves: &[(Folder, Side)]) -> Result<Plan> {
    ensure(!moves.is_empty(), || "Choose at least one folder to move.".into())?;
    let drives = drives(moves.iter().map(|(f, _)| f));
    let mut items = Vec::new();
    let mut work = Vec::new();
    for (folder, to) in moves {
        let name = &folder.name;
        pc::check_root(&folder.pc)?;
        check_phone_root(&folder.phone)?;
        pc::check_writable(&folder.pc)?;
        let source = scan(phone, folder, to.other())?;
        let target = scan(phone, folder, *to)?;
        ensure(!source.files.is_empty(), || format!("{name} has no files to move."))?;
        ensure(target.files.is_empty(), || {
            format!("There are already files where {name} would go. Castling never writes over them, so move or rename one copy first.")
        })?;
        for path in source.files.keys() {
            check_remote(&folder.phone, path)?;
        }
        if to.other() == Side::Pc
            && let Some(file) = pc::in_use(&folder.pc, &source.files)?
        {
            return fail(format!("Another program is using {name} ({file}). Close it and try again."));
        }
        items.push(Item {
            folder: folder.clone(),
            to: *to,
            files: source.files.iter().map(|(p, e)| (p.clone(), e.bytes)).collect(),
            dirs: source.dirs,
        });
        work.push(Work { from: to.other(), drive: drive_of(&drives, folder), files: source.files });
    }
    let (room, pc_space, phone_space) = room(phone, &drives)?;
    let place = |side, drive: usize| match side {
        Side::Pc => drives[drive].display().to_string(),
        Side::Phone => "the phone".into(),
    };
    let steps = match plan::rehearse(&work, &room) {
        Verdict::Fits { steps } => steps,
        Verdict::Short { side, drive, bytes } => {
            return fail(format!("This won't fit. Free {} more on {} first.", size(bytes), place(side, drive)));
        }
        Verdict::Stuck { side, drive, bytes } => {
            return fail(format!(
                "This would fit once finished, but there isn't enough working room to get there. Free at least {} on {}.",
                size(bytes),
                place(side, drive)
            ));
        }
    };
    let sum = |side: Side| work.iter().filter(|w| w.from == side).map(|w| total(&w.files)).sum::<u64>();
    let (to_phone, to_pc) = (sum(Side::Pc), sum(Side::Phone));
    let pc_after = drives
        .iter()
        .zip(&pc_space)
        .enumerate()
        .map(|(i, (drive, space))| {
            let on = |side| work.iter().filter(|w| w.drive == i && w.from == side).map(|w| total(&w.files)).sum::<u64>();
            (drive.clone(), Space { free: (space.free + on(Side::Pc)).saturating_sub(on(Side::Phone)), total: space.total })
        })
        .collect();
    Ok(Plan {
        files: items.iter().map(|i| i.files.len()).sum(),
        journal: Journal { version: 1, serial: phone.serial.clone(), items },
        to_phone,
        to_pc,
        steps,
        pc_after,
        phone_after: Space { free: (phone_space.free + to_pc).saturating_sub(to_phone), total: phone_space.total },
    })
}

/// Records the plan. From here on the swap can always be resumed or turned back.
pub fn begin(state: &Path, plan: &Plan) -> Result<()> {
    ensure(Journal::load(state)?.is_none(), || "Finish the swap in progress first.".into())?;
    Step::default().save(state)?;
    pc::save(&Journal::path(state), &plan.journal)
}

/// Changes direction: everything goes back to where it was.
pub fn turn_back(phone: &Phone, state: &Path) -> Result<()> {
    let mut journal = Journal::load(state)?.ok_or(Fail::Other("There is no swap to turn back.".into()))?;
    ensure(journal.serial == phone.serial, || "Connect the phone this swap was started with.".into())?;
    let mut step = Step::load(state)?;
    if let Some(batch) = &step.batch {
        // A matching path alone is insufficient evidence for removing a destination.
        let item = journal.items.get(batch.item).ok_or(Fail::Other("Recovery required. Invalid batch.".into()))?;
        ensure(batch.files.keys().all(|p| item.files.contains_key(p)), || "Recovery required. Unexpected batch path.".into())?;
        let paths: Vec<String> = batch.files.keys().cloned().collect();
        let originals = stat(phone, &item.folder, item.to.other(), &paths)?;
        let copies = stat(phone, &item.folder, item.to, &paths)?;
        // A sole surviving copy must still agree with a durable receipt before changing direction.
        let sole: Vec<_> = paths.iter().filter(|p| !originals.contains_key(*p)).cloned().collect();
        for path in &sole {
            ensure(copies.contains_key(path) && batch.verified.contains_key(path), || {
                format!("Recovery required. Missing receipt or copy for {path}.")
            })?;
        }
        if !sole.is_empty() {
            let hashes = match item.to {
                Side::Phone => phone.hashes(&item.folder.phone, &sole, &|_| Ok(()))?,
                Side::Pc => sole
                    .iter()
                    .map(|p| Ok((p.clone(), pc::hash(&pc::locate(&item.folder.pc, p)?, &|_| Ok(()))?)))
                    .collect::<Result<Hashes>>()?,
            };
            for path in &sole {
                ensure(hashes.get(path) == batch.verified.get(path), || format!("Recovery required. {path} changed after verification."))?;
            }
        }
        let drop: Vec<String> = copies.keys().filter(|p| originals.contains_key(*p)).cloned().collect();

        // Whichever side is the PC's stays still until the other is removed.
        let mut held = hold(&item.folder, &drop, if item.to == Side::Pc { pc::Held::original } else { pc::Held::copy })?;
        for path in &drop {
            ensure(prefix_matches(phone, &item.folder, path, item.to, originals[path].bytes, copies[path].bytes)?, || {
                format!("Recovery required. {path} differs. Preserve the destination elsewhere before reversing.")
            })?;
        }
        remove(phone, &item.folder, item.to, &drop, &mut held)?;
        step.batch = None;
        step.save(state)?;
    }
    for item in &mut journal.items {
        item.to = item.to.other();
    }
    pc::save(&Journal::path(state), &journal)
}

// Compare exactly the bytes already written, including short interrupted copies.
fn prefix_matches(phone: &Phone, folder: &Folder, path: &str, to: Side, original: u64, copied: u64) -> Result<bool> {
    if copied > original {
        return Ok(false);
    }
    let local = pc::locate(&folder.pc, path)?;
    let mut hash = Sha256::new();
    if std::io::copy(&mut File::open(local)?.take(copied), &mut hash)? != copied {
        return Ok(false);
    }
    let remote = if to == Side::Phone {
        phone.hashes(&folder.phone, &[path.to_owned()], &|_| Ok(()))?.remove(path)
    } else {
        Some(phone.prefix_hash(&folder.phone, path, copied)?)
    };
    Ok(remote == Some(format!("{:x}", hash.finalize())))
}

/// PC files that nothing else can change while they are compared and released.
type HeldFiles = BTreeMap<String, pc::Held>;

fn hold(folder: &Folder, paths: &[String], open: fn(&Path) -> Result<pc::Held>) -> Result<HeldFiles> {
    let busy = |p: &str, e: Fail| {
        Fail::Other(format!(
            "Windows won't let Castling hold {p} still because it is in use or protected. Close {}, then choose Resume. ({e})",
            folder.name
        ))
    };
    paths.iter().map(|p| Ok((p.clone(), open(&pc::locate(&folder.pc, p)?).map_err(|e| busy(p, e))?))).collect()
}

/// Deletes from one side. On the PC, only files held since before they were compared.
fn remove(phone: &Phone, folder: &Folder, side: Side, paths: &[String], held: &mut HeldFiles) -> Result<()> {
    match side {
        Side::Phone => phone.remove(&folder.phone, paths),
        Side::Pc => paths.iter().try_for_each(|p| {
            let file = held.remove(p).ok_or_else(|| Fail::Other(format!("Recovery required. {p} was not held while it was checked.")))?;
            file.remove().map_err(|e| {
                Fail::Other(format!("Windows kept {p} because it is in use or protected. Close {}, then choose Resume. ({e})", folder.name))
            })
        }),
    }
}

struct Run<'a> {
    phone: &'a Phone,
    state: &'a Path,
    meter: &'a Meter,
    step: Step,
}

/// Runs, or resumes, the recorded swap until it is finished, paused or interrupted.
pub fn run(phone: &Phone, state: &Path, meter: &Meter) -> Result<Report> {
    let journal = Journal::load(state)?.ok_or(Fail::Other("There is no swap to resume.".into()))?;
    ensure(journal.serial == phone.serial, || "Connect the phone this swap was started with.".into())?;
    let _awake = pc::Awake::new();
    let mut run = Run { phone, state, meter, step: Step::load(state)? };
    if let Some(batch) = &run.step.batch {
        ensure(journal.items.get(batch.item).is_some_and(|i| batch.files.keys().all(|p| i.files.contains_key(p))), || {
            "Recovery required. Invalid batch.".into()
        })?;
    }
    let drives = drives(journal.items.iter().map(|i| &i.folder));
    let mut work = run.reconcile(&journal, &drives)?;
    let left: usize = work.iter().map(|w| w.files.len()).sum();
    let files: usize = journal.items.iter().map(|i| i.files.len()).sum();
    let bytes = journal.bytes().max(plan::remaining(&work));
    meter.totals(bytes, bytes - plan::remaining(&work), files, files - left);

    let crossing = |(item, w): (&Item, &Work)| {
        let total = item.files.values().sum::<u64>().max(total(&w.files));
        Crossing { name: item.folder.name.clone(), to: Some(item.to), total, crossed: total - plan::remaining(std::slice::from_ref(w)) }
    };
    meter.crossings(journal.items.iter().zip(&work).map(crossing).collect());

    loop {
        meter.checkpoint()?;
        if run.step.batch.is_none() {
            let (room, _, _) = room(phone, &drives)?;
            let Some((item, paths)) = plan::next_batch(&work, &room) else {
                if work.iter().all(|w| w.files.is_empty()) {
                    break;
                }
                return fail("Neither device has room for the next file. Free some space, then choose Resume.");
            };
            let files = stat(phone, &journal.items[item].folder, work[item].from, &paths)?;
            if let Some(path) = paths.iter().find(|p| !files.contains_key(*p)) {
                return fail(format!("Recovery required. {path} disappeared before copying. Restore it before resuming."));
            }
            run.step.batch = Some(Batch { item, files, verified: Hashes::new() });
            run.step.save(state)?;
        }
        let batch = run.step.batch.clone().unwrap();
        run.settle_batch(batch.item, &journal.items[batch.item])?;
        for path in batch.files.keys() {
            work[batch.item].files.remove(path);
        }
    }

    meter.enter(Phase::Finishing);
    for item in &journal.items {
        match item.to {
            Side::Phone => {
                phone.make_dirs(&item.folder.phone, &item.dirs)?;
                pc::prune(&item.folder.pc)?;
            }
            Side::Pc => {
                fs::create_dir_all(&item.folder.pc)?;
                for dir in &item.dirs {
                    fs::create_dir_all(pc::locate(&item.folder.pc, dir)?)?;
                }
                phone.prune(&item.folder.phone)?;
            }
        }
        let left = scan(phone, &item.folder, item.to.other())?.files.len();
        if left > 0 {
            run.note(format!(
                "{} appeared in {} during the swap and stayed on the {}.",
                count(left, "new file", "new files"),
                item.folder.name,
                if item.to == Side::Phone { "PC" } else { "phone" }
            ));
        }
    }
    phone.flush()?;
    let report = Report { files, bytes: journal.bytes(), notes: run.step.notes };
    fs::remove_file(Journal::path(state))?; // This is the moment the swap is over.
    let _ = fs::remove_file(Step::path(state));
    Ok(report)
}

impl Run<'_> {
    fn note(&mut self, text: String) {
        if self.step.notes.len() < 50 && !self.step.notes.contains(&text) {
            self.step.notes.push(text);
        }
    }

    /// Compares the plan with what is really on both devices.
    fn reconcile(&mut self, journal: &Journal, drives: &[PathBuf]) -> Result<Vec<Work>> {
        self.meter.enter(Phase::Looking);
        let mut all = Vec::new();
        for (index, item) in journal.items.iter().enumerate() {
            self.meter.checkpoint()?;
            let batch = self.step.batch.as_ref().filter(|b| b.item == index);
            if item.to == Side::Phone && item.folder.phone.starts_with(&format!("{PHONE_HOME}/")) {
                self.phone.hide_from_gallery(PHONE_HOME)?;
            }
            let source = scan(self.phone, &item.folder, item.to.other())?.files;
            let target = scan(self.phone, &item.folder, item.to)?.files;
            let mut files = Files::new();
            for path in item.files.keys() {
                let ours = batch.is_some_and(|b| b.files.contains_key(path));
                match (source.get(path), target.get(path)) {
                    (Some(_), Some(_)) if !ours => {
                        return fail(format!("{path} is on both devices and Castling didn't put it there. Both copies were kept."));
                    }
                    (Some(entry), _) => {
                        files.insert(path.clone(), *entry);
                    }
                    (None, Some(_)) => {}
                    (None, None) => return fail(format!("Recovery required. {path} is missing from both devices. Restore a backup.")),
                }
            }
            all.push(Work { from: item.to.other(), drive: drive_of(drives, &item.folder), files });
        }
        Ok(all)
    }

    /// Copies, checks and releases the batch in hand.
    fn settle_batch(&mut self, index: usize, item: &Item) -> Result<()> {
        let from = item.to.other();
        let folder = &item.folder;
        let (mut bytes, mut files) = (0, 0);
        'verify: {
            let batch = self.step.batch.clone().ok_or(Fail::Other("The saved step is missing.".into()))?;
            let paths: Vec<String> = batch.files.keys().cloned().collect();
            let originals = stat(self.phone, folder, from, &paths)?;
            let copies = stat(self.phone, folder, item.to, &paths)?;
            self.meter.step(index, &folder.name, from, originals.values().map(|e| e.bytes).sum());

            // Originals that are already gone must have a receipt, and the copy must still match it.
            let gone: Vec<String> = paths.iter().filter(|p| !originals.contains_key(*p)).cloned().collect();
            let (receipts, strays): (Vec<_>, Vec<_>) =
                gone.into_iter().partition(|p| batch.verified.contains_key(p) && copies.contains_key(p));
            if let Some(path) = strays.first() {
                return fail(format!("Recovery required. {path} has no original and verified copy pair. Keep both folders."));
            }
            let rechecked = match item.to {
                Side::Phone => self.phone.hashes(&folder.phone, &receipts, &|_| self.meter.checkpoint())?,
                Side::Pc => self.pc_hashes(folder, &receipts)?,
            };
            for path in &receipts {
                ensure(rechecked.get(path) == batch.verified.get(path), || {
                    format!("Recovery required. {path} changed after verification. Keep both folders.")
                })?;
            }

            // From here until they are deleted, PC originals can be read by others but not changed.
            let present: Vec<String> = paths.iter().filter(|p| originals.contains_key(*p)).cloned().collect();
            let mut held = if from == Side::Pc { hold(folder, &present, pc::Held::original)? } else { HeldFiles::new() };
            let originals = if from == Side::Pc { stat(self.phone, folder, from, &paths)? } else { originals };

            // A file edited since the step began is simply copied as it is now.
            let changed: BTreeSet<&String> = present.iter().filter(|p| originals[*p] != batch.files[*p]).collect();
            if !changed.is_empty() {
                let current = self.step.batch.as_mut().unwrap();
                for path in &present {
                    current.files.insert(path.clone(), originals[path]);
                }
                self.step.save(self.state)?;
            }

            for path in &present {
                if let Some(copy) = copies.get(path) {
                    ensure(prefix_matches(self.phone, folder, path, item.to, originals[path].bytes, copy.bytes)?, || {
                        format!("Recovery required. {path} differs from the original. Move the conflicting copy aside.")
                    })?;
                }
            }
            let mut sent = self.copy(folder, from, &present, &originals, &copies, &changed)?;
            if present.is_empty() {
                break 'verify;
            }

            self.meter.enter(Phase::Checking);
            match from {
                Side::Pc => self.phone.flush()?,
                // What is hashed next is what stays on the PC once the phone's originals go.
                Side::Phone => held = hold(folder, &present, pc::Held::copy)?,
            }
            let on_phone = |path: &str| self.meter.checked(originals.get(path).map_or(0, |e| e.bytes));
            let (pc_side, phone_side) = std::thread::scope(|scope| {
                let local = scope.spawn(|| {
                    let rest: Vec<String> = present.iter().filter(|p| !sent.contains_key(*p)).cloned().collect();
                    self.pc_hashes(folder, &rest)
                });
                let remote = self.phone.hashes(&folder.phone, &present, &on_phone);
                (local.join().unwrap_or_else(|_| fail("The PC check stopped unexpectedly.")), remote)
            });
            sent.extend(pc_side?);
            let phone_side = phone_side?;
            let after = stat(self.phone, folder, from, &present)?;
            let good: Vec<String> = present
                .iter()
                .filter(|p| sent.contains_key(*p) && sent.get(*p) == phone_side.get(*p) && after.get(*p) == originals.get(*p))
                .cloned()
                .collect();

            if let Some(path) = present.iter().find(|p| !good.contains(p)) {
                return fail(format!(
                    "Recovery required. {path} did not match. Move the destination copy to a separate safe folder before resuming."
                ));
            }

            // Write the receipts down before deleting anything.
            let current = self.step.batch.as_mut().unwrap();
            current.verified.extend(good.iter().map(|p| (p.clone(), phone_side[p].clone())));
            self.step.save(self.state)?;

            self.meter.enter(Phase::Releasing);
            // Receipts may take time to persist. The PC's files have been held still since before they were
            // hashed. Nothing can hold the phone's, so they are read again.
            let remote = self.phone.hashes(&folder.phone, &good, &|_| self.meter.checkpoint())?;
            for path in &good {
                ensure(held.contains_key(path) && remote.get(path) == sent.get(path), || {
                    format!("Recovery required. {path} changed before removal. Both copies were kept.")
                })?;
            }
            remove(self.phone, folder, from, &good, &mut held)?;
            bytes += good.iter().map(|p| originals[p].bytes).sum::<u64>();
            files += good.len();
        }
        self.step.batch = None;
        self.step.save(self.state)?;
        self.meter.settle(bytes, files);
        Ok(())
    }

    fn pc_hashes(&self, folder: &Folder, paths: &[String]) -> Result<Hashes> {
        paths.iter().map(|p| Ok((p.clone(), pc::hash(&pc::locate(&folder.pc, p)?, &|_| self.meter.checkpoint())?))).collect()
    }

    /// Returns SHA-256 for files that were read from the PC in one go while sending.
    fn copy(
        &self,
        folder: &Folder,
        from: Side,
        present: &[String],
        originals: &Files,
        copies: &Files,
        changed: &BTreeSet<&String>,
    ) -> Result<Hashes> {
        self.meter.enter(Phase::Copying);
        let mut sent = Hashes::new();
        let mut session = self.phone.session()?;
        let tick = |bytes| self.meter.copied(bytes);
        for path in present {
            self.meter.checkpoint()?;
            self.meter.file(path);
            let entry = originals[path];
            let have = copies.get(path).map(|c| c.bytes).filter(|_| !changed.contains(path));
            let local = pc::locate(&folder.pc, path)?;
            if have == Some(entry.bytes) {
                self.meter.already(entry.bytes);
                continue;
            }
            let resume = have.filter(|h| *h >= RESUME_FROM && *h < entry.bytes);
            self.meter.already(resume.unwrap_or(0));
            match (from, resume) {
                (Side::Pc, None) => {
                    let hash = session.send(&mut File::open(&local)?, &folder.phone, path, entry.modified, &tick)?;
                    sent.insert(path.clone(), hash);
                }
                (Side::Pc, Some(offset)) => {
                    session.send_rest(&mut File::open(&local)?, offset, &folder.phone, path, entry.modified, &tick)?;
                }
                (Side::Phone, None) => {
                    if let Some(parent) = local.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    let mut file = if copies.contains_key(path) { File::create(&local)? } else { File::create_new(&local)? };
                    session.receive(&folder.phone, path, &mut file, &tick)?;
                    pc::settle(&file, entry.modified)?;
                }
                (Side::Phone, Some(offset)) => {
                    let mut file = OpenOptions::new().write(true).open(&local)?;
                    file.set_len(offset)?;
                    file.seek(SeekFrom::Start(offset))?;
                    session.receive_rest(&folder.phone, path, offset, &mut file, &tick)?;
                    pc::settle(&file, entry.modified)?;
                }
            }
        }
        Ok(sent)
    }
}

/// Sends and fetches a throwaway file to measure this cable, port and phone.
pub fn speed_check(phone: &Phone, meter: &Meter, bytes: u64) -> Result<(f64, f64)> {
    // A dot folder, so the gallery never looks inside.
    let dir = "/sdcard/.castling-speed-check".to_owned();
    let name = "sample.bin".to_owned();
    let local = std::env::temp_dir().join(format!("castling-speed-{}.bin", std::process::id()));
    ensure(phone.space()?.free > bytes + PHONE_RESERVE / 5, || "The phone is too full for a speed check.".into())?;
    let measure = || -> Result<(f64, f64)> {
        {
            // Not zeros: some phones compress or skip those.
            use std::io::Write;
            let mut file = std::io::BufWriter::with_capacity(MIB as usize, File::create(&local)?);
            let mut x = 0x9e37_79b9_7f4a_7c15_u64;
            for _ in 0..bytes / 8 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                file.write_all(&x.to_le_bytes())?;
            }
        }
        meter.totals(bytes * 2, 0, 2, 0);
        meter.step(0, "Speed check", Side::Pc, bytes);
        meter.enter(Phase::Copying);
        let tick = |n| meter.copied(n);
        let mut session = phone.session()?;
        let start = std::time::Instant::now();
        session.send(&mut File::open(&local)?, &dir, &name, 0, &tick)?;
        let up = bytes as f64 / start.elapsed().as_secs_f64();
        meter.settle(bytes, 1);
        meter.step(0, "Speed check", Side::Phone, bytes);
        let start = std::time::Instant::now();
        session.receive(&dir, &name, &mut File::create(&local)?, &tick)?;
        let down = bytes as f64 / start.elapsed().as_secs_f64();
        Ok((up, down))
    };
    let result = measure();
    let _ = fs::remove_file(&local);
    let _ = phone.remove(&dir, &[name]);
    let _ = phone.prune(&dir);
    result
}
