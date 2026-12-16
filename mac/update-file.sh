#!/bin/sh
# Packs the built Efitra.app into Efitra.app.tar.gz, the file an installed
# Efitra downloads to update itself. Run after a Mac build, with
# mac/env.sh loaded. The Mac never holds the release signing key: copy the
# .tar.gz to the computer that holds the key and sign it there with
# `pnpm tauri signer sign`. Prints the path of the file it made.
set -eu

APP_DIR="$CARGO_TARGET_DIR/release/bundle/macos"
[ -d "$APP_DIR/Efitra.app" ] || { echo "No Efitra.app in $APP_DIR: build first." >&2; exit 1; }

# COPYFILE_DISABLE: no ._ files for extended attributes inside the archive.
COPYFILE_DISABLE=1 tar -czf "$APP_DIR/Efitra.app.tar.gz" -C "$APP_DIR" Efitra.app
echo "$APP_DIR/Efitra.app.tar.gz"
