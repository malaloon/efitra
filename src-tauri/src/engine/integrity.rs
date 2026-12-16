//! Efitra checks its own program files before running them. The installer
//! puts them in a folder the user can write to (a per-user install), so a
//! program running as the user could swap `llama-server.exe` or one of its
//! DLLs for its own and run inside Efitra. The SHA-256 of each file was
//! recorded when the installer was built (build.rs); a file that differs,
//! is missing, or a program file that wasn't shipped stops Efitra from
//! using that folder. PII-Tracer is checked the same way before each use
//! (models.rs), and downloaded models once per session (`check_model`).

use std::path::Path;
use std::sync::{Mutex, OnceLock};

include!(concat!(env!("OUT_DIR"), "/bundled_hashes.rs"));

/// What Efitra says when its own files were changed.
fn changed(file: &str) -> String {
    format!("Efitra's own files have changed since it was installed ({file}), so it won't run them. Reinstall Efitra to repair them.")
}

pub fn sha256_hex(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut hasher = Sha256::new();
    let mut file = std::fs::File::open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect());
        }
        hasher.update(&buf[..n]);
    }
}

/// Every file of `expected` is in `dir` as shipped, and `dir` holds no
/// other program file (a DLL placed there would be loaded too).
pub fn check_folder(dir: &Path, expected: &[(&str, &str)]) -> Result<(), String> {
    for (file, digest) in expected {
        match sha256_hex(&dir.join(file)) {
            Ok(d) if d == *digest => {}
            _ => return Err(changed(file)),
        }
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return Ok(()) };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let program = [".dll", ".exe", ".so", ".dylib"].iter().any(|ext| name.to_lowercase().ends_with(ext));
        if program && !expected.iter().any(|(f, _)| f.eq_ignore_ascii_case(&name)) {
            return Err(changed(&name));
        }
    }
    Ok(())
}

/// The app's own folder called `name` (next to efitra.exe, or in the Mac
/// app bundle), if that's where `dir` is: only the installed folders are
/// checked, not one set for development.
fn installed(dir: &Path, name: &str) -> bool {
    super::location::install_dir().is_some_and(|d| d.join(name) == dir)
}

/// The llama.cpp folder, checked once per launch.
pub fn check_llama(dir: &Path) -> Result<(), String> {
    static RESULT: OnceLock<Result<(), String>> = OnceLock::new();
    if LLAMA.is_empty() || !installed(dir, "llama") {
        return Ok(());
    }
    RESULT.get_or_init(|| check_folder(dir, LLAMA)).clone()
}

/// The PDF library's folder, before it's loaded.
pub fn check_pdfium(dir: &Path) -> Result<(), String> {
    if PDFIUM.is_empty() || !installed(dir, "pdfium") {
        return Ok(());
    }
    check_folder(dir, PDFIUM)
}

/// A downloaded model file, against the SHA-256 it was pinned with: once
/// per session, after the model has started (hashing gigabytes takes
/// seconds, and the answer can't wait for it). True if it matches, or
/// was already checked, or has no pinned digest.
pub fn check_model(path: &Path, sha256: &str) -> bool {
    static CHECKED: OnceLock<Mutex<Vec<std::path::PathBuf>>> = OnceLock::new();
    let checked = CHECKED.get_or_init(Default::default);
    if sha256.is_empty() || checked.lock().unwrap().iter().any(|p| p == path) {
        return true;
    }
    match sha256_hex(path) {
        Ok(digest) if digest != sha256 => false,
        // Matches, or couldn't be read (the server reports that itself).
        _ => {
            checked.lock().unwrap().push(path.to_path_buf());
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_or_added_program_file_is_refused() {
        let dir = std::env::temp_dir().join(format!("efitra-integrity-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ggml.dll"), b"shipped").unwrap();
        std::fs::write(dir.join("notes.txt"), b"not a program").unwrap();
        let digest = sha256_hex(&dir.join("ggml.dll")).unwrap();
        let expected = [("ggml.dll", digest.as_str())];
        assert!(check_folder(&dir, &expected).is_ok());
        // A DLL nobody shipped, placed next to the others.
        std::fs::write(dir.join("version.dll"), b"planted").unwrap();
        assert!(check_folder(&dir, &expected).unwrap_err().contains("version.dll"));
        std::fs::remove_file(dir.join("version.dll")).unwrap();
        // A shipped file swapped.
        std::fs::write(dir.join("ggml.dll"), b"swapped").unwrap();
        assert!(check_folder(&dir, &expected).unwrap_err().contains("ggml.dll"));
        // Missing.
        std::fs::remove_file(dir.join("ggml.dll")).unwrap();
        assert!(check_folder(&dir, &expected).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_model_that_differs_from_its_digest_fails() {
        let path = std::env::temp_dir().join(format!("efitra-model-{}.gguf", uuid::Uuid::new_v4()));
        std::fs::write(&path, b"weights").unwrap();
        let right = sha256_hex(&path).unwrap();
        assert!(!check_model(&path, &"0".repeat(64)));
        assert!(check_model(&path, &right));
        let _ = std::fs::remove_file(&path);
    }
}
