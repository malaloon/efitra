//! Where Efitra keeps everything: the database, its key file, the models
//! and the logs, in one data folder.
//!
//! By default the system's place for app data (%APPDATA%\efitra on
//! Windows). The Windows installer, on a fresh install, points it at a
//! `data` folder inside the install folder instead (windows/hooks.nsh), so
//! picking a disk for Efitra also picks it for the models; an update only
//! replaces the app's own files there, and uninstalling leaves `data` unless
//! the user asks to delete it. The user can put it elsewhere (first-run
//! screen, Settings > Your data > Move): Efitra then uses an `Efitra data`
//! folder inside the one picked. Either way its path is in `location.txt`
//! in the default folder, the one place Efitra can always find.
//!
//! `location.txt` is UTF-16 (little-endian, no byte order mark, no newline):
//! the uninstaller (windows/hooks.nsh) reads it as is, and UTF-16 keeps any
//! path intact. It only removes a folder with one of Efitra's names
//! (`OWN_NAMES`) and Efitra's marker file in it (`MARKER`).
//!
//! Moving copies everything, checks the copy, switches over, and leaves the
//! old copy to be removed at the next launch (before anything has a file
//! open there; Windows won't delete open files).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The folder Efitra makes inside the one picked. Not plain "Efitra": that
/// is the install folder's name, and data next to the app must not clash.
pub const FOLDER_NAME: &str = "Efitra data";
/// Names of data folders Efitra made, and may remove after a move: today's,
/// the installer's `data`, and `Efitra` from builds before 2026-11-23.
const OWN_NAMES: [&str; 3] = [FOLDER_NAME, "data", "Efitra"];

/// Put in each data folder Efitra makes (here and by the installer). A
/// folder is only ever removed with this file in it, so a folder of the
/// user's that happens to be called `data` is never taken for Efitra's.
pub const MARKER: &str = "efitra-data.txt";
const MARKER_TEXT: &str = "This folder holds Efitra's data. Efitra and its uninstaller only remove a data folder with this file in it.\r\n";

fn has_own_name(dir: &Path) -> bool {
    dir.file_name().is_some_and(|n| OWN_NAMES.iter().any(|o| n.eq_ignore_ascii_case(o)))
}

fn is_own(dir: &Path) -> bool {
    has_own_name(dir) && dir.join(MARKER).is_file()
}

fn write_marker(dir: &Path) -> std::io::Result<()> {
    std::fs::write(dir.join(MARKER), MARKER_TEXT)
}
const POINTER: &str = "location.txt";
/// The old folder, still to be removed after a move.
const LEFTOVER: &str = "old_location.txt";

/// Where the files that come with the app are (llama.cpp, PDFium, the OCR
/// models, the licences file, and on Windows what the installer downloads):
/// the folder of efitra.exe on Windows (and Linux), `Contents/Resources`
/// of the app bundle on macOS, as Tauri's own resource folder.
pub fn install_dir() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    if cfg!(target_os = "macos") {
        // Efitra.app/Contents/MacOS/efitra -> Efitra.app/Contents/Resources
        return Some(exe_dir.parent()?.join("Resources"));
    }
    Some(exe_dir)
}

/// The system's place for Efitra's data, always where `location.txt` is.
pub fn home() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(h) = TEST_HOME.lock().unwrap().clone() {
        return Some(h);
    }
    dirs_next::data_dir().map(|d| d.join("efitra"))
}

#[cfg(test)]
static TEST_HOME: Mutex<Option<PathBuf>> = Mutex::new(None);

static CACHE: Mutex<Option<Option<PathBuf>>> = Mutex::new(None);

