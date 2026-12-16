fn main() {
    // Windows: SQLCipher's OpenSSL is built without its debug symbols file
    // (ossl_static.pdb), and the linker warns once per OpenSSL object
    // (LNK4099, hundreds of lines). Harmless: only debugging inside OpenSSL
    // would need them. Other linker warnings still show.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg=/ignore:4099");
    }
    bundled_hashes();
    tauri_build::build()
}

/// The SHA-256 of every program file staged in `bundled/llama` and
/// `bundled/pdfium` (see tools/package/stage.mjs), compiled into Efitra so
/// the installed app can check its own files before running them (see
/// engine/integrity.rs). Empty lists when nothing is staged (a development
/// build): nothing is checked then.
fn bundled_hashes() {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    let mut out = String::new();
    for (name, dir) in [("LLAMA", "bundled/llama"), ("PDFIUM", "bundled/pdfium")] {
        println!("cargo:rerun-if-changed={dir}");
        let mut files: Vec<(String, String)> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Ok(bytes) = std::fs::read(&path) else { continue };
                let digest: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
                files.push((entry.file_name().to_string_lossy().into_owned(), digest));
            }
        }
        files.sort();
        let _ = writeln!(out, "pub const {name}: &[(&str, &str)] = &[");
        for (file, digest) in files {
            let _ = writeln!(out, "    ({file:?}, {digest:?}),");
        }
        let _ = writeln!(out, "];");
    }
    let path = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("bundled_hashes.rs");
    std::fs::write(path, out).unwrap();
}
