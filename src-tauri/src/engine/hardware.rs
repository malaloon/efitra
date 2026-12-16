//! What the Settings > Hardware page shows: the machine's CPU, memory and
//! graphics cards.

use serde::Serialize;

#[derive(Serialize)]
pub struct HardwareInfo {
    pub os: String,
    pub arch: String,
    pub cpu: String,
    pub cores: usize,
    pub total_ram_bytes: u64,
    pub available_ram_bytes: u64,
    /// Graphics card names as the OS reports them. Empty if they couldn't
    /// be read (e.g. Linux without `lspci`).
    pub gpus: Vec<String>,
}

pub fn read() -> HardwareInfo {
    use sysinfo::System;
    let mut sys = System::new();
    sys.refresh_memory();
    sys.refresh_cpu_all();
    let cpu = sys
        .cpus()
        .first()
        .map(|c| c.brand().trim().to_string())
        .unwrap_or_default();
    HardwareInfo {
        os: System::long_os_version().unwrap_or_else(|| std::env::consts::OS.to_string()),
        arch: std::env::consts::ARCH.to_string(),
        cpu,
        cores: System::physical_core_count().unwrap_or_else(|| sys.cpus().len()),
        total_ram_bytes: sys.total_memory(),
        available_ram_bytes: sys.available_memory(),
        gpus: gpu_names(),
    }
}

/// Asks the OS rather than a GPU library (Jan links Vulkan and NVML for
/// this), since the page only needs the names.
fn gpu_names() -> Vec<String> {
    #[cfg(target_os = "windows")]
    let output = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "Get-CimInstance Win32_VideoController | ForEach-Object { $_.Name }",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
    };
    #[cfg(target_os = "macos")]
    let output = std::process::Command::new("system_profiler")
        .arg("SPDisplaysDataType")
        .output();
    #[cfg(target_os = "linux")]
    let output = std::process::Command::new("lspci").output();

    let Ok(output) = output else { return Vec::new() };
    let text = String::from_utf8_lossy(&output.stdout);

    #[cfg(target_os = "windows")]
    let names = text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
    #[cfg(target_os = "macos")]
    let names = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("Chipset Model:"))
        .map(|n| n.trim().to_string())
        .collect();
    #[cfg(target_os = "linux")]
    let names = text
        .lines()
        .filter(|l| l.contains("VGA compatible controller") || l.contains("3D controller"))
        .filter_map(|l| l.splitn(2, ": ").nth(1))
        .map(|n| n.trim().to_string())
        .collect();
    names
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_this_machine() {
        let info = super::read();
        println!("{}", serde_json::to_string_pretty(&info).unwrap());
        assert!(info.total_ram_bytes > 0);
        assert!(!info.cpu.is_empty());
    }
}
