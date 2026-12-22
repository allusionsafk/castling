//! Everything Castling does to the Windows side.

use crate::adb::Space;
use crate::error::{Result, ensure, fail};
use crate::model::{Entry, Files, Tree, check_relative};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GETIDLIST_FILTER_CLASS, CM_GETIDLIST_FILTER_PRESENT, CM_Get_Device_ID_List_SizeW, CM_Get_Device_ID_ListW, CR_SUCCESS,
};
use windows_sys::Win32::Foundation::GENERIC_READ;
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    FILE_WRITE_ATTRIBUTES, FileDispositionInfo, GetDiskFreeSpaceExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    SetFileInformationByHandle,
};
use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};

/// What Windows says when another program has the file open.
const SHARING_VIOLATION: i32 = 32;

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

/// Who made the phone on the cable, as far as setting it up goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Maker {
    Samsung,
    Android,
    Apple,
}

/// The phone Windows has open as a media device. This works before USB debugging is on.
pub fn plugged_phone() -> Option<Maker> {
    // Windows' own class for portable devices. USB drives are in it too, under another kind of name.
    let class = wide(OsStr::new("{eec5ad98-8080-425f-922a-dabf3de3f69a}"));
    let flags = CM_GETIDLIST_FILTER_CLASS | CM_GETIDLIST_FILTER_PRESENT;
    let mut size = 0;
    // SAFETY: `class` ends in a null, and the list is written only within the size asked for.
    let list = unsafe {
        if CM_Get_Device_ID_List_SizeW(&mut size, class.as_ptr(), flags) != CR_SUCCESS {
            return None;
        }
        let mut list = vec![0_u16; size as usize];
        if CM_Get_Device_ID_ListW(class.as_ptr(), list.as_mut_ptr(), size, flags) != CR_SUCCESS {
            return None;
        }
        list
    };
    list.split(|c| *c == 0).find_map(|id| maker(&String::from_utf16_lossy(id)))
}
fn maker(id: &str) -> Option<Maker> {
    match id.to_ascii_uppercase().strip_prefix("USB\\VID_")?.get(..4)? {
        "04E8" => Some(Maker::Samsung),
        "05AC" => Some(Maker::Apple),
        _ => Some(Maker::Android),
    }
}

/// Keeps Windows awake while a swap runs on this thread.
pub struct Awake;
impl Awake {
    pub fn new() -> Self {
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        Self
    }
}
impl Default for Awake {
    fn default() -> Self {
        Self::new()
    }
}
impl Drop for Awake {
    fn drop(&mut self) {
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}

/// The drive a folder is on, such as `C:\`.
pub fn volume(path: &Path) -> PathBuf {
    path.ancestors().last().unwrap_or(path).to_owned()
}

pub fn space(path: &Path) -> Result<Space> {
    let root = wide(volume(path).as_os_str());
    let (mut free, mut total) = (0, 0);
    if unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(Space { free, total })
}

fn entry(meta: &Metadata) -> Entry {
    let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64);
    Entry { bytes: meta.len(), modified }
}

