#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // DLLs are looked for only in Efitra's folder and Windows' own, never in
    // the current folder or the folders on PATH, where another program
    // could have placed one with the name of a DLL Efitra loads.
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS};
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
    }
    // Started by the Windows installer to download Efitra's two fixed models.
    if let Some(code) = efitra_lib::install_helper() {
        std::process::exit(code);
    }
    efitra_lib::run()
}
