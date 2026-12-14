//! Works out an order of moves that fits, when neither side has room for everything.

use crate::model::{Files, GIB, MIB, Side, total};

/// Kept free on purpose, so neither system runs out of room mid-swap.
pub const PC_RESERVE: u64 = 10 * GIB;
pub const PHONE_RESERVE: u64 = 5 * GIB;

const BATCH_BYTES: u64 = GIB;
const BATCH_FILES: usize = 400;
/// Small files occupy whole disk blocks, so count a little extra for each.
const BLOCK: u64 = 4096;

/// What still has to move, for one folder.
#[derive(Clone, Debug)]
pub struct Work {
    pub from: Side,
    /// Which PC drive this folder uses, as an index into [`Room::pc`].
    pub drive: usize,
    pub files: Files,
}

/// Space that may be used, with the reserves already taken off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Room {
    pub pc: Vec<u64>,
    pub phone: u64,
}
impl Room {
    fn slot(&mut self, side: Side, drive: usize) -> &mut u64 {
        match side {
            Side::Pc => &mut self.pc[drive],
            Side::Phone => &mut self.phone,
        }
    }
    fn at(&self, side: Side, drive: usize) -> u64 {
        match side {
            Side::Pc => self.pc[drive],
            Side::Phone => self.phone,
        }
    }
}

fn cost(bytes: u64) -> u64 {
    bytes.next_multiple_of(BLOCK) + BLOCK
}

/// The next group of files to copy, check and release: either one big file or many small ones.
///
/// Taking the largest file that fits keeps the hardest pieces for the moments with the
/// most room, instead of leaving them until last.
pub fn next_batch(work: &[Work], room: &Room) -> Option<(usize, Vec<String>)> {
    let (folder, path, bytes) = work
        .iter()
        .enumerate()
        .flat_map(|(i, w)| {
            let room = room.at(w.from.other(), w.drive);
            w.files.iter().filter(move |(_, e)| cost(e.bytes) <= room).map(move |(p, e)| (i, p, e.bytes))
        })
        .max_by(|a, b| a.2.cmp(&b.2).then(b.0.cmp(&a.0)).then(b.1.cmp(a.1)))?;
    let mut batch = vec![path.clone()];
    if bytes < BATCH_BYTES {
        let mut left = room.at(work[folder].from.other(), work[folder].drive) - cost(bytes);
        let mut used = bytes;
        // Name order keeps neighbouring files together, which both file systems prefer.
        for (p, e) in work[folder].files.iter().filter(|(p, _)| *p != path) {
            if batch.len() == BATCH_FILES {
                break;
            }
            if used + e.bytes <= BATCH_BYTES && cost(e.bytes) <= left {
                left -= cost(e.bytes);
                used += e.bytes;
                batch.push(p.clone());
            }
        }
    }
    Some((folder, batch))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Fits, in this many verified steps.
    Fits { steps: usize },
    /// The end result would not fit.
    Short { side: Side, drive: usize, bytes: u64 },
    /// The end result fits but no order of moves gets there.
    Stuck { side: Side, drive: usize, bytes: u64 },
}

/// Plays the whole swap out on paper first.
pub fn rehearse(work: &[Work], room: &Room) -> Verdict {
    let mut end_pc: Vec<i128> = room.pc.iter().map(|r| *r as i128).collect();
    let mut end_phone = room.phone as i128;
    for w in work {
        let bytes: i128 = w.files.values().map(|e| cost(e.bytes) as i128).sum();
        let sign = if w.from == Side::Pc { 1 } else { -1 };
        end_pc[w.drive] += sign * bytes;
        end_phone -= sign * bytes;
    }
    if end_phone < 0 {
        return Verdict::Short { side: Side::Phone, drive: 0, bytes: end_phone.unsigned_abs() as u64 };
    }
    if let Some((drive, short)) = end_pc.iter().enumerate().find(|(_, r)| **r < 0) {
        return Verdict::Short { side: Side::Pc, drive, bytes: short.unsigned_abs() as u64 };
    }
    let mut work = work.to_vec();
    let mut room = room.clone();
    let mut steps = 0;
    while work.iter().any(|w| !w.files.is_empty()) {
        let Some((folder, batch)) = next_batch(&work, &room) else {
            // The cheapest way out: room for the smallest file that is in the way.
            let (w, e) = work.iter().flat_map(|w| w.files.values().map(move |e| (w, e))).min_by_key(|(_, e)| e.bytes).unwrap();
            let side = w.from.other();
            return Verdict::Stuck { side, drive: w.drive, bytes: cost(e.bytes).saturating_sub(room.at(side, w.drive)).max(MIB) };
        };
        let w = &mut work[folder];
        for path in batch {
            let spent = cost(w.files.remove(&path).unwrap().bytes);
            *room.slot(w.from.other(), w.drive) -= spent;
            *room.slot(w.from, w.drive) += spent;
        }
        steps += 1;
    }
    Verdict::Fits { steps }
}

