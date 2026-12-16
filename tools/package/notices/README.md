# Licence files for THIRD-PARTY-NOTICES.txt

Used by `tools/package/notices.mjs` (run by `stage.mjs`) for the programs
and models in the installer. Rust crates and JavaScript packages are read
from their own folders at build time, not kept here. Collected 2026-11-18,
unchanged from the source.

| File | From |
|---|---|
| `llama.cpp-LICENSE`, `-httplib`, `-jsonhpp`, `-xxhash` | github.com/ggml-org/llama.cpp tag b11803 (`LICENSE`, `vendor/cpp-httplib/LICENSE`, `licenses/LICENSE-jsonhpp`, `vendor/hash/xxhash/LICENSE`) |
| `llama.cpp-LICENSE-LLVM-OpenMP` | in the llama.cpp b11803 Windows Vulkan release zip |
| `pdfium/*` | bblanchon/pdfium-binaries chromium/7999 win-x64 package (`LICENSE`, `licenses/`) |
| `onnxruntime-LICENSE`, `onnxruntime-ThirdPartyNotices.txt` | PyPI onnxruntime 1.31.0 wheel (cp311 win_amd64, sha256 317608967b03...), same version ort 2.0.0-rc.15 links |
| `DirectML-LICENSE.txt`, `DirectML-ThirdPartyNotices.txt` | NuGet Microsoft.AI.DirectML 1.15.4; its `bin/x64-win/DirectML.dll` is byte-identical to the one we ship (sha256 9c9e6d82...) |
| `SQLCipher-LICENSE` | libsqlite3-sys 0.32.0 crate, `sqlcipher/LICENSE` |
| `OpenSSL-LICENSE.txt` | openssl-src 300.6.1+3.6.3 crate, `openssl/LICENSE.txt` |
| `PaddleOCR-LICENSE` | github.com/PaddlePaddle/PaddleOCR main |
| `RapidOCR-LICENSE` | github.com/RapidAI/RapidOCR main |
| `PII-Tracer-LICENSE` | as published on huggingface.co/malaloon/PII-Tracer-ONNX-Q8 |
| `presidio-LICENSE` | github.com/microsoft/presidio main |
| `Inter-LICENSE.txt` | same as `public/fonts/Inter-LICENSE.txt` |
| `standard-MIT.txt`, `standard-BSD-3-Clause.txt`, `standard-MPL-2.0.txt` | github.com/spdx/license-list-data `text/` |
| `standard-Apache-2.0.txt` | apache.org/licenses/LICENSE-2.0.txt |

When upgrading one of the bundled parts, replace its licence file here from
the new release.