/// The data folder in use.
pub fn data_dir() -> Option<PathBuf> {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.is_none() {
        *cache = Some(read_path(&home()?.join(POINTER)).or_else(default_dir));
    }
    let dir = cache.clone().flatten();
    // macOS never runs the Windows installer, so a data folder made here
    // would lack the marker that "open an existing data folder" looks for.
    // Looked at once per folder, not at every call.
    #[cfg(target_os = "macos")]
    if let Some(d) = &dir {
        let mut checked = MARK_CHECKED.lock().unwrap_or_else(|e| e.into_inner());
        if checked.as_ref() != Some(d) && d.is_dir() {
            mark_if_only_ours(d);
            *checked = Some(d.clone());
        }
    }
    dir
}

/// The data folder `data_dir` last looked at for the marker (macOS).
#[cfg(target_os = "macos")]
static MARK_CHECKED: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Writes the marker into `dir` if everything in it is Efitra's (Finder's
/// own `.DS_Store` aside). A folder that also holds the user's own files
/// (opened as an existing data folder on macOS, where the database alone
/// identifies one) never gets it, so a later move can't remove that folder
/// whole.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn mark_if_only_ours(dir: &Path) {
    if !dir.is_dir() || dir.join(MARKER).is_file() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    if entries.flatten().all(|e| e.file_name() == ".DS_Store" || is_own_entry(&e.path())) {
        let _ = write_marker(dir);
    }
}

/// The data folder when `location.txt` doesn't name one (the Windows
/// installer always writes it): the local application data folder, not the
/// roaming one, where a domain PC would copy gigabytes of models to a
/// server at every logoff. A data folder already in the roaming place
/// (older development builds) stays where it is.
fn default_dir() -> Option<PathBuf> {
    let home = home()?;
    if cfg!(test) || home.join("efitra.db").is_file() {
        return Some(home);
    }
    dirs_next::data_local_dir().map(|d| d.join("efitra")).or(Some(home))
}

/// Efitra's own entries in a data folder: the database and its key (with
/// their temporary copies), the models and logs folders, and the marker.
fn is_own_entry(path: &Path) -> bool {
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { return false };
    if path.is_dir() {
        name == "models" || name == "logs"
    } else {
        name.starts_with("efitra.") || name == MARKER
    }
}

/// Whether the user moved the data folder away from the default.
pub fn is_moved() -> bool {
    home().is_some_and(|h| h.join(POINTER).is_file())
}

fn read_path(file: &Path) -> Option<PathBuf> {
    let bytes = std::fs::read(file).ok()?;
    let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let text = String::from_utf16(units.strip_prefix(&[0xFEFF]).unwrap_or(&units)).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.into())
}

fn write_path(file: &Path, path: &Path) -> std::io::Result<()> {
    let bytes: Vec<u8> = path.to_string_lossy().encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, file)
}

/// The folder a move to `parent` would use.
pub fn target_for(parent: &Path) -> PathBuf {
    if parent.file_name().is_some_and(|n| n.eq_ignore_ascii_case(FOLDER_NAME)) {
        parent.to_path_buf()
    } else {
        parent.join(FOLDER_NAME)
    }
}

