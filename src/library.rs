//! The folders a person has added, and the small files Castling keeps about them.

use crate::error::{Result, ensure};
use crate::meter::Speeds;
use crate::model::{Folder, check_phone_root, check_relative};
use crate::pc;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Where folders go on the phone unless they came from somewhere else.
pub const PHONE_HOME: &str = "/sdcard/Castling";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub folders: Vec<Folder>,
    pub adb: Option<PathBuf>,
    pub speeds: Speeds,
}

pub fn state_dir() -> PathBuf {
    std::env::var_os("CASTLING_STATE").map(PathBuf::from).unwrap_or_else(|| {
        let base = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
        base.join("ALLUSIONS").join("Castling")
    })
}

impl Library {
    /// An unreadable library is set aside rather than overwritten.
    pub fn load(state: &Path) -> Self {
        let path = state.join("library.json");
        let Ok(text) = fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_else(|_| {
            let _ = fs::rename(&path, state.join("library.damaged.json"));
            Self::default()
        })
    }
    pub fn save(&self, state: &Path) -> Result<()> {
        pc::save(&state.join("library.json"), self)
    }

    pub fn add_from_pc(&mut self, path: &Path) -> Result<()> {
        pc::check_root(path)?;
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.add(Folder { phone: format!("{PHONE_HOME}/{name}"), name, pc: path.to_owned(), last: None })
    }
    pub fn add_from_phone(&mut self, phone: &str, pc_parent: &Path) -> Result<()> {
        let name = phone.rsplit('/').next().unwrap_or("").to_owned();
        let pc = pc_parent.join(&name);
        pc::check_root(&pc)?;
        self.add(Folder { name, pc, phone: phone.into(), last: None })
    }
    fn add(&mut self, folder: Folder) -> Result<()> {
        check_relative(&folder.name)?;
        check_phone_root(&folder.phone)?;
        let overlaps = |a: &str, b: &str| {
            let (a, b) = (format!("{}/", a.to_lowercase()), format!("{}/", b.to_lowercase()));
            a.starts_with(&b) || b.starts_with(&a)
        };
        let pc_text = |f: &Folder| f.pc.to_string_lossy().replace('\\', "/");
        for other in &self.folders {
            ensure(!overlaps(&pc_text(other), &pc_text(&folder)) && !overlaps(&other.phone, &folder.phone), || {
                format!("That folder overlaps with {}, which is already here.", other.name)
            })?;
        }
        self.folders.push(folder);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_folders_are_refused() {
        let mut library = Library::default();
        library.add_from_pc(Path::new(r"C:\Games\Alpha")).unwrap();
        assert!(library.add_from_pc(Path::new(r"C:\Games")).is_err());
        assert!(library.add_from_pc(Path::new(r"c:\games\alpha\data")).is_err());
        assert!(library.add_from_pc(Path::new(r"D:\Alpha")).is_err(), "same place on the phone");
        library.add_from_pc(Path::new(r"C:\Games\Alphabet")).unwrap();
        library.add_from_phone("/sdcard/Beta", Path::new(r"C:\Games")).unwrap();
        assert_eq!(library.folders.len(), 3);
        assert_eq!(library.folders[0].phone, "/sdcard/Castling/Alpha");
    }
}