/// Refuses junctions and symbolic links anywhere on the way to a file, so that a
/// swap can never write or delete outside the folder it was given.
fn no_link(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => ensure(meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0, || {
            format!("{} is a link or an online-only file. Castling only moves real files.", path.display())
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub fn locate(root: &Path, relative: &str) -> Result<PathBuf> {
    check_relative(relative)?;
    let mut path = root.to_owned();
    no_link(&path)?;
    for part in relative.split('/') {
        path.push(part);
        no_link(&path)?;
    }
    Ok(path)
}

/// Decides whether a folder is sensible to hand to Castling at all.
pub fn check_root(root: &Path) -> Result<()> {
    let parts: Vec<_> = root.components().collect();
    ensure(matches!(parts.first(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_))), || {
        "Choose a folder on one of this PC's own drives.".into()
    })?;
    ensure(parts.len() > 2, || "Choose a folder, not a whole drive.".into())?;
    let lower = |p: &Path| p.to_string_lossy().trim_end_matches('\\').to_lowercase();
    let me = lower(root);
    let inside = |outer: &str, inner: &str| inner == outer || inner.starts_with(&format!("{outer}\\"));
    for (variable, whole_tree) in [
        ("SystemRoot", true),
        ("ProgramFiles", false),
        ("ProgramFiles(x86)", false),
        ("ProgramData", false),
        ("USERPROFILE", false),
        ("APPDATA", false),
        ("LOCALAPPDATA", false),
    ] {
        if let Some(place) = std::env::var_os(variable) {
            let place = lower(Path::new(&place));
            // Never the place itself or a parent of it; for Windows, nothing inside either.
            ensure(!inside(&me, &place) && !(whole_tree && inside(&place, &me)), || {
                "Windows needs that folder. Choose one game or project folder.".into()
            })?;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        ensure(!inside(&me, &lower(&exe)), || "Castling is running from inside that folder.".into())?;
    }
    no_link(root)
}

/// Confirms Castling can both write and delete here, before anything is promised.
pub fn check_writable(root: &Path) -> Result<()> {
    let Some(existing) = root.ancestors().find(|p| p.is_dir()) else {
        return fail(format!("{} isn't available.", volume(root).display()));
    };
    let probe = existing.join(format!(".castling-check-{}", std::process::id()));
    let ok = File::create_new(&probe).is_ok() && fs::remove_file(&probe).is_ok();
    ensure(ok, || format!("Windows won't let Castling change {}. Move the folder somewhere you own first.", existing.display()))
}

pub fn scan(root: &Path) -> Result<Tree> {
    let mut tree = Tree::default();
    no_link(root)?;
    if !root.try_exists()? {
        return Ok(tree);
    }
    let mut waiting = vec![root.to_owned()];
    while let Some(folder) = waiting.pop() {
        for item in fs::read_dir(&folder)? {
            let path = item?.path();
            let meta = fs::symlink_metadata(&path)?;
            no_link(&path)?;
            let relative = path.strip_prefix(root).ok().and_then(Path::to_str).map(|s| s.replace('\\', "/"));
            let Some(relative) = relative else {
                return fail(format!("{} has a name that isn't valid text.", path.display()));
            };
            check_relative(&relative)?;
            if meta.is_dir() {
                tree.dirs.push(relative);
                waiting.push(path);
            } else {
                tree.files.insert(relative, entry(&meta));
            }
        }
    }
    tree.dirs.sort();
    Ok(tree)
}

pub fn stat(root: &Path, paths: &[String]) -> Result<Files> {
    let mut files = Files::new();
    for path in paths {
        match fs::symlink_metadata(locate(root, path)?) {
            Ok(meta) if meta.is_file() => {
                files.insert(path.clone(), entry(&meta));
            }
            Ok(_) => return fail(format!("{path} is no longer a file.")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(files)
}

/// Finds a file another program is using, which is how a running game shows itself.
pub fn in_use(root: &Path, files: &Files) -> Result<Option<String>> {
    for path in files.keys() {
        if let Err(e) = OpenOptions::new().read(true).share_mode(0).open(locate(root, path)?)
            && e.raw_os_error() == Some(SHARING_VIOLATION)
        {
            return Ok(Some(path.clone()));
        }
    }
    Ok(None)
}

/// Reads a file back from disk and returns its SHA-256.
pub fn hash(path: &Path, tick: &dyn Fn(u64) -> Result<()>) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            return Ok(format!("{:x}", hash.finalize()));
        }
        hash.update(&buffer[..n]);
        tick(n as u64)?;
    }
}

/// Forces a finished copy out of Windows' cache, and restores its date.
pub fn settle(file: &File, modified: u64) -> Result<()> {
    let date: SystemTime = UNIX_EPOCH + Duration::from_nanos(modified);
    let _ = file.set_modified(date); // Only cosmetic if a drive refuses.
    Ok(file.sync_all()?)
}

/// A file that no other program can change, rename or delete until this is dropped.
///
/// What was hashed is therefore still what is there when an original is released. Others
/// may keep reading it.
#[derive(Debug)]
pub struct Held(File);
impl Held {
    /// Holds an original that may be deleted later, so a refusal comes before any copying.
    pub fn original(path: &Path) -> Result<Self> {
        Self::open(path, GENERIC_READ | DELETE | FILE_WRITE_ATTRIBUTES)
    }
    /// Holds a finished copy while its original is released.
    pub fn copy(path: &Path) -> Result<Self> {
        Self::open(path, GENERIC_READ)
    }
    fn open(path: &Path, access: u32) -> Result<Self> {
        let mut tries = 0;
        loop {
            let opened = OpenOptions::new()
                .access_mode(access)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT) // Never the far end of a link.
                .open(path);
            match opened {
                Ok(file) => {
                    let link = file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
                    ensure(!link, || format!("{} is a link or an online-only file. Castling only moves real files.", path.display()))?;
                    return Ok(Self(file));
                }
                // Virus scanners and thumbnailers hold new files for a moment.
                Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) && tries < 20 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
    /// Deletes exactly the file being held. Callers must already have a verified copy of it.
    pub fn remove(self) -> io::Result<()> {
        let meta = self.0.metadata()?;
        if meta.file_attributes() & FILE_ATTRIBUTE_READONLY != 0 {
            let mut permissions = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)] // Windows: just clears the attribute.
            permissions.set_readonly(false);
            self.0.set_permissions(permissions)?;
        }
        let gone = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: the handle is open for deletion, and the structure outlives the call.
        let done = unsafe {
            SetFileInformationByHandle(
                self.0.as_raw_handle(),
                FileDispositionInfo,
                std::ptr::from_ref(&gone).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        };
        if done == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }
}

/// Removes folders that are already empty, deepest first.
pub fn prune(root: &Path) -> Result<()> {
    if !root.try_exists()? {
        return Ok(());
    }
    no_link(root)?;
    for child in fs::read_dir(root)? {
        let child = child?;
        if child.file_type()?.is_dir() {
            prune(&child.path())?;
        }
    }
    if fs::read_dir(root)?.next().is_none() {
        fs::remove_dir(root)?;
    }
    Ok(())
}

/// Saves JSON so that a crash leaves either the old file or the new one, never half of each.
pub fn save<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("new");
    let mut file = File::create(&temporary)?;
    let mut writer = io::BufWriter::new(&mut file);
    serde_json::to_writer(&mut writer, value)?;
    writer.flush()?;
    drop(writer);
    file.sync_all()?;
    drop(file);
    let (from, to) = (wide(temporary.as_os_str()), wide(path.as_os_str()));
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_file_can_be_read_but_not_changed_until_it_is_gone() {
        let dir = std::env::temp_dir().join(format!("castling-held-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("save.dat");
        fs::write(&path, b"progress").unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
        for open in [Held::copy as fn(&Path) -> Result<Held>, Held::original] {
            let held = open(&path).unwrap();
            assert_eq!(fs::read(&path).unwrap(), b"progress");
            assert!(OpenOptions::new().append(true).open(&path).is_err());
            assert!(fs::rename(&path, dir.join("moved")).is_err());
            assert!(fs::remove_file(&path).is_err());
            drop(held);
        }
        Held::original(&path).unwrap().remove().unwrap();
        assert!(!path.exists());
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn a_file_open_for_writing_elsewhere_cannot_be_held() {
        let path = std::env::temp_dir().join(format!("castling-writer-{}", std::process::id()));
        let writer = File::create(&path).unwrap();
        assert!(Held::original(&path).is_err());
        drop(writer);
        drop(Held::original(&path).unwrap());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn phones_are_told_apart_by_their_usb_maker() {
        assert_eq!(maker(r"USB\VID_04E8&PID_6860&MS_COMP_MTP&SAMSUNG_ANDROID\6&1"), Some(Maker::Samsung));
        assert_eq!(maker(r"usb\vid_05ac&pid_12a8&mi_00\6&2"), Some(Maker::Apple));
        assert_eq!(maker(r"USB\VID_18D1&PID_4EE1\3"), Some(Maker::Android));
        assert_eq!(maker(r"SWD\WPDBUSENUM\{1}#0000"), None, "a USB drive");
        assert_eq!(maker(""), None);
        plugged_phone();
    }

    #[test]
    fn important_folders_are_refused() {
        let windows = std::env::var("SystemRoot").unwrap();
        let home = std::env::var("USERPROFILE").unwrap();
        for bad in [r"C:\", &windows, &format!(r"{windows}\System32"), &home, r"C:\Users", r"\\server\share\x", "relative"] {
            assert!(check_root(Path::new(bad)).is_err(), "accepted {bad}");
        }
        assert!(check_root(Path::new(r"C:\Games\Something")).is_ok());
        assert!(check_root(&Path::new(&home).join("Castling test folder")).is_ok());
    }

    #[test]
    fn volumes_are_drive_roots() {
        assert_eq!(volume(Path::new(r"D:\Games\X")), Path::new(r"D:\"));
    }
}