pub fn remaining(work: &[Work]) -> u64 {
    work.iter().map(|w| total(&w.files)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Entry;

    fn work(from: Side, sizes: &[u64]) -> Work {
        let files = sizes.iter().enumerate().map(|(i, s)| (format!("{i:05}"), Entry { bytes: s * MIB, modified: 0 })).collect();
        Work { from, drive: 0, files }
    }

    #[test]
    fn two_large_games_swap_when_neither_side_has_room() {
        let g = 1024;
        let a = [71 * g, 27 * g, 19 * g, 8 * g, 8 * g, 6 * g, 5 * g, 4 * g, 21 * g, 20 * g, 20 * g];
        let b = [46 * g, 37 * g, 6 * g, 4 * g, 4 * g, 12 * g, 8 * g, 8 * g, 8 * g, 8 * g, 8 * g];
        // 209 GB one way and 149 GB the other, with only 33 and 66 GB to spare.
        let work = [work(Side::Pc, &a), work(Side::Phone, &b)];
        let room = Room { pc: vec![33 * GIB], phone: 66 * GIB };
        assert!(matches!(rehearse(&work, &room), Verdict::Fits { .. }));
    }

    #[test]
    fn an_impossible_end_is_named_with_the_shortfall() {
        let room = Room { pc: vec![GIB], phone: GIB };
        assert!(matches!(
            rehearse(&[work(Side::Pc, &[3 * 1024])], &room),
            Verdict::Short { side: Side::Phone, bytes, .. } if bytes >= 2 * GIB
        ));
    }

    #[test]
    fn a_deadlock_is_found_before_anything_moves() {
        // Ends fit exactly, but a 5 GB file can't pass through 1 GB of room.
        let work = [work(Side::Pc, &[5 * 1024]), work(Side::Phone, &[5 * 1024])];
        let room = Room { pc: vec![GIB], phone: GIB };
        assert!(matches!(rehearse(&work, &room), Verdict::Stuck { .. }));
    }

    #[test]
    fn separate_drives_have_separate_room() {
        let mut other = work(Side::Phone, &[3 * 1024]);
        other.drive = 1;
        let room = Room { pc: vec![100 * GIB, GIB], phone: 0 };
        assert!(matches!(rehearse(&[other], &room), Verdict::Short { side: Side::Pc, drive: 1, .. }));
    }

    #[test]
    fn rehearsals_never_overdraw_and_always_end() {
        // A small fixed generator: no dependency, and failures repeat exactly.
        let mut seed = 7_u64;
        let mut roll = |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        let mut fitted = 0;
        for _ in 0..300 {
            let mut sizes = |n: u64| (0..n).map(|_| roll(4000)).collect::<Vec<_>>();
            let work = [work(Side::Pc, &sizes(40)), work(Side::Phone, &sizes(30))];
            let room = Room { pc: vec![roll(20) * GIB], phone: roll(20) * GIB };
            // Overdrawing would panic: the arithmetic is unsigned and tests check overflow.
            fitted += u32::from(matches!(rehearse(&work, &room), Verdict::Fits { .. }));
        }
        assert!(fitted > 50, "only {fitted} rehearsals fitted");
    }

    #[test]
    fn small_files_travel_together() {
        let w = [work(Side::Pc, &[1; 1000])];
        let (_, batch) = next_batch(&w, &Room { pc: vec![0], phone: 10 * GIB }).unwrap();
        assert_eq!(batch.len(), BATCH_FILES);
    }
}
