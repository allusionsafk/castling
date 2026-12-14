use crate::error::{Result, ensure, fail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub const KIB: u64 = 1 << 10;
pub const MIB: u64 = 1 << 20;
pub const GIB: u64 = 1 << 30;

/// Where a folder lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Pc,
    Phone,
}
impl Side {
    pub fn other(self) -> Self {
        match self {
            Self::Pc => Self::Phone,
            Self::Phone => Self::Pc,
        }
    }
}

/// One file as last seen: its size, and a modification time used only to notice change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub bytes: u64,
    /// Nanoseconds since 1970. The phone reports whole seconds.
    pub modified: u64,
}

/// Relative path, always with `/`, to entry.
pub type Files = BTreeMap<String, Entry>;
pub type Hashes = BTreeMap<String, String>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tree {
    pub files: Files,
    /// Every folder below the root, so that empty ones survive the trip.
    pub dirs: Vec<String>,
}
impl Tree {
    pub fn bytes(&self) -> u64 {
        total(&self.files)
    }
}
pub fn total(files: &Files) -> u64 {
    files.values().map(|e| e.bytes).sum()
}

/// A folder Castling looks after. It always returns to the same two places.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub name: String,
    pub pc: PathBuf,
    pub phone: String,
    /// What was there last time, so the list makes sense with the phone unplugged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<Seen>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub on: Side,
    pub bytes: u64,
    pub files: usize,
}

/// Names must be valid on both systems, or the folder could leave and never come back.
pub fn check_relative(path: &str) -> Result<()> {
    for part in path.split('/') {
        let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || ((stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.chars().count() == 4
                && stem.chars().last().is_some_and(|c| c.is_ascii_digit() || "¹²³".contains(c)));
        let ok =
            !part.is_empty() && !device && !part.ends_with(['.', ' ']) && !part.chars().any(|c| c.is_control() || "<>:\"\\|?*".contains(c));
        ensure(ok, || format!("This name can't exist on both devices: {path}"))?;
        ensure(part.len() <= 255, || format!("This name is too long for the phone: {path}"))?;
    }
    Ok(())
}

/// ADB refuses remote paths over 1024 bytes.
pub fn check_remote(root: &str, relative: &str) -> Result<()> {
    ensure(root.len() + 1 + relative.len() <= 1000, || format!("This path is too long for the phone: {relative}"))
}

/// A phone folder must be a real folder somewhere inside shared storage.
pub fn check_phone_root(root: &str) -> Result<()> {
    let Some(rest) = root.strip_prefix("/sdcard/") else {
        return fail("Phone folders must be inside the phone's shared storage.");
    };
    check_relative(rest)?;
    let top = rest.split('/').next().unwrap_or("");
    let shared = ["Android", "DCIM", "Pictures", "Download", "Documents", "Movies", "Music"];
    ensure(!top.eq_ignore_ascii_case("Android") && !shared.iter().any(|s| s.eq_ignore_ascii_case(rest)), || {
        format!("{rest} belongs to Android. Choose a folder of your own.")
    })
}

pub fn size(bytes: u64) -> String {
    let b = bytes as f64;
    match bytes {
        0..KIB => format!("{bytes} B"),
        KIB..MIB => format!("{:.0} KB", b / KIB as f64),
        MIB..GIB => format!("{:.0} MB", b / MIB as f64),
        _ if b / (GIB as f64) < 100.0 => format!("{:.1} GB", b / GIB as f64),
        _ => format!("{:.0} GB", b / GIB as f64),
    }
}
pub fn speed(bytes_per_second: f64) -> String {
    let mb = bytes_per_second / MIB as f64;
    if mb < 10.0 { format!("{mb:.1} MB/s") } else { format!("{mb:.0} MB/s") }
}
pub fn duration(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min", s.div_ceil(60)),
        _ => {
            let m = s.div_ceil(60);
            format!("{} h {:02} min", m / 60, m % 60)
        }
    }
}
pub fn count(n: usize, one: &str, many: &str) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{out} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_cannot_exist_on_both_sides_are_refused() {
        for bad in ["", "/a", "a/../b", r"C:\x", "a/b:stream", "a/aux.txt", "a/LPT¹", "a/dot.", "a//b", "a\nb", "a/."] {
            assert!(check_relative(bad).is_err(), "accepted {bad:?}");
        }
        assert!(check_relative("media/Tracks/Brio/file 1.zip").is_ok());
        assert!(check_relative("ছবি/été.txt").is_ok());
        assert!(check_relative(&"é".repeat(128)).is_err());
    }

    #[test]
    fn phone_roots_stay_in_shared_storage_and_out_of_androids_folders() {
        for bad in ["/sdcard", "/sdcard/", "/data/x", "/sdcard/../data", "/sdcard/Android/data/x", "/sdcard/DCIM", "/sdcard/download"] {
            assert!(check_phone_root(bad).is_err(), "accepted {bad:?}");
        }
        assert!(check_phone_root("/sdcard/Castling/My Game").is_ok());
        assert!(check_phone_root("/sdcard/Download/My Game").is_ok());
    }

    #[test]
    fn numbers_read_like_a_person_wrote_them() {
        assert_eq!(size(71 * GIB), "71.0 GB");
        assert_eq!(size(160 * GIB), "160 GB");
        assert_eq!(speed(205.4 * MIB as f64), "205 MB/s");
        assert_eq!(duration(59.6), "1 min");
        assert_eq!(duration(3700.0), "1 h 02 min");
        assert_eq!(count(15736, "file", "files"), "15,736 files");
        assert_eq!(count(1, "file", "files"), "1 file");
    }
}