/// Every file of the data folder, except the files that say where it is.
fn files(dir: &Path) -> Vec<PathBuf> {
    let home = home();
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            if Some(d.as_path()) == home.as_deref()
                && p.file_name().is_some_and(|n| n == POINTER || n == LEFTOVER || n == "location.tmp")
            {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out
}

/// Size of everything in the data folder.
pub fn size() -> u64 {
    data_dir().map(|d| files(&d).iter().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum()).unwrap_or(0)
}

/// Why a move to `target` can't be done, if it can't.
pub fn check(target: &Path) -> Result<(), String> {
    let current = data_dir().ok_or("Efitra couldn't find its data folder.")?;
    let same = |a: &Path, b: &Path| a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase();
    // By whole folders: "D:\Efitra data2" isn't inside "D:\Efitra data".
    let inside = |a: &Path, b: &Path| {
        let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
        lower(a).starts_with(lower(b))
    };
    if same(target, &current) {
        return Err("Your data is already in this folder.".to_string());
    }
    if inside(target, &current) || inside(&current, target) {
        return Err("Pick a folder outside the current data folder.".to_string());
    }
    if std::fs::read_dir(target).is_ok_and(|mut d| d.next().is_some()) {
        return Err(format!("{} already has files in it. Pick another folder.", target.display()));
    }
    let needed = size() + (1 << 30);
    if let Some(free) = super::models::free_space(target) {
        if free < needed {
            let gb = |b: u64| format!("{:.1} GB", b as f64 / (1u64 << 30) as f64);
            return Err(format!("Not enough free space there: Efitra needs {} and the disk has {} free.", gb(needed), gb(free)));
        }
    }
    Ok(())
}

/// Copies the data folder to `target`, checks the copy and switches to it.
/// The old copy is removed at the next launch. Everything must be closed
/// (database, model servers). On failure the copy is removed and nothing
/// changes. `progress(done, total)` in bytes.
pub fn move_to(target: &Path, mut progress: impl FnMut(u64, u64)) -> Result<(), String> {
    use std::io::{Read, Write};
    check(target)?;
    let current = data_dir().ok_or("Efitra couldn't find its data folder.")?;
    let home = home().ok_or("Efitra couldn't find its data folder.")?;
    let list = files(&current);
    let total: u64 = list.iter().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum();
    let created = !target.exists();
    let mut copy = || -> Result<(), String> {
        let mut done = 0u64;
        let mut buf = vec![0u8; 8 << 20];
        for src in &list {
            let rel = src.strip_prefix(&current).map_err(|e| e.to_string())?;
            let dst = target.join(rel);
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut from = std::fs::File::open(src).map_err(|e| format!("Couldn't read {}: {e}", src.display()))?;
            let mut to = std::fs::File::create(&dst).map_err(|e| format!("Couldn't write {}: {e}", dst.display()))?;
            loop {
                let n = from.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                to.write_all(&buf[..n]).map_err(|e| format!("Couldn't write {}: {e}", dst.display()))?;
                done += n as u64;
                progress(done, total);
            }
            to.sync_all().map_err(|e| e.to_string())?;
            let (a, b) = (src.metadata().map(|m| m.len()), dst.metadata().map(|m| m.len()));
            if a.ok() != b.ok() {
                return Err(format!("The copy of {} doesn't match.", rel.display()));
            }
        }
        write_marker(target).map_err(|e| format!("Couldn't write {}: {e}", target.join(MARKER).display()))?;
        std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
        write_path(&home.join(LEFTOVER), &current).map_err(|e| e.to_string())?;
        write_path(&home.join(POINTER), target).map_err(|e| format!("Couldn't save the new location: {e}"))
    };
    if let Err(e) = copy() {
        let _ = std::fs::remove_file(home.join(LEFTOVER));
        if created {
            let _ = std::fs::remove_dir_all(target);
        } else {
            // It was empty: take out what was copied.
            for f in files(target) {
                let _ = std::fs::remove_file(f);
            }
        }
        return Err(e);
    }
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(())
}

/// What `check_existing` answers for a folder without Efitra's data in it,
/// for the window to say in the user's language.
pub const NOT_EFITRA_DATA: &str = "not_efitra_data";
/// The folder picked is the one in use already.
pub const ALREADY_IN_USE: &str = "already_in_use";

/// Whether `dir` is an Efitra data folder that can be used instead of this
/// one (a backup, or the folder from before a new PC or a reinstall of
/// Windows): it has Efitra's marker file and a database.
pub fn check_existing(dir: &Path) -> Result<(), String> {
    let same = |a: &Path, b: &Path| a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase();
    if data_dir().is_some_and(|d| same(&d, dir)) {
        return Err(ALREADY_IN_USE.to_string());
    }
    // On macOS a data folder copied by hand (a backup) has the database but
    // not the marker, which only the Windows installer or an in-app move
    // writes; the database alone identifies it there.
    #[cfg(target_os = "macos")]
    let is_data = dir.join("efitra.db").is_file();
    #[cfg(not(target_os = "macos"))]
    let is_data = dir.join(MARKER).is_file() && dir.join("efitra.db").is_file();
    if !is_data {
        return Err(NOT_EFITRA_DATA.to_string());
    }
    Ok(())
}

/// From the next launch, uses the data in `dir`: only `location.txt`
/// changes. Nothing is copied or deleted; the current folder stays as it
/// is. An App lock on that data asks for its password as usual.
pub fn use_existing(dir: &Path) -> Result<(), String> {
    check_existing(dir)?;
    let home = home().ok_or("Efitra couldn't find its data folder.")?;
    std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    // Not a move: nothing of the folder in use now is removed later.
    let _ = std::fs::remove_file(home.join(LEFTOVER));
    write_path(&home.join(POINTER), dir).map_err(|e| format!("Couldn't save the new location: {e}"))?;
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(())
}

/// At launch, before anything opens a file: removes the old copy a move
/// left behind. In the default folder, only Efitra's files (the location
/// file stays); elsewhere, only a folder with one of Efitra's names and
/// its marker file.
pub fn finish_move() {
    let Some(home) = home() else { return };
    let marker = home.join(LEFTOVER);
    let Some(old) = read_path(&marker) else { return };
    if data_dir().is_some_and(|d| d == old) {
        let _ = std::fs::remove_file(&marker);
        return;
    }
    let ok = if old == home {
        // The folder that also holds location.txt: only Efitra's own
        // entries go, so anything else put there is kept.
        let mut ok = true;
        for e in std::fs::read_dir(&home).into_iter().flatten().flatten() {
            let path = e.path();
            if !is_own_entry(&path) {
                continue;
            }
            let removed = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
            ok &= removed.is_ok() || !path.exists();
        }
        ok
    } else if is_own(&old) {
        std::fs::remove_dir_all(&old).is_ok() || !old.exists()
    } else {
        true // not ours to remove
    };
    if ok {
        let _ = std::fs::remove_file(&marker);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_file_round_trip() {
        let dir = std::env::temp_dir().join(format!("efitra-loc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("location.txt");
        let path = Path::new("D:\\Données\\Efitra");
        write_path(&file, path).unwrap();
        assert_eq!(read_path(&file).as_deref(), Some(path));
        // No byte order mark, no newline: the uninstaller reads it as is.
        let bytes = std::fs::read(&file).unwrap();
        assert_eq!(&bytes[..2], &[b'D', 0]);
        assert_eq!(bytes.len(), path.to_string_lossy().encode_utf16().count() * 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Moves a pretend data folder out of the default place, then on to a
    /// second place, as Settings > Your data > Move does.
    #[test]
    fn moves_and_cleans_up() {
        let root = std::env::temp_dir().join(format!("efitra-move-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        std::fs::create_dir_all(home.join("models").join("pii-tracer")).unwrap();
        std::fs::write(home.join("efitra.db"), vec![7u8; 3_000_000]).unwrap();
        std::fs::write(home.join("efitra.key"), b"key").unwrap();
        std::fs::write(home.join("models").join("pii-tracer").join("tokenizer.json"), b"{}").unwrap();
        *TEST_HOME.lock().unwrap() = Some(home.clone());
        *CACHE.lock().unwrap() = None;

        // Not into itself, not into a folder with files.
        assert!(check(&home.join("models").join("Efitra")).is_err());
        let busy = root.join("busy");
        std::fs::create_dir_all(&busy).unwrap();
        std::fs::write(busy.join("x"), b"x").unwrap();
        assert!(check(&busy).is_err());

        let first = target_for(&root.join("d"));
        let mut last = (0, 0);
        move_to(&first, |d, t| last = (d, t)).unwrap();
        assert_eq!(last.0, last.1);
        assert_eq!(data_dir().unwrap(), first);
        assert_eq!(std::fs::read(first.join("efitra.key")).unwrap(), b"key");
        assert!(first.join("models").join("pii-tracer").join("tokenizer.json").is_file());
        assert!(!first.join(POINTER).exists());
        // The old copy goes at the next launch; the location file stays.
        assert!(home.join("efitra.db").is_file());
        // Something of the user's put in the default folder meanwhile.
        std::fs::write(home.join("notes.txt"), b"mine").unwrap();
        finish_move();
        assert!(!home.join("efitra.db").exists() && !home.join("models").exists());
        assert!(home.join("notes.txt").is_file(), "only Efitra's own files are removed");
        assert!(home.join(POINTER).is_file() && !home.join(LEFTOVER).exists());

        // On to a second place: the first "Efitra" folder is removed.
        let second = target_for(&root.join("e"));
        move_to(&second, |_, _| {}).unwrap();
        *CACHE.lock().unwrap() = None;
        assert_eq!(data_dir().unwrap(), second);
        finish_move();
        assert!(!first.exists() && second.join("efitra.db").is_file());
        assert!(second.join(MARKER).is_file());

        // A folder of the user's called "data", without the marker, stays.
        let theirs = root.join("data");
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::write(theirs.join("photo.jpg"), b"x").unwrap();
        write_path(&home.join(LEFTOVER), &theirs).unwrap();
        finish_move();
        assert!(theirs.join("photo.jpg").is_file());

        // Back to a folder from a backup: checked, then only pointed at.
        assert_eq!(check_existing(&second).unwrap_err(), ALREADY_IN_USE);
        assert_eq!(check_existing(&busy).unwrap_err(), NOT_EFITRA_DATA);
        let backup = root.join("backup");
        std::fs::create_dir_all(&backup).unwrap();
        std::fs::write(backup.join("efitra.db"), b"db").unwrap();
        assert_eq!(check_existing(&backup).unwrap_err(), NOT_EFITRA_DATA, "no marker: not taken for Efitra's");
        write_marker(&backup).unwrap();
        use_existing(&backup).unwrap();
        assert_eq!(data_dir().unwrap(), backup);
        assert!(second.join("efitra.db").is_file(), "the folder used before is left as it was");
        *TEST_HOME.lock().unwrap() = None;
        *CACHE.lock().unwrap() = None;
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The macOS marker goes only into a folder of Efitra's own files, so a
    /// folder of the user's opened as existing data is never removed whole.
    #[test]
    fn marker_only_in_folders_of_our_own() {
        let root = std::env::temp_dir().join(format!("efitra-mark-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let ours = root.join("data");
        std::fs::create_dir_all(ours.join("models")).unwrap();
        std::fs::write(ours.join("efitra.db"), b"db").unwrap();
        std::fs::write(ours.join("efitra.key"), b"key").unwrap();
        // Left by Finder when the folder was opened there: not the user's.
        std::fs::write(ours.join(".DS_Store"), b"x").unwrap();
        mark_if_only_ours(&ours);
        assert!(is_own(&ours));

        let mixed = root.join("Efitra");
        std::fs::create_dir_all(&mixed).unwrap();
        std::fs::write(mixed.join("efitra.db"), b"db").unwrap();
        std::fs::write(mixed.join("taxes.pdf"), b"mine").unwrap();
        mark_if_only_ours(&mixed);
        assert!(!is_own(&mixed), "a folder with the user's files gets no marker");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn target_folder() {
        assert_eq!(target_for(Path::new("D:\\")), Path::new("D:\\Efitra data"));
        assert_eq!(target_for(Path::new("D:\\efitra data")), Path::new("D:\\efitra data"));
        // The install folder: data goes next to the app, not into it.
        assert_eq!(target_for(Path::new("D:\\Programs")), Path::new("D:\\Programs\\Efitra data"));
        assert!(has_own_name(Path::new("D:\\Programs\\Efitra\\data")) && has_own_name(Path::new("D:\\Old\\Efitra")));
        assert!(!has_own_name(Path::new("D:\\Programs")));
    }
}
