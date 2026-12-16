# Mac build settings. Load before building:  source mac/env.sh
#
# On the PC these come from src-tauri/.cargo/config.toml (D: paths, not in
# git). The Mac sets them here instead; environment variables would win
# over that file anyway (Cargo's [env] never replaces one already set).

# Build folder: ~/efitra-build unless you set EFITRA_BUILD before sourcing
# this file.
export EFITRA_BUILD="${EFITRA_BUILD:-$HOME/efitra-build}"

# Build output and the ONNX Runtime download, out of the repo.
export CARGO_TARGET_DIR="$EFITRA_BUILD/cargo-target"
export ORT_CACHE_DIR="$EFITRA_BUILD/ort-cache"

# SQLCipher builds OpenSSL from source: macOS's own Perl does it.
export OPENSSL_SRC_PERL="/usr/bin/perl"

# The files the app carries (see tools/package/stage.mjs), checked against
# the "macos" list in tools/package/bundle-files.json.
export EFITRA_STAGE_LLAMA="$EFITRA_BUILD/llama/llama-b11803"
export EFITRA_STAGE_PDFIUM="$EFITRA_BUILD/pdfium/lib"
export EFITRA_STAGE_OCR="$EFITRA_BUILD/ocr"

# Development runs (pnpm tauri dev) use the same files.
export EFITRA_DEV_LLAMA_DIR="$EFITRA_STAGE_LLAMA"
export EFITRA_DEV_PDFIUM_DIR="$EFITRA_STAGE_PDFIUM"
export EFITRA_DEV_MODELS_DIR="$EFITRA_BUILD/models"
