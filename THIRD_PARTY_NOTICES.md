# Third-Party Notices

`notchi-win` as a whole is licensed under the **GNU General Public License v3.0 only (`GPL-3.0-only`)**. See [`LICENSE`](LICENSE) for the full license text.

This document provides copyright notices, license attributions, and third-party notices required when building, modifying, or redistributing `notchi-win` (including binary distributions alongside `notchi-win.exe` and `notchi-hook.exe`).

---

## 1. Upstream Projects & Design Attribution

### `sk-ruban/notchi` — `GPL-3.0-only`
- **Repository:** https://github.com/sk-ruban/notchi
- **License:** `GPL-3.0-only` (added in commit `4069473fdcb7a8fc5eff48dfba71d8f2df6a4e8d`, `2026-04-06T10:07:59Z`)
- **Use in `notchi-win`:** Concept, notch coding-agent companion UX, session/activity/usage semantics, and lifecycle hook workflow inspiration.
- **Assets note:** `notchi-win` uses 100% original clean-room 4-bpp embedded mascot sprites (`OrbitBot` and `TermMech`). No macOS PNGs or image assets from `sk-ruban/notchi` are copied into this repository.

### `toolbykien/NotchNeik` — `MIT`
- **Repository:** https://github.com/toolbykien/NotchNeik
- **Reference Commit:** `3a256b6804c68b80158672b139ea84d2dd0d8fb0` (`2026-12-30T16:39:32Z`)
- **Use in `notchi-win`:** Architectural inspiration for Windows YouTube/SMTC synchronized lyrics, `16:9` MV vs `1:1` album art classification (`VIDEO_ART_RATIO`), title normalization heuristics, and smooth notch spring choreography.

```text
MIT License

Copyright (c) 2026 NotchNeik contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### `AptatoX/notchi-for-windows` — Reference Note (`MIT` header timestamp caveat)
- **Repository:** https://github.com/AptatoX/notchi-for-windows
- **Observed Metadata:** Created `2026-03-22T14:47:06Z`, pushed `2026-03-22T15:37:47Z` with an `MIT` license file (`Copyright (c) 2026 sk-ruban`).
- **Compliance Note:** That push occurred **15 days before** `sk-ruban/notchi` added `GPL-3.0-only` in commit `4069473fdcb7a8fc5eff48dfba71d8f2df6a4e8d` (`2026-04-06T10:07:59Z`). `notchi-win` **does not rely** on that MIT header to relicense any `notchi`-derived design and ships strictly under **`GPL-3.0-only`**. The upstream MIT notice is reproduced here solely for completeness and reference transparency:

```text
MIT License

Copyright (c) 2026 sk-ruban

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 2. Fonts & Operating System Runtime Components

- **DirectWrite System Fonts (No Bundled `.ttf` Files):**
  `notchi-win` renders text exclusively through Windows DirectWrite using OS-installed system font families (`Segoe UI Variable Text` → `Segoe UI`, and `Cascadia Mono` → `Consolas`). **No Microsoft `.ttf` font files** are bundled, copied, or redistributed.
- **`BeVietnamPro` Font Not Bundled:**
  `BeVietnamPro` is intentionally **not** bundled in v1 (avoiding upstream redistribution without verbatim `OFL.txt`).
- **Windows Inbox SQLite (`winsqlite3.dll`):**
  OpenCode session/cost history is read via runtime `LoadLibraryExW("winsqlite3.dll", ..., LOAD_LIBRARY_SEARCH_SYSTEM32)` from the host OS. SQLite C sources and `sqlite3.dll` are **not** bundled.
- **Original Clean-Room Pixel Assets:**
  `OrbitBot` (Antigravity) and `TermMech` (OpenCode) 4-bpp sprite frames (`crates/notchi-ui/src/sprites/`) are original assets authored for `notchi-win` under `GPL-3.0-only`.

---

## 3. Direct & Key Rust Dependencies (`Cargo.lock`)

Versions below match the locked dependency graph in `Cargo.lock` (all transitive dependencies use permissive SPDX licenses compatible with `GPL-3.0-only`). `notchi-hook.exe` has **zero runtime Cargo dependencies** (`std` only; `embed-resource` is build-time only).

| Crate | Locked Version | SPDX License | Repository |
|---|---|---|---|
| `ureq` | `3.6.1` | `MIT OR Apache-2.0` | https://github.com/algesten/ureq |
| `rustls` | `0.23.49` | `Apache-2.0 OR ISC OR MIT` | https://github.com/rustls/rustls |
| `rustls-webpki` | `0.103.17` | `ISC` | https://github.com/rustls/webpki |
| `ring` | `0.17.14` | `Apache-2.0 AND ISC` | https://github.com/briansmith/ring |
| `webpki-roots` | `1.0.12` | `CDLA-Permissive-2.0` | https://github.com/rustls/webpki-roots |
| `windows` | `0.62.2` | `MIT OR Apache-2.0` | https://github.com/microsoft/windows-rs |
| `windows-core` | `0.62.2` | `MIT OR Apache-2.0` | https://github.com/microsoft/windows-rs |
| `windows-link` | `0.2.1` | `MIT OR Apache-2.0` | https://github.com/microsoft/windows-rs |
| `image` | `0.25.10` | `MIT OR Apache-2.0` | https://github.com/image-rs/image |
| `image-webp` | `0.2.5` | `MIT OR Apache-2.0` | https://github.com/image-rs/image-webp |
| `png` | `0.18.1` | `MIT OR Apache-2.0` | https://github.com/image-rs/image-png |
| `zune-core` | `0.5.6` | `MIT OR Apache-2.0 OR Zlib` | https://github.com/etemesi254/zune-image |
| `zune-jpeg` | `0.5.19` | `MIT OR Apache-2.0 OR Zlib` | https://github.com/etemesi254/zune-image |
| `serde` | `1.0.230` | `MIT OR Apache-2.0` | https://github.com/serde-rs/serde |
| `serde_json` | `1.0.157` | `MIT OR Apache-2.0` | https://github.com/serde-rs/json |
| `sha2` | `0.11.3` | `MIT OR Apache-2.0` | https://github.com/RustCrypto/hashes |
| `percent-encoding` | `2.3.2` | `MIT OR Apache-2.0` | https://github.com/servo/rust-url/ |
| `zeroize` | `1.8.2` | `Apache-2.0 OR MIT` | https://github.com/RustCrypto/utils |
| `getrandom` | `0.2.15` | `MIT OR Apache-2.0` | https://github.com/rust-random/getrandom |
| `thiserror` | `2.0.27` | `MIT OR Apache-2.0` | https://github.com/dtolnay/thiserror |
| `tracing` | `0.1.45` | `MIT` | https://github.com/tokio-rs/tracing |
| `tracing-subscriber` | `0.3.24` | `MIT` | https://github.com/tokio-rs/tracing |
| `embed-resource` *(build-dep)* | `3.0.12` | `MIT` | https://github.com/nabijaczleweli/rust-embed-resource |

