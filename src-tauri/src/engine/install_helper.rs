//! Run by the Windows installer (windows/hooks.nsh) once Efitra's files are
//! copied: downloads the two models every user needs, whatever chat model
//! they pick, next to efitra.exe:
//! - document search (Qwen3 Embedding 0.6B) into `search\`,
//! - PII-Tracer, Private mode's privacy checker, into `pii-tracer\`.
//!
//! `efitra.exe --install-models <install folder> <progress bar> <status text>`
//! (the last two: window handles of the installer page, 0 when silent).
//! Lines printed go to the installer's details box. Files already there and
//! matching their SHA-256 are kept (updates download nothing); an unfinished
//! download carries on (the .part file is kept). Exit code 0 = all in.

use super::models;

pub const FLAG: &str = "--install-models";

const MIB: u64 = 1 << 20;

/// The installer page's progress bar and status line.
struct Page {
    bar: isize,
    text: isize,
}

impl Page {
    fn set(&self, done: u64, total: u64, text: &str) {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::UI::Controls::{PBM_SETPOS, PBM_SETRANGE32};
            use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_SETTEXT};
            if self.bar != 0 {
                let bar = self.bar as windows_sys::Win32::Foundation::HWND;
                SendMessageW(bar, PBM_SETRANGE32, 0, 1000);
                SendMessageW(bar, PBM_SETPOS, (done * 1000 / total.max(1)) as usize, 0);
            }
            if self.text != 0 {
                let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
                SendMessageW(self.text as windows_sys::Win32::Foundation::HWND, WM_SETTEXT, 0, wide.as_ptr() as isize);
            }
        }
        #[cfg(not(windows))]
        let _ = (done, total, text, self.bar, self.text);
    }
}

fn say(line: &str) {
    use std::io::Write;
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn time_left(secs: u64) -> String {
    match secs {
        0..=59 => "less than a minute left".into(),
        60..=119 => "about 1 minute left".into(),
        s => format!("about {} minutes left", s / 60),
    }
}

/// Some(exit code) when Efitra was started by the installer for this.
pub fn run_if_asked() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) != Some(FLAG) {
        return None;
    }
    let dir = std::path::PathBuf::from(args.get(2)?);
    let handle = |i: usize| args.get(i).and_then(|a| a.parse::<isize>().ok()).unwrap_or(0);
    let page = Page { bar: handle(3), text: handle(4) };
    Some(match tauri::async_runtime::block_on(install(&dir, &page)) {
        Ok(()) => 0,
        Err(e) => {
            say(&format!("Error: {e}"));
            1
        }
    })
}

/// The files to download, each with where it goes in the install folder.
fn files(dir: &std::path::Path) -> Vec<(std::path::PathBuf, models::ModelSpec)> {
    let mut out = Vec::new();
    let search = models::ModelSpec::from(&models::EMBEDDING);
    out.push((dir.join("search").join(&search.file), search));
    for p in models::PII_TRACER.iter() {
        if let Some(spec) = models::pii_tracer_spec(p.0) {
            out.push((dir.join("pii-tracer").join(&spec.file), spec));
        }
    }
    out
}

async fn install(dir: &std::path::Path, page: &Page) -> Result<(), String> {
    let files = files(dir);
    let total: u64 = files.iter().map(|(_, s)| s.size).sum();
    let total_mb = total / MIB;
    std::fs::create_dir_all(dir).map_err(|e| format!("couldn't create {}: {e}", dir.display()))?;

    page.set(0, total, "Checking Efitra's models...");
    let mut done = 0u64;
    let mut missing = Vec::new();
    for (path, spec) in &files {
        if models::file_matches(path, spec).await {
            say(&format!("Already installed: {}", spec.file));
            done += spec.size;
        } else {
            let _ = std::fs::remove_file(path);
            missing.push((path, spec));
        }
    }
    if missing.is_empty() {
        say("Models already installed: skipped download");
        page.set(total, total, "Efitra's models installed");
        return Ok(());
    }

    // Room for what's left plus 200 MB, checked before anything starts.
    let needed: u64 = missing.iter().map(|(_, s)| s.size).sum::<u64>() + 200 * MIB;
    if let Some(free) = models::free_space(dir) {
        if free < needed {
            return Err(format!(
                "not enough free disk space: Efitra's models need {} MB and the disk has {} MB free",
                needed / MIB,
                free / MIB
            ));
        }
    }

    let started = std::time::Instant::now();
    let mut fetched = 0u64; // this run only, for the time left
    for (path, spec) in missing {
        say(&format!("Downloading: {} ({} MB)", spec.file, (spec.size / MIB).max(1)));
        let before = done;
        // Where this run's download of the file started (past zero when
        // carrying on), for the speed.
        let mut first: Option<u64> = None;
        models::download_to(path, spec, |p| {
            if p.finishing {
                page.set(before + p.completed, total, "Checking Efitra's models...");
                return;
            }
            let from = *first.get_or_insert(p.completed);
            let now = before + p.completed;
            let speed = (fetched + p.completed - from) as f64 / started.elapsed().as_secs_f64().max(1.0);
            let left = if speed > 0.0 { time_left(((total - now) as f64 / speed) as u64) } else { String::new() };
            let text = format!("Downloading Efitra's models: {} MB of {} MB ({left})", now / MIB, total_mb);
            page.set(now, total, &text);
        })
        .await?;
        fetched += spec.size - first.unwrap_or(spec.size);
        done += spec.size;
        say(&format!("Downloaded: {} ({} MB)", spec.file, (spec.size / MIB).max(1)));
    }
    page.set(total, total, "Efitra's models installed");
    Ok(())
}