**Excluded / Banned Dependencies (Not Linked):**
`openssl-sys`, `aws-lc-sys`, `aws-lc-rs`, `webview2-com`, `tokio`, `rand`, and bundled `rusqlite`.

---

## 4. Cryptography & Root Certificate Notices

### `ring` (`0.17.14`) — ISC, BoringSSL (Apache-2.0 / ISC), and `once_cell`
- New code files in `*ring*` are licensed under the ISC license (`LICENSE-other-bits`):

```text
Copyright 2015-2025 Brian Smith.

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY
SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN ACTION
OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF OR IN
CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.
```

- Code sourced from **BoringSSL** (`LICENSE-BoringSSL`) is licensed under the **Apache License, Version 2.0** (https://www.apache.org/licenses/LICENSE-2.0) or the **ISC** license, as noted at the top of each upstream source file.
- Code sourced from **`once_cell`** (`src/polyfill/once_cell/`) is dual-licensed under **Apache-2.0** or **MIT**.
- Full upstream texts are included in the `ring` `0.17.14` crate archive (`LICENSE`, `LICENSE-other-bits`, `LICENSE-BoringSSL`, `src/polyfill/once_cell/LICENSE-APACHE`, `src/polyfill/once_cell/LICENSE-MIT`).

### `webpki-roots` (`1.0.12`) — `CDLA-Permissive-2.0`
Compiled-in Mozilla CA root certificate data provided under the **Community Data License Agreement – Permissive – Version 2.0**:

```text
# Community Data License Agreement - Permissive - Version 2.0

This is the Community Data License Agreement - Permissive, Version
2.0 (the "agreement"). Data Provider(s) and Data Recipient(s) agree
as follows:

## 1. Provision of the Data

1.1. A Data Recipient may use, modify, and share the Data made
available by Data Provider(s) under this agreement if that Data
Recipient follows the terms of this agreement.

1.2. This agreement does not impose any restriction on a Data
Recipient's use, modification, or sharing of any portions of the
Data that are in the public domain or that may be used, modified,
or shared under any other legal exception or limitation.

## 2. Conditions for Sharing Data

2.1. A Data Recipient may share Data, with or without modifications, so
long as the Data Recipient makes available the text of this agreement
with the shared Data.

## 3. No Restrictions on Results

3.1. This agreement does not impose any restriction or obligations
with respect to the use, modification, or sharing of Results.

## 4. No Warranty; Limitation of Liability

4.1. All Data Recipients receive the Data subject to the following
terms:

THE DATA IS PROVIDED "AS IS", WITHOUT REPRESENTATIONS,
WARRANTIES OR CONDITIONS OF ANY KIND, EITHER EXPRESS OR IMPLIED
INCLUDING, WITHOUT LIMITATION, ANY WARRANTIES OR CONDITIONS OF TITLE,
NON-INFRINGEMENT, MERCHANTABILITY OR FITNESS FOR A PARTICULAR PURPOSE.

NO DATA PROVIDER SHALL HAVE ANY LIABILITY FOR ANY DIRECT, INDIRECT,
INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING
WITHOUT LIMITATION LOST PROFITS), HOWEVER CAUSED AND ON ANY THEORY OF
LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING
NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE DATA OR RESULTS,
EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGES.

## 5. Definitions

5.1. "Data" means the material received by a Data Recipient under
this agreement.

5.2. "Data Provider" means any person who is the source of Data
provided under this agreement and in reliance on a Data Recipient's
agreement to its terms.

5.3. "Data Recipient" means any person who receives Data directly
or indirectly from a Data Provider and agrees to its terms.

5.4. "Results" means any outcome obtained by computational analysis
of Data, including for example machine learning models and models'
insights.
```

---

## 5. External Services & APIs (No Bundled Data)

When enabled by the user, `notchi-win` contacts external HTTPS APIs directly from the client:
- **LRCLIB** (default ON): https://lrclib.net/
- **SponsorBlock** (default ON, read-only 4-hex SHA-256 prefix k-anonymity lookup; dormant in v1 default without a `video_id` source): https://sponsor.ajay.app/
- **NetEase Cloud Music API** (default OFF, opt-in only)
- **YouTube TimedText** (default OFF, experimental opt-in only, known `video_id` only, no scraping or bypasses)
