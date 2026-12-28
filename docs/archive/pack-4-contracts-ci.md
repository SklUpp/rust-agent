---
title: "Handoff Pack 4 — contracts, CI, router, packaging"
kind: archive
status: superseded
date: 2026-12-28
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "handoff-снапшот 2026-12-28; живое состояние — код и unified-план"
domain: meta
---

# Handoff Pack 4 — Contracts, CI, Router, Packaging

Generated: 2026-12-28. Repository: `~/rust-agent` (working directory `/data/data/com.termux/files/home/rust-agent`).

Purpose: one-file factual handoff for a future implementer covering root Cargo configuration, per-crate manifests, GitHub workflows, scripts, contract docs, license policy, APK notices, `router-android/`, native packaging, and Kotlin lint configuration. Everything here is read-only observation of the main worktree; no builds, tests, formatting, or installs were run.

## 0. Scope, tree state, evidence rules

- Tree state: **main checkout** at `HEAD 478930f3` with uncommitted user work observed by `git status` (`M android/agent-app/src/main/kotlin/dev/aragent/agent/AgentChatScreen.kt`, `M android/agent-app/src/main/res/values/strings.xml`, `M android/agent-app/src/main/res/values-ru/strings.xml`; untracked `scout-design-surface.md`, `scout-logging.md`). These unrelated edits were not touched.
- **[assignment-frozen]** UI design-system PR slices **S (scroll)** and **D (sheets/composer)** are already merged into this main tree. **Slice C (cards/presentation)** is in flight in another agent's isolated worktree and is NOT present here; card/presentation files under `android/` will change on merge. Do not rely on this pack for slice-C card layout internals.
- **[assignment-frozen]** Frozen zones, not deep-dived: `android/feature/*`, `android/app`, `:core:data`, `:core:native`, `crates/pi-agent` (read-only donor). This pack only references them where manifests/workflows touch them.
- **[assignment-frozen]** Binder budgets (not verified in this pack): 512 KiB event batch / 384 KiB snapshot.
- Evidence notation: `path:line` or `path:a-b` is a file/line anchor in this repo unless prefixed `external:` (outside repo, e.g. Go module cache) or `[assignment-frozen]` / `[git log]` / `[measured]`. Claims that could not be verified without building/running are marked `UNVERIFIED`.
- Two verification passes were performed: Pass 1 collection from files; Pass 2 re-read spot ranges and reconciled counts against `ls`/`find`/`wc` (see §11). Files are read as of the timestamps shown by `ls`; date on disk is 2026-12-28.

### 0.1 Quick count / reconciliation table (Pass 1 + Pass 2)

| Item | Count / value | Anchor or measurement |
|---|---:|---|
| `.github/workflows/*.yml` files | **2** (`android-apk.yml` 1211 lines; `docs-lint.yml` 41 lines) | `find .github/workflows -maxdepth 1 -type f`; `wc -l .github/workflows/*.yml` |
| Root `Cargo.toml` lines | **386** | `wc -l Cargo.toml:1-386` |
| Workspace members | **14** paths in `members` (13 crates + `crates/vendor/brush-core`) | `Cargo.toml:2-17` |
| `default-members` | 2 (`crates/aragent-engine`, `crates/aragent-android`) | `Cargo.toml:22` |
| `scripts/` regular files | **7** | found: `build-native-git.sh`, `e2e-runtime-smoke.py`, `enumerate-contracts.py`, `gen-protocol-dto.py`, `live-9router-smoke.py`, `security-scan-home-harness.sh`, `standalone-smoke.py` |
| `.github/scripts/` regular files | **2** | `check-16kb-elf.sh` (41 lines), `check-docs.py` (222 lines) |
| `router-android/scripts/` regular files | **2** | `prepare-cpa.sh` (120 lines), `build-opencode-plugin.sh` (82 lines) |
| `router-android/patches/cpa/*.patch` | **7** (`0001`…`0007`) | `find router-android/patches/cpa -maxdepth 1 -type f` |
| `docs/contracts/*.md` | **3** | `execution-contract.md` (219 lines), `provider-mcp-contract.md` (74), `cross-os-exec-pipeline.md` (111) |
| `.github/detekt-baseline.xml` | **1723** lines; **1717** `<ID>` entries | `wc -l`; `grep -c '<ID>'` (all 1717 are `<ID>` lines; `<ManuallySuppressedIssues/>` empty at line 3) |
| Workflows jobs in `android-apk.yml` | **10** jobs (`rust-host-tests`, `agent-engine-tests`, `rust-lint`, `kotlin-lint`, `router-android`, `build-native-eval`, `build-native-git`, `license-audit`, `android-unit-tests`, `agent-apk`) | `.github/workflows/android-apk.yml:35,67,108,139,184,260,471,542,962,1037` |
| `agent-apk.needs` count | **7** jobs; `rust-host-tests` and `license-audit` are in the list | `android-apk.yml:1039` |
| `continue-on-error` occurrences in `.github/` | **0** (`grep -rn continue-on-error .github` → none) | measured |
| `router-android/.cpa-src/` | **generated, git-ignored** (not in git; current checkout has it materialized) | `router-android/.gitignore:1-2`; `ls router-android/.cpa-src` |
| Root `THIRD-PARTY-NOTICES.txt` | tracked legacy/file (488069 B); `THIRD-PARTY-NOTICES.apk.txt` is **not** tracked, generated in CI | `git ls-files` → only `THIRD-PARTY-NOTICES.txt`; `android-apk.yml:670-960` |

---

## 1. Root `Cargo.toml`

Anchor: `Cargo.toml:1-386`.

### 1.1 Workspace, package, patch

```toml
# Cargo.toml:1-35 (verbatim excerpts)
[workspace]
members = [
   "crates/aragent",
   "crates/aragent-jni",
   "crates/aragent-engine",
   "crates/aragent-android",
   "crates/pi-agent",
   "crates/pi-ast",
   "crates/pi-builtins",
   "crates/pi-grep-pattern",
   "crates/pi-iso",
   "crates/pi-shell",
   "crates/pi-sys",
   "crates/pi-vcs",
   "crates/pi-walker",
   "crates/vendor/brush-core",
]
# Legacy stack (aragent/pi-*) stays in the workspace and buildable explicitly
# (-p ...) but is separated from the default build; only new engine + android
# bridge build by default. (User decision 2026-12-24: separate, do not delete.)
default-members = ["crates/aragent-engine", "crates/aragent-android"]
resolver = "3"

[workspace.package]
version = "0.2.0-dev.1"
edition = "2024"
license = "MIT"
authors = ["Stencil Labs, Inc."]
homepage = "https://omp.sh/"
repository = "https://github.com/can1357/oh-my-pi"

[patch.crates-io]
brush-core = { path = "crates/vendor/brush-core" }
rmcp = { path = "crates/vendor/rmcp" }
```

Important membership fact: **`crates/vendor/rmcp` is NOT a workspace member**; only `crates/vendor/brush-core` is listed in `members` (`Cargo.toml:2-17`). `rmcp` is redirected via `[patch.crates-io]` (`Cargo.toml:33-35`) and consumed directly by `pi-agent` (`crates/pi-agent/Cargo.toml:29`).

### 1.2 Key dependency presence/absence and resolved lock versions

| Dependency | Workspace declaration? | Where declared / exact current declaration | Lock resolution |
|---|---|---|---|
| `rmcp` | **No** (not in `[workspace.dependencies]`) | `[patch.crates-io] rmcp = { path = "crates/vendor/rmcp" }` (`Cargo.toml:35`); direct in `crates/pi-agent/Cargo.toml:29`: `rmcp = { version = "=3.9.0", default-features = false, features = ["client", "transport-child-process", "transport-streamable-http-client-reqwest"] }`; vendored crate `crates/vendor/rmcp/Cargo.toml:15-16` (name/version 3.9.0), license Apache-2.0 at `:28` | `Cargo.lock:6344` rmcp **3.9.0** |
| `rusqlite` | **No** | direct in `crates/aragent/Cargo.toml:53`: `0.33.0` features `["bundled"]`; direct in `crates/pi-agent/Cargo.toml:52`: `0.33.0` features `["bundled", "hooks"]`; dev-dependency same in `crates/pi-agent/Cargo.toml:77` | `Cargo.lock:6410` **0.33.0** |
| `gix` | **Yes** | `Cargo.toml:270-283`: version `"0.91"`, `default-features = false`, features `["attributes","blob-diff","dirwalk","excludes","index","max-performance","merge","revision","sha1","sha256","status","worktree-mutation"]`; comment `:267-269` says network ops shell out to git CLI for auth parity. Used by `pi-vcs` (`crates/pi-vcs/Cargo.toml:13`) | `Cargo.lock:2267` **0.91.0** |
| `gix-fs` | Yes | `Cargo.toml:284` `"1.0.0"` | `Cargo.lock:2544` **1.0.0** |
| `xxhash-rust` | Yes | `Cargo.toml:384`: version `"0.8"`, features `["xxh64","xxh32","xxh3"]` | `Cargo.lock:9353` **0.8.18** |
| `reqwest` | Yes | `Cargo.toml:302`: `version = "0.13"`, `default-features = false`, features `["json","stream","gzip","rustls-no-provider","form"]`; rationale comment `:303-305` (avoid aws-lc-rs via `rustls` feature; use ring) | `Cargo.lock:6271` **0.13.5** + transitive `Cargo.lock:6230` **0.12.28** (via fastembed/hf-hub; documented in `docs/contracts/provider-mcp-contract.md:53`) |
| `tokio` | Yes | `Cargo.toml:318`: `version = "1"`, `features = ["full"]` | `Cargo.lock:7517` **1.54.1** |
| `tokio-util` | Yes | `Cargo.toml:319`: `version = "0.7"`, features `["full"]` | `Cargo.lock:7566` **0.7.19** |
| `tree-sitter` | Yes | `Cargo.toml:321` `"0.25"`; grammar crates `tree-sitter-*` at `Cargo.toml:322-378` | `Cargo.lock:7704` **0.25.10** |
| `similar` | Yes | `Cargo.toml:313` `"3.1.0"` | `Cargo.lock:7002` **3.2.0** (another transitive **2.7.0** at `Cargo.lock:6996`) |
| `tempfile` | **No** (not in `[workspace.dependencies]`) | normal dependency in `crates/pi-builtins/Cargo.toml:98` `tempfile = "3.15.0"` (non-optional); dev-dep in `crates/pi-shell/Cargo.toml:43` `tempfile = "3"`; dev-dep in `crates/pi-vcs/Cargo.toml:21` `tempfile = "3"` | `Cargo.lock:7335` **3.27.0** |
| `brush-core` | Yes | `Cargo.toml:242` path `"crates/vendor/brush-core"` + patch `:34`; vendored crate `crates/vendor/brush-core/Cargo.toml:15-16` version 0.5.0, license MIT `:36` | `Cargo.lock:580` **0.5.0** (path) |
| `brush-parser` | Yes | `Cargo.toml:243` `"0.3"` (but `pi-builtins` uses direct `^0.4.0` at `crates/pi-builtins/Cargo.toml:36`; `pi-shell` uses workspace `crates/pi-shell/Cargo.toml:20`) | `Cargo.lock:623` 0.3.0 and `:638` **0.4.0** |
| `fastembed` | Yes | `Cargo.toml:251-256` version `"7.8"`, `default-features = false`, features `["onnx","ort-load-dynamic","hf-hub-rustls-tls","fancy-regex"]`; optional in `aragent` `crates/aragent/Cargo.toml:31` via feature `local-embeddings` `:73` | `Cargo.lock:1905` **7.8.0** |

Why the `gix` comment matters: "No transport/credential features: network ops ... deliberately shell out to the git CLI for auth parity" (`Cargo.toml:267-269`).

### 1.3 Profiles (all profiles in `Cargo.toml:37-119`)

| Profile | Values | Anchor |
|---|---|---|
| `[profile.release]` | `opt-level=3`, `lto="fat"`, `codegen-units=1`, `strip=true`, `panic="unwind"`; long comment explains unwind boundary for uutils/napi (`crates/pi-natives` referenced by comment; that crate is not in this workspace members list) | `Cargo.toml:37-54` |
| `[profile.ci]` | inherits release; `lto="thin"`, `codegen-units=16`, `debug=false`, `strip="symbols"`, `split-debuginfo="off"` + warning comment | `Cargo.toml:56-64` |
| `[profile.android-apk]` | inherits release; `opt-level="z"`, `lto="fat"`, `codegen-units=1`, `debug=false`, `strip="symbols"`, `split-debuginfo="off"`, `panic="unwind"`; comment says `cargo build --profile android-apk --target aarch64-linux-android -p aragent-android` | `Cargo.toml:73-81` |
| `[profile.local]` | inherits release; `lto="thin"`, `codegen-units=16`, `incremental=true`, `strip=false` | `Cargo.toml:83-88` |
| `[profile.profiling]` | inherits release; `debug="line-tables-only"`, `split-debuginfo="unpacked"`, `strip=false`; comment says `cargo build --profile profiling` | `Cargo.toml:92-96` |
| `[profile.dev]` | `opt-level=0`, `lto=false`, `codegen-units=256`, `incremental=true`, `debug="line-tables-only"`, `split-debuginfo="unpacked"`; comment about Mach-O `.o`/DWARF | `Cargo.toml:98-110` |
| `[profile.dev.package."*"]` | `opt-level=2`, `debug=false` | `Cargo.toml:112-115` |
| `[profile.test]` | `debug=false`, `split-debuginfo="off"` | `Cargo.toml:117-119` |

Current verbatim `android-apk` comment (`Cargo.toml:66-72`):

```text
# Android `libaragent.so`: the size-shipped cdylib. `opt-level = "z"` trades
# speed for bytes, fat LTO plus a single codegen unit delete cross-crate dead
# code the grammar/feature pruning already stopped reaching, and symbols are
# stripped at link time. `panic = "unwind"` is NOT negotiable here: `pi-shell`
# turns uutils panics into failed commands via `catch_unwind` (see
# [profile.release] above), and `abort` would take the whole app down instead.
# `cargo build --profile android-apk --target aarch64-linux-android -p aragent-android`.
```

Note: the comment names `libaragent.so`, but current CI builds `libaragent_android.so` from `-p aragent-android` (`android-apk.yml:1113-1117`). Treat names as described: crate `aragent-android` lib name is `aragent_android` (`crates/aragent-android/Cargo.toml:10-12`).

### 1.4 `[workspace.lints]` (affects all crates except overrides)

- Rust: `mismatched_lifetime_syntaxes = "allow"` (`Cargo.toml:121-125`).
- Clippy base: `all/nursery/pedantic/perf/style = "warn"`, `correctness = "deny"`, `suspicious = "deny"` with `priority=-1` (`Cargo.toml:127-137`).
- `allow_attributes_without_reason`, `unwrap_used`, `expect_used`, `undocumented_unsafe_blocks` = `"warn"` (`Cargo.toml:142-154`).
- Extensive allows for casts, float cmp, inline_always, etc. (`Cargo.toml:156-234`); notable strictness: `allow_attributes_without_reason`, `unwrap_used`, `expect_used`, unsafe block docs warn; correctness/suspicious groups deny.
- `pi-builtins` deliberately overrides all clippy groups to `allow` and `unfulfilled_lint_expectations = "allow"` because most of it is ported third-party code (`crates/pi-builtins/Cargo.toml:500-517`).

### 1.5 Complete `[workspace.dependencies]` inventory (`Cargo.toml:236-386`)

Numbered verbatim below (line numbers are anchors into root `Cargo.toml`). Every entry is included; no omitted lines.

```text
238: anyhow = "1.0"
239: ast-grep-core = { version = "0.39", default-features = false, features = ["tree-sitter"] }
240: async-trait = "0.1"
241: base64 = "0.22"
242: brush-core = { path = "crates/vendor/brush-core" }
243: brush-parser = "0.3"
244: bytes = "1"
245: bzip2-rs = "0.1"
246: clap = { version = "4", features = ["derive"] }
247: dashmap = "6.1"
248: encoding_rs = "0.8"
249: flate2 = { version = "1.1", default-features = false, features = ["zlib-rs"] }
250: flume = "0.11"
251: fastembed = { version = "7.8", default-features = false, features = [
252:    "onnx",
253:    "ort-load-dynamic",
254:    "hf-hub-rustls-tls",
255:    "fancy-regex",
256: ] }
257: futures = "0.3"
258: globset = "0.4"
259: html-to-markdown-rs = { version = "3.19", default-features = false }
260: httpdate = "1.0.4"
261: image = { version = "0.25", default-features = false, features = ["png", "jpeg", "gif", "webp", "bmp", "ico"] }
262: lzma-rs = "0.3"
263: grep-matcher = "0.1"
264: grep-pcre2 = "0.1"
265: grep-regex = "0.1"
266: grep-searcher = "0.1"
267: # gix powers the in-process git backend...
268: # network ops (clone/fetch/push) deliberately shell out to the git CLI...
269: # auth parity.
270: gix = { version = "0.91", default-features = false, features = [
271:    "attributes",
272:    "blob-diff",
273:    "dirwalk",
274:    "excludes",
275:    "index",
276:    "max-performance",
277:    "merge",
278:    "revision",
279:    "sha1",
280:    "sha256",
281:    "status",
282:    "worktree-mutation",
283: ] }
284: gix-fs = "1.0.0"
285: ignore = "0.4"
286: jni = "0.22"
287: libc = "0.2"
288: os_pipe = "1"
289: parking_lot = "0.12.5"
290: pdf-inspector = { version = "1", default-features = false }
291: phf = { version = "0.13", features = ["macros"] }
292: pi-ast = { path = "crates/pi-ast" }
293: pi-builtins = { path = "crates/pi-builtins" }
294: pi-iso = { path = "crates/pi-iso" }
295: pi-vcs = { path = "crates/pi-vcs" }
296: pi-shell = { path = "crates/pi-shell" }
297: pi-sys = { path = "crates/pi-sys" }
298: pi-walker = { path = "crates/pi-walker" }
299: portable-pty = "0.9"
300: rayon = "1.12"
301: regex = "1"
302: reqwest = { version = "0.13", default-features = false, features = ["json", "stream", "gzip", "rustls-no-provider", "form"] }
303: # reqwest 0.13's `rustls` feature is aws-lc-rs (aws-lc-sys + cmake, breaks
304: # local bionic builds). `rustls-no-provider` + ring here keeps exactly one
305: # provider compiled; rustls auto-installs it, main.rs pins it explicitly.
306: rustls = { version = "0.23", default-features = false, features = ["ring", "std", "logging", "tls12"] }
307: russh = { version = "0.66", default-features = false, features = ["ring", "flate2", "cipher-aes-cbc", "cipher-aes-ctr", "cipher-aes-gcm", "kex-dh", "kex-ecdh", "key-ecdsa", "key-rsa", "key-encryption", "hash-sha1"] }
308: roxmltree = "0.21"
309: ruzstd = "0.9"
310: serde = { version = "1.0", features = ["derive", "rc"] }
311: serde_json = { version = "1.0", features = ["preserve_order"] }
312: sevenz-rust2 = { version = "0.27", default-features = false, features = ["aes256", "deflate", "ppmd"] }
313: similar = "3.1.0"
314: smallvec = { version = "1.15.1", features = ["serde", "write", "union", "const_new"] }
315: syntect = { version = "5.3", default-features = false, features = ["default-syntaxes", "default-themes", "regex-fancy", "yaml-load"] }
316: tar = { version = "0.4", default-features = false }
317: thiserror = "2"
318: tokio = { version = "1", features = ["full"] }
319: tokio-util = { version = "0.7", features = ["full"] }
320: toml = "1.1"
321: tree-sitter = "0.25"
322: tree-sitter-astro = { version = "0.1.1", package = "tree-sitter-astro-next" }
323: tree-sitter-bash = "0.25"
324: tree-sitter-c = "0.24"
325: tree-sitter-c-sharp = "0.23"
326: tree-sitter-clojure = "0.1"
327: tree-sitter-cmake = "0.7.1"
328: tree-sitter-cpp = "0.23"
329: tree-sitter-css = "0.25"
330: tree-sitter-dart = "0.2"
331: tree-sitter-diff = "0.1"
332: tree-sitter-dockerfile = { version = "0.2.0", package = "tree-sitter-dockerfile-updated" }
333: tree-sitter-elisp = "1.6.1"
334: tree-sitter-elixir = "0.3"
335: tree-sitter-erlang = "0.16.0"
336: tree-sitter-fortran = "0.6.0"
337: tree-sitter-go = "0.25"
338: tree-sitter-graphql = "0.1.0"
339: tree-sitter-haskell = "0.23"
340: tree-sitter-hcl = "1.1"
341: tree-sitter-html = "0.23"
342: tree-sitter-ini = "1.4.0"
343: tree-sitter-java = "0.23"
344: tree-sitter-javascript = "0.25"
345: tree-sitter-json = "0.24"
346: tree-sitter-julia = "0.23"
347: tree-sitter-just = "0.2.0"
348: tree-sitter-kotlin = { version = "0.4", package = "tree-sitter-kotlin-sg" }
349: tree-sitter-lua = "0.5"
350: tree-sitter-make = "1.1"
351: tree-sitter-md = "0.5"
352: tree-sitter-nix = "0.3"
353: tree-sitter-objc = "3.0"
354: tree-sitter-ocaml = "0.24.2"
355: tree-sitter-odin = "1.3"
356: tree-sitter-php = "0.24"
357: tree-sitter-powershell = "0.26.4"
358: tree-sitter-proto = "0.4.0"
359: tree-sitter-python = "0.25"
360: tree-sitter-r = "1.2.0"
361: tree-sitter-regex = "0.25"
362: tree-sitter-ruby = "0.23"
363: tree-sitter-rust = "0.24"
364: tree-sitter-scala = "0.26"
365: tree-sitter-solidity = "1.2"
366: tree-sitter-sql = { version = "0.3.11", package = "tree-sitter-sequel" }
367: tree-sitter-starlark = "1.3"
368: tree-sitter-svelte = { version = "0.1.1", package = "tree-sitter-svelte-next" }
369: tree-sitter-swift = "0.7"
370: tree-sitter-tags = "0.25"
371: tree-sitter-tlaplus = "1.5"
372: tree-sitter-toml-ng = "0.7"
373: tree-sitter-typescript = "0.23"
374: tree-sitter-verilog = "1.0"
375: tree-sitter-vue = { version = "0.1.0", package = "tree-sitter-vue-next" }
376: tree-sitter-xml = "0.7"
377: tree-sitter-yaml = "0.7"
378: tree-sitter-zig = "1.1"
379: uuid = { version = "1", features = ["v4"] }
380: webpki-roots = "1.0.11"
381: windows-sys = { version = "0.61", features = ["Win32_Foundation", "Win32_Media_Audio", "Win32_Media_Multimedia", "Win32_Security", "Win32_Storage_FileSystem", "Win32_Storage_ProjectedFileSystem", "Win32_System_Com", "Win32_System_LibraryLoader", "Win32_System_IO", "Win32_System_Ioctl", "Win32_System_Threading"] }
382: winreg = "0.56"
383: xutf = "1.4"
384: xxhash-rust = { version = "0.8", features = ["xxh64", "xxh32", "xxh3"] }
385: zip = { version = "9", default-features = false, features = ["deflate-flate2-zlib-rs", "aes-crypto", "lzma", "xz", "ppmd"] }
386: zune-jpeg = { version = "0.5", default-features = false, features = ["log"] }
```

---

## 2. Per-crate Cargo.toml inventory

All workspace member manifests: 13 under `crates/*` + `crates/vendor/brush-core`; plus vendored (non-member) `crates/vendor/rmcp`. All workspace-inheriting license fields `license.workspace = true` resolve to `MIT` (`Cargo.toml:28`). Explicit `license = "MIT"` is repeated in several manifests below. `[lints] workspace = true` appears in every crate except `pi-builtins`, which has local overrides; check per manifest.

### 2.1 Summary table

| Crate / path | License | Targets (`[lib]`, `[[bin]]`) | Deps that matter / features | Manifest anchors |
|---|---|---|---|---|
| `aragent` (`crates/aragent`) | `license.workspace = true` (MIT) | `[lib] name="aragent" path="src/lib.rs"`; `[[bin]] name="arag" path="src/main.rs"` | deps: async-trait, aho-corasick `1.1.5`, base64, clap, optional fastembed, flate2, globset, grep-searcher, libc, `pi-agent` (default-features=false), `pi-ast` default-features=false features `["core-grammars"]`, pi-grep-pattern, pi-walker, regex, reqwest, rustls, serde, serde_json, `sha2="0.10.9"`, optional syntect, `rusqlite=0.33.0` bundled, tokio features `["rt-multi-thread","time","fs","io-util","sync","macros"]`, tokio-util, xutf, zip, xxhash-rust. features: `default=["tui","full-grammars"]`; `tui=["dep:syntect"]`; `full-grammars=["pi-ast/full-grammars","pi-agent/full-grammars"]`; `android-grammars=["pi-ast/android-grammars","pi-agent/android-grammars"]`; `local-embeddings=["dep:fastembed"]`; `direct-providers=["pi-agent/direct-providers"]`; `test-support=["pi-agent/test-support"]`. dev-deps clap, futures, tokio full+test-util | `crates/aragent/Cargo.toml:1-80` (lib/bin `:12-18`; deps `:20-62`; features `:64-75`; dev `:77-80`) |
| `aragent-engine` (`crates/aragent-engine`) | workspace (MIT) | default lib only (no `[lib]`/bin section; lib name `aragent_engine`) | deps: async-trait, base64, serde, serde_json, similar, tokio, uuid, `pi-ast` default-features=false features `["core-grammars"]`, xxhash-rust. No features section. | `crates/aragent-engine/Cargo.toml:1-22` (deps `:10-19`) |
| `aragent-android` (`crates/aragent-android`) | workspace (MIT) | `[lib] name="aragent_android" crate-type=["cdylib","rlib"]` | deps: async-trait, flume, futures, httpdate, libc, `aragent-engine` path, `pi-shell` default-features=false features `["android-shell","minimizer"]`, pi-vcs, pi-walker, `pi-ast` default-features=false features `["android-grammars"]`, regex, reqwest, rustls, serde, serde_json, thiserror, tokio, tokio-util, `sha2="0.10.9"`, webpki-roots; target android `jni` | `crates/aragent-android/Cargo.toml:1-44` (lib `:10-12`; deps `:14-38`; android target `:40-41`) |
| `aragent-jni` (`crates/aragent-jni`) | workspace (MIT) | `[lib] crate-type=["cdylib","rlib"]`; no explicit `name` → `aragent_jni` | deps: `aragent` path default-features=false features `["android-grammars"]`, `pi-agent` path default-features=false, serde, serde_json; android target jni. Comment says host library ships no terminal/TUI. | `crates/aragent-jni/Cargo.toml:1-25` (lib `:10-11`; deps `:13-22`) |
| `pi-agent` (`crates/pi-agent`) | workspace (MIT) | default lib only (name `pi_agent`) | full list `crates/pi-agent/Cargo.toml:12-52`: tokio full, tokio-util full, flume, futures, async-trait, serde derive, serde_json preserve_order, thiserror, regex, libc, reqwest, rustls, russh, pi-shell, pi-sys, pi-walker, `rmcp =3.9.0` (client, child-process, streamable-http-client-reqwest), pi-iso, pi-vcs, ruzstd, xutf, pi-ast core-grammars, portable-pty, xxhash-rust, webpki-roots, similar, bzip2-rs, encoding_rs, flate2, html-to-markdown-rs, image, lzma-rs, pdf-inspector, roxmltree, sevenz-rust2, tar, zip, zune-jpeg, `rusqlite 0.33.0` bundled+hooks. features `default=["full-grammars"]`, `full-grammars=["pi-ast/full-grammars"]`, `android-grammars=["pi-ast/android-grammars"]`, `test-support=["rmcp/test-support"]`, `utok-all-families=[]`, `direct-providers=[]`. dev: fancy-regex 0.17, rand 0.10, ssh-key `=0.7.0-rc.13`, tokio, futures, async-trait, serde_json, rusqlite | `crates/pi-agent/Cargo.toml:1-77` (deps `:12-52`; features `:53-67`; dev `:69-77`) |
| `pi-ast` (`crates/pi-ast`) | `license = "MIT"` literal | default lib `pi_ast` | `[features]` core/full/android; default = `["core-grammars","full-grammars"]`; `core-grammars` expands 12 grammar crates; `full-grammars` includes core + 44 more optional tree-sitter crates; `android-grammars` = core + `dep:tree-sitter-kotlin` + `dep:tree-sitter-java`. deps include anyhow, ast-grep-core, globset, ignore, phf, serde, tree-sitter, optional grammar crates, tree-sitter-tags, xxhash-rust. See §2.2 | `crates/pi-ast/Cargo.toml:1-151` (features `:12-84`; deps `:86-151`; license `:5`) |
| `pi-builtins` (`crates/pi-builtins`) | `license = "MIT"` literal | `autolib=false/autobins=false/...`; `[lib] name="pi_builtins" path="src/lib.rs" bench=false`; no bins. `rust-version="1.88.0"` | Direct deps listed §2.3; features `default=["base","utils"]`, `base` = 53 builtin.* features, `utils` = 69 util.* features, `android-shell` = selected slim subset; local clippy/rust lint overrides. `tempfile = "3.15.0"` line 98 non-optional; `simd` etc. | `crates/pi-builtins/Cargo.toml:1-517` (package `:13-27`; lib `:29-32`; deps `:34-181`; features `:183-504`; lints `:510-517`) |
| `pi-grep-pattern` (`crates/pi-grep-pattern`) | `license = "MIT"` literal | default lib | deps grep-matcher, grep-pcre2, grep-regex, regex | `crates/pi-grep-pattern/Cargo.toml:1-16` (license `:5`; deps `:12-16`) |
| `pi-iso` (`crates/pi-iso`) | `license = "MIT"` literal | default lib | deps async-trait, pi-vcs, similar, tokio, xxhash-rust; unix libc; linux parking_lot; windows parking_lot + windows-sys | `crates/pi-iso/Cargo.toml:1-27` |
| `pi-shell` (`crates/pi-shell`) | `license = "MIT"` literal | default lib | deps `crates/pi-shell/Cargo.toml:14-40`: anyhow, bytes, `pi-builtins` path default-features=false, pi-sys, brush-core, brush-parser, clap, os_pipe, parking_lot, regex, serde, serde_json, tokio, tokio-util, toml, xxhash-rust, flume, `jiff 0.2` feature tzdb-bundle-platform; unix libc; windows smallvec/windows-sys/winreg; dev tempfile 3. features: `minimizer=[]`, `default=["minimizer","pi-builtins/base","pi-builtins/utils"]`, `android-shell=["pi-builtins/android-shell"]` (see §2.4) | `crates/pi-shell/Cargo.toml:1-59` (license `:5`; deps `:14-43`; features `:45-59`) |
| `pi-sys` (`crates/pi-sys`) | `license = "MIT"` literal | default lib | tokio; unix libc | `crates/pi-sys/Cargo.toml:1-16` |
| `pi-vcs` (`crates/pi-vcs`) | `license = "MIT"` literal | default lib | gix, gix-fs, pi-sys, thiserror, tokio, tokio-util; dev tempfile 3 | `crates/pi-vcs/Cargo.toml:1-21` |
| `pi-walker` (`crates/pi-walker`) | `license = "MIT"` literal | default lib | dashmap, globset, ignore, parking_lot, rayon; unix libc; windows `windows-sys` with feature list `["Wdk_Storage_FileSystem","Win32_Foundation","Win32_Security","Win32_Storage_FileSystem","Win32_System_IO"]`. **No `[features]` section** | `crates/pi-walker/Cargo.toml:1-29` (deps `:12-29`) |
| `crates/vendor/brush-core` | `license = "MIT"` literal | `[lib] name="brush_core" path="src/lib.rs" bench=false`; `autolib=false`; version 0.5.0 | vendored crate; features `default=[]`, `experimental-parser=["brush-parser/winnow-parser"]`, `serde=[...]`; large dep list | `crates/vendor/brush-core/Cargo.toml:15-16,36,39-52` |
| `crates/vendor/rmcp` (not workspace member) | `license = "Apache-2.0"` literal | `[lib] name="rmcp" path="src/lib.rs"`; many `[[test]]` targets | version 3.9.0; consumed with `default-features = false` plus `client`, `transport-child-process`, `transport-streamable-http-client-reqwest` by `pi-agent`; many optional features/deps | `crates/vendor/rmcp/Cargo.toml:15-16,28,185-187`; `crates/pi-agent/Cargo.toml:29` |

### 2.2 `pi-ast` features (exact; `crates/pi-ast/Cargo.toml:12-84`)

- `core-grammars` (`:14-27`): `dep:tree-sitter-bash`, `tree-sitter-c`, `tree-sitter-cpp`, `tree-sitter-go`, `tree-sitter-javascript`, `tree-sitter-json`, `tree-sitter-md`, `tree-sitter-python`, `tree-sitter-rust`, `tree-sitter-toml-ng`, `tree-sitter-typescript`, `tree-sitter-yaml`.
- `full-grammars` (`:33-79`): includes `core-grammars` plus `astro, clojure, cmake, c-sharp, css, dart, diff, dockerfile, elisp, elixir, erlang, fortran, graphql, haskell, hcl, html, ini, java, julia, just, kotlin, lua, make, nix, objc, ocaml, odin, php, powershell, proto, r, regex, ruby, scala, solidity, sql, starlark, svelte, swift, tlaplus, verilog, vue, xml, zig` (all as `dep:tree-sitter-*`, `:35-78`).
- `android-grammars` (`:83`): `["core-grammars", "dep:tree-sitter-kotlin", "dep:tree-sitter-java"]`; comment `:80-82`: Android ships core + Kotlin/Java and ~40 other grammars stay off.
- `default = ["core-grammars","full-grammars"]` (`:84`).
- Compiled-out variants still exist and compile downstream match arms, but parsing one panics via `SupportLang::is_available` (comment `:31-32`).
- Deps list `:86-151`: anyhow, ast-grep-core, globset, ignore, phf, serde, tree-sitter, all optional grammar crates (lines 94-149), tree-sitter-tags, xxhash-rust.
- Consumed features: `aragent` default `full-grammars`, Android `android-grammars` (`crates/aragent/Cargo.toml:40,66,70,72`); `aragent-engine` always `core-grammars` (`crates/aragent-engine/Cargo.toml:18`); `aragent-jni` via `aragent` android (`crates/aragent-jni/Cargo.toml:16`); `pi-agent` default full, Android android (`crates/pi-agent/Cargo.toml:34,56-59`).

### 2.3 `pi-builtins` direct deps + features (`crates/pi-builtins/Cargo.toml`)

Direct deps (`:34-181`):
- Always: `brush-core ^0.5.0`, `brush-parser ^0.4.0`, `cfg-if 1.0.4`, `chrono 0.4.44`, `clap 4.6.0` (cargo/color/derive/env/wrap_help), `fancy-regex 0.17`, `futures 0.3.32`, `itertools 0.14.0`, `parking_lot 0.12.5`, `strum 0.28.0`, `strum_macros 0.28.0`, `thiserror 2.0.18`, `tracing 0.1.44`, `rayon 1.10`, `regex 1.11`, `tempfile 3.15.0`, `libc 0.2.172`, `uucore 0.8.0` with explicit feature list (`:106-140`), target unix/windows `tokio 1.50.0` (features io-util/macros/process/rt/rt-multi-thread/signal/sync), wasm `tokio 1.52.1`, linux/android `procfs 0.18.0`; unix `dns-lookup 3.0.0` (opt), `nix 0.31.2` (features fs/poll/process/resource/signal/term/user), `notify =8.2.0` (opt, macos_kqueue), `rlimit 0.11.0`, `rustix 1.1.4` (opt, fs/process/time), `uucore 0.8.0` extra features fsxattr/safe-traversal; aarch64 optional `sha2 0.10` asm and `sha3 0.10` asm; windows notify/rustix/windows-sys 0.61 (features list `:169-176`).
- Optional deps (`:50-104`): ansi-width, argmax, bigdecimal, binary-heap-plus, bstr, bytecount (runtime-dispatch-simd), codesnake, compare, faccess, filetime, flume, foldhash, fs_extra, glob, globset, grep-cli, grep-matcher, grep-pcre2, grep-printer, grep-regex, grep-searcher, hex, hifijson, hostname, ignore, indicatif, jaq-core/json/std, jiff 0.2.18 (tzdb-bundle-platform), lscolors 0.21.0 (gnu_legacy), memchr, nom, num-bigint, num-traits, onig 6.4 (default-features=false), os_display, parse_datetime, `pi-walker` (path, opt), platform-info, rand 0.10.0 (std_rng), rustc-hash, self_cell, serde_json, smallvec (workspace, opt), `similar 3.1.0` opt, tokio-util, xutf (workspace, opt), memmap2, uutils_term_grid, yansi. Dev deps: anyhow 1.0.102, pretty_assertions 1.4.1 (unstable), tempfile 3 (`:178-181`).
- Features:
  - `default = ["base","utils"]` (`:184`).
  - `base` (`:187-241`): 53 `builtin.*`: alias, bg, bind, break, builtin, caller, cd, colon, command, compgen, compopt, complete, continue, declare, dirs, dot, echo, enable, eval, exec, exit, export, false, fc, fg, getopts, hash, help, history, jobs, kill, let, mapfile, popd, printf, pushd, pwd, read, return, set, shift, shopt, suspend, test, times, trap, true, type, ulimit, umask, unalias, unset, wait. Individual feature mapping `:243-296` (e.g. `"builtin.kill" = ["util.procs"]` at `:274`).
  - Per-utility `util.*` mapping `:301-372`; `utils` aggregate `:374-444` (69 entries includes `util.b2sum,base32,base64,basename,cat,cksum,cmp,comm,cut,date,diff,dirname,fd,find,grep,head,hostname,jq,ln,ls,md5sum,mkdir,mktemp,combine,errno,ifne,isutf8,sponge,ts,mv,nproc,paste,nohup,pgrep,pidwait,pkill,proc-match,procs,ps,sleep,timeout,top,printenv,readlink,realpath,rg,rm,sed,seq,sha1sum,sha224sum,sha256sum,sha384sum,sha512sum,sort,stat,tac,tail,tee,touch,tr,truncate,uname,uniq,wc,which,whoami,xargs,yes`).
  - `android-shell` (`:455-504`): `base` + 47 selected utilities (comment `:446-454`): ps, pgrep, pkill, timeout, nohup, sleep, ls, find, cat, grep, rg, jq, wc, stat, diff, head, tail, sed, cut, sort, uniq, tr, tac, basename, dirname, readlink, realpath, mkdir, touch, tee, date, mktemp, xargs, which, printenv, uname, whoami, hostname, seq, base64, sha1sum, sha256sum, md5sum, cksum, fd, rm, mv. Comment says consume with `default-features=false` so `utils` does not re-add dropped utilities.
- `pi-shell` consumes `pi-builtins` with `default-features = false` (`crates/pi-shell/Cargo.toml:17`); `aragent-android` consumes `pi-shell` with `default-features=false` features `["android-shell","minimizer"]` (`crates/aragent-android/Cargo.toml:21`).

### 2.4 `pi-shell` features (`crates/pi-shell/Cargo.toml:45-59`)

- `minimizer = []` (`:52`): opt-in filter engine; Android slim build compiles passthrough stub; public types `MinimizerOptions`/`MinimizerConfig` exist in both configurations (comment `:46-51`).
- `default = ["minimizer","pi-builtins/base","pi-builtins/utils"]` (`:54`).
- `android-shell = ["pi-builtins/android-shell"]` (`:59`); comment warns features are additive and consumers must also pass `default-features=false` on `pi-shell` or default re-enables everything (`:55-58`). Verified consumer does (`crates/aragent-android/Cargo.toml:21`).

### 2.5 `pi-walker` targets/features

- No `[lib]`/`[[bin]]`/`[features]` sections: default lib only; deps as table (`crates/pi-walker/Cargo.toml:12-29`).

---

## 3. `.github/workflows/*.yml`

There are exactly two workflow files (`find .github/workflows -maxdepth 1 -type f`): `android-apk.yml` and `docs-lint.yml`.

### 3.1 `android-apk.yml` (1211 lines)

Header comment (`android-apk.yml:1-10`) states: single CI on main covering Rust host tests, lint (rustfmt/clippy, ktlint/detekt), Go router tests, 16 KB-aligned native libs (`libaragent.so` + `librouter.so`), PEP 738 CPython + QuickJS-ng eval runtimes (`libaragent_py.so`/`libaragent_qjs.so` + `python314.zip`), D83 license audit, release APK by Gradle; former `agent-ci.yml` jobs merged here; toolchain/NDK/Go pins in `.github/versions.env`; Go matches CLIProxyAPI v8.1.17; Android passes `-checklinkname=0` because `wlynxg/anet` uses `//go:linkname` for `net.zoneCache`.

**Stale comment fact:** header says Go matches CLIProxyAPI **v8.1.17** (`android-apk.yml:8-9`), but current `router-android/go.mod:5` pins `v8.1.38` and `router-android/scripts/prepare-cpa.sh:2` says `v8.1.38`. Treat the header comment as stale.

Triggers:
- `push` branches `[main]`, `paths-ignore: ["docs/**","*.md"]` (`:12-16`).
- `pull_request` branches `[main]`, same `paths-ignore` (`:17-21`).
- `workflow_dispatch` (`:22`).
- Concurrency: `group: android-apk-${{ github.ref }}`, `cancel-in-progress: true` (`:24-26`); `permissions: contents: read` (`:28-29`); env `CARGO_TERM_COLOR: always` (`:31-32`).

#### Jobs, needs graph, gating state

| Job | Name / timeout | `needs` | Runs on | Gates APK? | Notes / anchors |
|---|---|---|---|---|---|
| `rust-host-tests` | Rust host tests / 30 | none | ubuntu-24.04 | **Yes** (in `agent-apk.needs`) | nextest on `pi-builtins pi-agent pi-ast aragent aragent-jni pi-vcs pi-iso` + `pi-ast android-grammars`; `:35-65` |
| `agent-engine-tests` | Agent engine host tests / 20 | none | ubuntu-24.04 | **Yes** | compiles Python scripts/eval runners + test_transform_cell.py; nextest `aragent-engine aragent-android`; `:67-106` |
| `rust-lint` | Rust format and clippy / 20 | none | ubuntu-24.04 | **No** (not in `needs`; comment says report-only first rollout) | `cargo fmt ... --check`, `cargo clippy ... --all-targets`; `:108-137` |
| `kotlin-lint` | Kotlin format and lint / 20 | none | ubuntu-24.04 | **No** (not in `needs`, but comment says gating since `32801670`; workflow status fails on job failure since no `continue-on-error`) | ktlint 2.0.0 + detekt 1.23.8; `:139-182` |
| `router-android` | Go router tests & 16 KB librouter.so / 20 | none | ubuntu-24.04 | **Yes** | `prepare-cpa.sh`, `go test ./...`, CPA registry test 0006/0007, build librouter.so + shim + plugin, 16 KB check, upload `android-router-lib`; `:184-258` |
| `build-native-eval` | Build Python & QuickJS eval runtimes / 45 | none | ubuntu-24.04 | **Yes** | CPython 3.14.11 + QuickJS v0.18.0, `python314.zip`, launchers; uploads `android-native-eval`, `android-python-stdlib`; `:260-469` |
| `build-native-git` | Build native bionic git (D83) / 45 | none | ubuntu-24.04 | **Yes** | `scripts/build-native-git.sh`, 16 KB + bionic-only NEEDED gate, uploads `android-native-git`, `android-git-cacert`; `:471-540` |
| `license-audit` | License policy and APK notices (D83) / 30 | none | ubuntu-24.04 | **Yes** | cargo-deny/cargo-about, license fetches, go mod verify/list, panel pin, notices, uploads `android-apk-notices`; `:542-960` |
| `android-unit-tests` | Android JVM unit tests / 25 | none | ubuntu-24.04 | **Yes** | gen DTO check, Gradle unit tests + lint, legacy native compile; `:962-1035` |
| `agent-apk` | Build Aragent APK / 35 | `[rust-host-tests, agent-engine-tests, license-audit, router-android, build-native-eval, build-native-git, android-unit-tests]` | ubuntu-24.04 | final job | `:1037-1041`; needs at `:1039` |

- **Post-Wave-2 gates question:** both `rust-host-tests` and `license-audit` are explicit entries in `agent-apk.needs` (`android-apk.yml:1039`) — yes, they gate the APK job. `android-unit-tests` is also in needs. `rust-lint` and `kotlin-lint` are NOT in `needs`; no `continue-on-error` exists in any workflow, so a failing lint job still fails the overall workflow run (comment `:112` calls rust-lint report-only; comment `:143-144` says kotlin-lint gating since `32801670`).
- All jobs `runs-on: ubuntu-24.04`; job timeouts as table. `actions/checkout@v7` everywhere; some use `persist-credentials: false` (`:73-74`, `:115-116`, `:147-148`, `:972-973`).

#### Per-job steps and commands (with anchors)

**`rust-host-tests` (`:35-65`)**
- checkout `:40`; load `.github/versions.env` into `$GITHUB_ENV` `:41-49`; composite `./.github/actions/setup-rust` with `toolchain: ${{ env.RUST_TOOLCHAIN }}`, `rustup-cache-suffix: x86_64`, `cargo-cache-key: android-apk-host-v2`, `cache-workspace-crates: "true"`, `with-nextest: "true"` (`:50-57`).
- `cargo nextest run --no-fail-fast --locked -p pi-builtins -p pi-agent -p pi-ast -p aragent -p aragent-jni -p pi-vcs -p pi-iso` (`:58-61`).
- `cargo nextest run --no-fail-fast --locked -p pi-ast --no-default-features --features android-grammars` (`:62-65`).

**`agent-engine-tests` (`:67-106`)**
- checkout with `persist-credentials: false` (`:72-74`).
- `python3 -m py_compile scripts/gen-protocol-dto.py scripts/enumerate-contracts.py .github/scripts/check-docs.py crates/aragent-android/src/eval_kernel/runners/runner.py crates/aragent-android/src/eval_kernel/runners/prelude_core.py crates/aragent-android/src/eval_kernel/runners/test_transform_cell.py` (`:75-84`).
- `python3 crates/aragent-android/src/eval_kernel/runners/test_transform_cell.py` (`:85-86`).
- load versions `:87-95`; setup-rust with `cargo-cache-key: agent-engine-host-v1`, nextest true (`:96-103`).
- `cargo nextest run --no-fail-fast --locked -p aragent-engine -p aragent-android` (`:104-106`).

**`rust-lint` (`:108-137`)**
- checkout `:114-116`; load versions `:117-125`; setup-rust `rustup-cache-suffix: lint`, `cargo-cache-key: agent-ci-lint-v1` (`:126-131`).
- `rustup component add rustfmt clippy --toolchain "$RUST_TOOLCHAIN"` (`:132-133`).
- `cargo fmt -p aragent-engine -p aragent-android -- --check` (`:134-135`).
- `cargo clippy --locked -p aragent-engine -p aragent-android --all-targets` (`:136-137`).

**`kotlin-lint` (`:139-182`)**
- JDK 21 temurin (`:149-153`); cache `.cache/kotlin-lint` key `...-ktlint-2.0.0-detekt-1.23.8-v2` (`:154-159`); download & sha256 verify `ktlint` 2.0.0 (`863fb449...`), `detekt-cli-1.23.8-all.jar` (`2ce2ff95...`) (`:160-172`).
- `java -jar .cache/kotlin-lint/ktlint.jar "android/**/*.kt" "!**/build/**"` (`:173-175`).
- `java -jar .cache/kotlin-lint/detekt-cli.jar --build-upon-default-config --input android --excludes '**/build/**' --baseline .github/detekt-baseline.xml` (`:176-182`).

**`router-android` (`:184-258`)**
- load versions `:190-198`; Go setup `go-version: ${{ env.GO_VERSION }}`, cache `router-android/go.sum` (`:199-203`); NDK setup `ndk-version: ${{ env.NDK_VERSION }}`, id `setup-ndk` (`:204-208`).
- `./router-android/scripts/prepare-cpa.sh` (`:209-210`).
- `cd router-android && go test ./...` (`:211-215`).
- `cd router-android/.cpa-src && go test ./internal/registry/ -run TestOpenAIModelsIncludeMetadataPassthrough -count=1` (`:216-220`).
- Build librouter.so env `NDK_HOME`, `CGO_LDFLAGS: "-Wl,-z,max-page-size=16384"`; exports `CC`/`CXX` to NDK `aarch64-linux-android${API}-clang(++)`, `CGO_ENABLED=1`, `GOOS=android`, `GOARCH=arm64`; runs `prepare-cpa.sh --build-shim` (`:236`), `build-opencode-plugin.sh` (`:237`), then `go build -trimpath -buildmode=c-shared -ldflags="-s -w -checklinkname=0" -o "$GITHUB_WORKSPACE/dist-native/librouter.so" .` (`:221-243`). Comment says unstripped was ~105 MB (`:240-241`).
- Assert 16 KB alignment on three files via `.github/scripts/check-16kb-elf.sh "$NDK_HOME/.../llvm-readelf" dist-native/librouter.so router-android/.cpa-src/internal/pluginhost/plugin_shim_android_arm64 router-android/embed/cpa-opencode-go.so` (`:244-252`).
- Upload artifact `android-router-lib` path `dist-native/librouter.so` (`:253-258`, `if-no-files-found: error`).

**`build-native-eval` (`:260-469`)**
- Job env: `PYTHON_ANDROID_VERSION: "3.14.11"`, `PYTHON_ANDROID_URL: https://www.python.org/ftp/python/3.14.11/python-3.14.11-aarch64-linux-android.tar.gz`, `QUICKJS_NG_VERSION: "v0.18.0"`, `QUICKJS_NG_URL: https://github.com/quickjs-ng/quickjs/archive/refs/tags/v0.18.0.tar.gz` (`:264-268`).
- Load versions/NDK (`:271-284`); cache/download Python package `:285-298`; cache/download QuickJS source `:299-311`. Downloads use `curl -fL --retry 3 --retry-delay 5` with **no SHA-256 check** observed in steps (`:291-298`, `:305-311`).
- Build step `:312-457` detailed in §9.2. Logs `du -sh "$JNI" "$ASSETS/python314.zip"` and `ls -lh "$JNI"` (`:456-457`); asserts `find ... '*.so' | wc -l >= 5` (`:455`).
- Artifacts: `android-native-eval` from `android/agent-app/src/main/jniLibs/arm64-v8a/` (`:458-463`); `android-python-stdlib` from `android/agent-app/src/main/assets/python314.zip` (`:464-469`).

**`build-native-git` (`:471-540`)**
- load versions `:477-485`; NDK `:486-490`; cache `.cache/native-git` keyed on GIT*/CURL/MBEDTLS/ZLIB/CA dates (`:491-495`).
- `./scripts/build-native-git.sh` with `NDK_HOME` (`:496-501`).
- Assert 16 KB and bionic-only NEEDED: checks `libaragent_git.so`, `libaragent_git_https.so`, `assets/cacert.pem`; `check-16kb-elf.sh` on both; allowed NEEDED list `" libc.so libdl.so libm.so liblog.so "`; every NEEDED must be in list (`:502-526`).
- Uploads `android-native-git` (two ELFs) (`:527-534`) and `android-git-cacert` (`assets/cacert.pem`) (`:535-540`).

**`license-audit` (`:542-960`)**
- Job env `RUSTUP_TOOLCHAIN: stable` (`:547-548`), load versions `:551-559`; install `cargo-deny@0.20.2,cargo-about@0.8.2` via `taiki-e/install-action@v2` (`:560-563`); cache advisory DB/registry (`:564-573`); install Go `go-version: ${{ env.GO_VERSION }}` with cache `router-android/go.sum` (`:574-578`).
- `cargo deny check` (`:579-580`); `cargo about generate --fail --locked --workspace --all-features --format json --output-file target/about/licenses.json` (`:581-586`); fetch CPython `v3.14.11/LICENSE` and QuickJS `v0.18.0/LICENSE` (`:587-598`); fetch Git `v${GIT_VERSION}/COPYING`, curl `curl-${GIT_CURL_VERSION dots→underscores}/COPYING`, mbedtls tag, zlib `v${GIT_ZLIB_VERSION}/LICENSE`, `cacert-${GIT_CA_BUNDLE_DATE}.pem`, Mozilla MPL 2.0 text; verifies non-empty + CA sha256 (`:599-629`).
- `prepare-cpa.sh` (`:630-631`); `cd router-android`, `go mod download`, `go mod verify`, grep CLIProxyAPI/v8 in `go.mod`, test `assets/management.html`, `test -f go.sum`, `go list -deps -json . > $GITHUB_WORKSPACE/target/about/go-packages.json` (`:632-645`).
- Panel sha256 pin verification: prefer `assets/management.html.sha256`, fallback `managementPanelSHA256` in Go; compare `sha256sum management.html` (`:646-669`). Current computed hash equals pin `d072c8...`; `assets.go:20` version v1.29.5, `assets.go:23` hash, `assets/management.html.sha256:1` same hash [verified via sha256sum].
- Assemble notices step `:670-938`, greps `:939-954`, upload `:955-960` (§7).

**`android-unit-tests` (`:962-1035`)**
- checkout `:970-972`; `python3 scripts/gen-protocol-dto.py --check` (`:973-974`); JDK 21 (`:975-979`); SDK cache 37.1/build-tools 37.0.0 (`:980-987`); sdkmanager license/install logic (`:988-1002`).
- Gradle setup (`:1003-1007`); `./gradlew --no-daemon --build-cache --stacktrace :agent-app:testDebugUnitTest :core:chat-ui:testDebugUnitTest :core:router-ui:testDebugUnitTest :core:ui:testDebugUnitTest :core:json:testDebugUnitTest` (`:1008-1018`).
- Android lint: `:agent-app:lintDebug`, `:core:ui:lintDebug`, `:core:chat-ui:lintDebug`, `:core:router-ui:lintDebug`, `:core:json:lintDebug`, `:core:router-bridge:lintDebug` (`:1019-1029`).
- Legacy compile `-PincludeLegacy=true :core:native:assembleDebug` (`:1030-1035`).

**`agent-apk` (`:1037-1211`)**
- needs `:1039`; JDK/Gradle/Rust setup `:1047-1098`; build `libaragent_android.so`:
  - RUSTFLAGS `-C link-arg=-Wl,-z,max-page-size=16384` (`:1102`); NDK clang/ar env; `cargo build --profile android-apk --locked -p aragent-android --target aarch64-linux-android` (`:1113`); copies to `dist-agent/libaragent_android.so`, strips with `llvm-strip`, `check-16kb-elf.sh` (`:1114-1120`).
- Downloads artifacts: `android-router-lib` → `native-libs` (`:1121-1125`); `android-native-eval` → `native-eval-libs` (`:1126-1130`); `android-python-stdlib` → `native-eval-libs/python-stdlib` (`:1131-1135`); `android-native-git` → `native-git-libs` (`:1136-1140`); `android-git-cacert` → `native-git-libs/cacert` (`:1141-1145`).
- Assemble release APK step `:1146-1179` copies libs/assets into `android/agent-app/src/main/jniLibs/arm64-v8a` and `assets/`, chmods 0755 on libs and gradlew, runs `./gradlew --no-daemon --build-cache --stacktrace :agent-app:assembleRelease` (`:1146-1179`). Details §9.
- Verify APKs `:1180-1203`: finds release APK, `unzip -l`, loops required entries `lib/arm64-v8a/{libaragent_android.so,librouter.so,libaragent_py.so,libaragent_qjs.so,libpython3.14.so,libaragent_git.so,libaragent_git_https.so}`, `assets/python314.zip`, `assets/cacert.pem`, `classes.dex`; writes `.sha256` sidecar; **APK size logging line 1203** = `ls -lh "$RELEASE_APK" && stat -c 'APK bytes: %s' "$RELEASE_APK"` (no threshold/fail condition, informational).
- Upload `agent-apk` path `android/agent-app/build/outputs/apk/release/*.apk` and `*.sha256` (`:1204-1211`).

### 3.2 `docs-lint.yml` (41 lines)

- Name `docs-lint` (`:1`); triggers `push` to `main` and `pull_request` to `main` with identical `paths`: `docs/**`, `*.md`, `.github/scripts/check-docs.py`, `scripts/enumerate-contracts.py`, `crates/aragent-engine/src/engine.rs`, `crates/aragent-engine/src/tools/**`, `.github/workflows/docs-lint.yml` (`:3-23`); `workflow_dispatch` (`:24`); `permissions: contents: read` (`:26-27`).
- One job `docs-lint` (name `docs lint`, ubuntu-24.04, timeout 5) (`:29-33`); steps: checkout@v7 with `persist-credentials: false` (`:35-37`); `python3 .github/scripts/check-docs.py` (`:38-39`); `python3 scripts/enumerate-contracts.py --check` (`:40-41`).
- No `continue-on-error`; both commands gate the job.

### 3.3 CI shared toolchain pins (`.github/versions.env`)

Loaded by every job's "Load shared toolchain versions" step and by `.github/actions/setup-rust/action.yml:36-39,49-62`.

```text
.github/versions.env:
6:  RUST_TOOLCHAIN=nightly-2026-08-08
7:  NDK_VERSION=r27c
8:  ANDROID_API=24
9:  GO_VERSION=1.26.10
14: GIT_VERSION=2.98.0
15: GIT_SHA256=e47d8a27b093a7f1c3bb7dd0b11af9a9f187b14b62349033f45e7e3c7ad15725
16: GIT_CURL_VERSION=8.24.0
17: GIT_CURL_SHA256=fc2186817a3966cc99567da5d7284bcd5ed0538d654a634f666ebeeeebe4b174
18: GIT_MBEDTLS_VERSION=3.6.8
19: GIT_MBEDTLS_SHA256=bc54b818e87f49c0b3281dd85d24adaede0e63b4e822e3fbd49c005a38b9595b
20: GIT_ZLIB_VERSION=1.4
21: GIT_ZLIB_SHA256=02dd159783677a749c04adbdd02b55b8a2bcc7e054f51b76b549199a916ad584
22: GIT_CA_BUNDLE_DATE=2026-12-03
23: GIT_CA_BUNDLE_SHA256=e356a5219f234da64b8589947e3a6f1ed9fc0906358c8d354d804bf3c0ff2f12
```

- `.github/actions/setup-rust/action.yml` is a composite action: inputs `toolchain` (required), `target`, `rustup-cache-suffix` (required), `cargo-cache-key` (required), `cache-workspace-crates` default `"false"`, `with-nextest` default `"false"`, `ndk-version` default `""`, `with-ndk-cache` default `"false"`, `versions-file` default `.github/versions.env`; output `ndk-path`; loads versions (`:49-62`), caches rustup, installs toolchain/target, installs nextest via `taiki-e/install-action@v2.91.5`, optional NDK cache/install `nttld/setup-ndk@v1.6.0`, cargo cache via `Swatinem/rust-cache@v2` (`:63-116`).
- Android SDK pinned by workflow to platform `android-37.1`, build-tools `37.0.0`, cache key `...-android-sdk-37.1-bt-37.0.0-v2` (`android-apk.yml:980-987,1061-1068`).
- JDK 21 temurin everywhere (`:149-153`, `:975-979`, `:1056-1060`); Gradle `gradle/actions/setup-gradle@v6` (`:1003-1007`, `:1084-1088`) with `cache-read-only` on fork PRs and `cache-cleanup: on-success`.

### 3.4 `continue-on-error` states

- **None** in `.github/workflows/android-apk.yml` or `.github/workflows/docs-lint.yml` (`grep -rn continue-on-error .github` returned no matches).
- `rust-lint` is described as "Report-only first rollout" by comment (`android-apk.yml:112`) but its job has no `continue-on-error`; it simply isn't in `agent-apk.needs`.
- `kotlin-lint` comment says gating since `32801670` (`:143-144`); no `continue-on-error`, not in `agent-apk.needs`, but job failure fails the workflow run.

---

## 4. Scripts inventory

### 4.1 Complete list

| Path | Kind | Purpose / summary | Anchors |
|---|---|---|---|
| `scripts/gen-protocol-dto.py` | Python 704 lines | Generates Kotlin DTOs from engine protocol/domain Rust source; `--check` drift gate | `scripts/gen-protocol-dto.py:1-27,39-107,572-700` |
| `scripts/enumerate-contracts.py` | Python 408 lines | Verifies `docs/contracts/*.md` enumerate dispatch methods & builtin tools and schema extraction invariants; `--check` | `scripts/enumerate-contracts.py:1-48,198-277,325-405` |
| `scripts/build-native-git.sh` | bash 389 lines | Builds bionic git + git-remote-http + CA bundle for APK (D83) | `scripts/build-native-git.sh:1-389` |
| `scripts/e2e-runtime-smoke.py` | Python 574 lines | Offline E2E smoke for `arag`: R9 migration/R11 doctor, R10 REPL retry/SIGINT/unknown outcome, TUI Alt+R; in-process SSE server, isolated HOME/PTYs | `scripts/e2e-runtime-smoke.py:1-6,172-540,549-570` |
| `scripts/live-9router-smoke.py` | Python 618 lines | Live validation of `arag` against real 9Router; 10 checks (coding roundtrip, SQLite durability, resume, export/import, subagent, ast_grep, trust lifecycle, memory FTS5, BashPolicy deny, migration, stdio MCP filesystem) | `scripts/live-9router-smoke.py:1-3,163-183,239-273,549-610` |
| `scripts/standalone-smoke.py` | Python 439 lines | Offline standalone `arag` smoke: local OpenAI fixture, print mode, streamed `read` tool call roundtrip, asserts final payload | `scripts/standalone-smoke.py:1-15,308-435` |
| `scripts/security-scan-home-harness.sh` | bash 649 lines | Black-box CLI harness for native security scan pipeline; isolated HOME + localhost mock; asserts output files/provenance/redaction/store/journal + negative `--no-tools`/`security.enabled:false` cases. Invoked by `crates/aragent/tests/security_scan_runtime_harness.rs` | `scripts/security-scan-home-harness.sh:1-28,524-649` |
| `.github/scripts/check-docs.py` | Python 222 lines | Docs corpus layout/frontmatter/link/spec-ref/README-index validator | `.github/scripts/check-docs.py:1-8,19-35,49-220` |
| `.github/scripts/check-16kb-elf.sh` | bash 41 lines | Validates aarch64 ELF PT_LOAD `p_align` multiples of 0x4000 | `.github/scripts/check-16kb-elf.sh:1-41` |
| `router-android/scripts/prepare-cpa.sh` | bash 120 lines | Materializes pinned CLIProxyAPI into ignored `.cpa-src`, applies patches, optional plugin shim build | `router-android/scripts/prepare-cpa.sh:1-120` (see §8) |
| `router-android/scripts/build-opencode-plugin.sh` | bash 82 lines | Builds cpa-opencode-go v0.4.3 c-shared plugin for android/arm64 into `router-android/embed/cpa-opencode-go.so` | `router-android/scripts/build-opencode-plugin.sh:1-82` (see §8) |

Workflow references to scripts: `android-apk.yml:79-81` (py_compile gen-protocol-dto/enumerate-contracts/check-docs), `:210,236,631` (`prepare-cpa.sh`), `:237` (`build-opencode-plugin.sh`), `:248-252,369,438,450,512-513,1119-1120` (`check-16kb-elf.sh`), `:501` (`build-native-git.sh`), `:974` (`gen-protocol-dto.py --check`); `docs-lint.yml:39,41` (`check-docs.py`, `enumerate-contracts.py --check`). The three smoke scripts (`e2e-runtime-smoke.py`, `live-9router-smoke.py`, `standalone-smoke.py`) and `security-scan-home-harness.sh` are **not referenced by GitHub workflows** (grep of all workflows). `security-scan-home-harness.sh` is referenced by its Rust test (`scripts/security-scan-home-harness.sh:26-28`). `gen-protocol-dto.py` / `enumerate-contracts.py` are not smoke scripts; they are drift gates.

### 4.2 `scripts/gen-protocol-dto.py` — inputs, outputs, check mode

- Docstring (`:1-27`): parses `*Params`/`*Result` structs in `crates/aragent-engine/src/protocol.rs` in declaration order, plus nested structs and tagged/unit enums referenced from `crates/aragent-engine/src/domain.rs`; emits `@Serializable` data/sealed classes to `android/agent-app/src/main/kotlin/dev/aragent/agent/ProtocolDtos.kt`. Methods with no params struct intentionally absent (`session.list`, `models.list` ignore params in `engine.rs` dispatch; `:12-14`). snake_case wire → camelCase Kotlin property with `@SerialName`; serde `rename`/`rename_all` honored; aliases `TurnId`/`SessionId`/`EventId` → `String`; unknown types fall back to `JsonElement` (`:16-20`). Usage: `python3 scripts/gen-protocol-dto.py` (rewrite) or `--check` (exit 1 on drift) (`:22-24`); stdlib only, deterministic (`:26`).
- Paths (`:38-52`): `ROOT=parent.parent`, `PROTOCOL_RS=ROOT/crates/aragent-engine/src/protocol.rs`, `DOMAIN_RS=ROOT/crates/aragent-engine/src/domain.rs`, `OUTPUT=ROOT/android/agent-app/src/main/kotlin/dev/aragent/agent/ProtocolDtos.kt`.
- Mapping constants: `PRIMITIVES` (`:54-72`), `DEFAULTS` (`:74-81`), `ALIASES` (`:83-88`), `ENUM_NAMES={"ErrorCode","TurnStatus","MessageRole","TimelineItem","AgentEvent"}` and `ENUM_ROOTS=("TimelineItem","AgentEvent")` (`:90-93`), hand-maintained `FIELD_SERIALIZERS` for `SessionSnapshot.timeline` and `SessionStatusResult.running/active/matched` (`:95-107`), Kotlin keyword escaping (`:109-120`).
- Generation (`:572-660`): parses protocol/domain structs; filters names ending `Params`/`Result` (`:576-579`); parses whitelisted enums; discovers nested structs/enums transitively in first-use order (`:583-613`); renders nested structs/enums then params/results (`:615-634`); imports only needed serialization imports; header says generated by script with source/regenerate/check lines (`:647-659`).
- Check mode (`main` `:663-700`): argparse `--check` `action="store_true"` (`:665-669`); regenerates; if check and output missing → error exit 1 (`:673-679`); if byte-equal → `OK: ... up to date` exit 0 (`:680-683`); else unified diff to stderr + hint + exit 1 (`:684-696`). Default writes file atomically-ish via `write_text`, creates parent (`:697-700`).
- CI invocation: `android-unit-tests` step `python3 scripts/gen-protocol-dto.py --check` (`android-apk.yml:973-974`); py_compile in agent-engine-tests (`:75-84`).

### 4.3 `scripts/enumerate-contracts.py` — what it verifies now

Docstring (`:1-48`) and code:
- **Ground truth methods**: string-literal match arms of `AppHost::execute` dispatch in `crates/aragent-engine/src/engine.rs` (declaration order), via `ARM_RE` matching `"namespace.method" =>` (`:4-9`, `:61-67`; `ground_truth_methods` earlier; fields constants `:57-100`). Scanned from `docs/contracts/*.md`; doc methods are dotted tokens in code spans or table rows, filtered by known dispatch namespaces, excluding `FILE_SUFFIXES` and `EVENT_NAMES` (`:19-33`, `:278-322`).
- **Ground truth tools**: registration order of `default_registry()` in `crates/aragent-engine/src/tools/mod.rs`, mapped from `Arc::new(XxxTool)` to wire name via `impl Tool ... fn name()` literal (`:10-13`; regex `REGISTRY_RE`/`IMPL_TOOL_RE`/`FN_NAME_RE`; `tool_wire_names`/`ground_truth_tools`).
- **Method schema extraction + invariants** (`ground_truth_method_schemas` `:198-242`): isolates dispatch `match method { ... }` bounded by `other =>`; for each arm finds `parse_params::<T>` or `let params: T = parse_params(` (`PARSE_PARAMS_RE`, `:73`); parses `protocol.rs` `pub struct` fields (`STRUCT_RE`/`FIELD_RE`, `:75-78`) and computes `all_fields` and `required_fields` = fields that are not `Option<...>` and have no preceding `#[serde(... default ...)]` (`:213-229`). In main (`:353-359`), schema errors if a method lacks schema extraction, or if extracted params fields are empty except `session.list`/`models.list`.
- **Tool schema extraction + invariants** (`ground_truth_tool_schemas` `:245-277`, `SCHEMA_FN_RE` `:79`): for each `tools/*.rs` `impl Tool`, parses `fn schema() -> Value { ... }`; finds `"properties": { ... }` and top-level property keys at 4-tab indent (`PROP_KEY_RE` `:80`, `:263-268`); finds top-level `"required": [...]` (`REQ_TOP_RE` `:81`, `:269-270`); **required key missing from properties is an extraction error** (`:271-275`). In main (`:359-365`), schema errors if tool lacks schema extraction or has zero top-level properties except `think`.
- **Documented-name checks** (`:325-405`): drift = undocumented methods (dispatch but absent docs) + undocumented tools (registry but absent docs) + documented-but-absent methods (docs namespace token, not in dispatch) + documented-but-absent tools (table first-cell single-token candidates not in registry) + schema invariant errors (`:349-372`). Prints counts and sections (`:374-399`). Exit codes: extraction error returns **2** (`:339-341`; no contract docs also returns 2 `:343-346`); drift returns 1 only with `--check`, else 0 (`:401-405`); clean returns 0 (`:404-405`).
- Doc-string limits: method namespace must be a dispatch namespace, so a documented-but-absent method in a brand-new namespace is not caught, while ground-truth method in a new namespace is (`:19-27`). Tools documented-but-absent only from table first-cell single tokens because bare code spans are ambiguous (`:28-33`).
- **Not checked by this script**: field-level docs-vs-schema diff; it computes schema maps and validates extraction/invariants, but does not compare field lists documented in markdown to Rust struct fields. Also does not validate semantics of prose contracts or source-vs-contract behavior outside the two Rust sites (`:39-44`).
- CI: `docs-lint.yml:40-41` runs `--check`; py_compile in `android-apk.yml:80`.

### 4.4 `.github/scripts/check-docs.py` — location facts and rules

- **Location**: `.github/scripts/check-docs.py` (222 lines), **not** `scripts/check-docs.py`. `REPO = Path(__file__).resolve().parents[2]` → repo root from `.github/scripts/` (`:19`); `DOCS = REPO/"docs"`, `README = DOCS/"README.md"` (`:20-21`). Invoked by `docs-lint.yml:38-39`; compiled in `android-apk.yml:75-84` (`python3 -m py_compile ... .github/scripts/check-docs.py`). Docstring says stdlib only, run from repo root, exits non-zero and prints every problem (`:1-8`).
- Constants (`:23-35`): `ALLOWED_DIRS=("architecture","contracts","decisions","status","archive","specs")`; `INDEXED_DIRS=("architecture","contracts","decisions","status","specs")`; `KINDS={"status","decision","architecture","contract","archive","index"}`; `STATUSES={"active","historical","superseded","draft"}`; `DOMAINS={"core","android","router","runtime","security","cross-platform","meta"}`; `FRONTMATTER_KEYS=("title","kind","status","date","updated","domain")`; regex `LINK_RE`, `FENCE_RE`, `SCHEME_RE`, `DATE_RE`, `SPEC_DOCS_RE`.
- Frontmatter (`parse_frontmatter` `:49-74`; `check_frontmatter` `:76-105`): requires file start `---\n` and closing `\n---\n` (errors otherwise); parses simple `key: value` (strips surrounding double quotes only; ignores blank/`#` lines; no PyYAML); requires all six `FRONTMATTER_KEYS` present; `title` non-empty; `kind`/`status`/`domain` must be in allowed sets; `date`/`updated` must match `^\d{4}-\d{2}-\d{2}$` and be valid ISO dates.
- Layout (`check_layout` `:107-123`): requires `docs/README.md` exists; every other docs markdown must be exactly `docs/<dir>/<name>.md` with dir in `ALLOWED_DIRS`; rejects `docs/superpowers/` existence.
- Links (`check_links` `:153-159`, `resolve_link` `:129-151`, `strip_code` `:125-127`): strips fenced code blocks (`FENCE_RE`), finds markdown links `[...](target ...)`; skips anchors `#`, `//`, and URI schemes (`http:`, `https:`, `mailto:`, `file:` etc via `SCHEME_RE`); resolves relative to source file; if resolved path escapes repo → note `link outside repository skipped` and ignores; otherwise local target must exist. Also checks root `README.md` links (`main` `:186-220` approx, `:190-195`).
- Specs references (`check_specs_refs` `:161-171`): scans `specs/` files with suffixes `.md/.yaml/.yml`; regex `docs/[A-Za-z0-9_./-]+\.md`; every referenced docs file must exist.
- README index (`check_readme_index` `:173-184`): every `docs/<INDEXED_DIR>/<name>.md` token must appear in `docs/README.md` (all docs under indexed dirs; archive excluded from index check).
- Main (`:186-220`): reads all `docs/**/*.md`; runs frontmatter checks, link checks, layout, index, root README, specs refs; prints notes and errors; exit 1 on errors, else prints `docs lint OK: N docs, ...` exit 0.

### 4.5 `.github/scripts/check-16kb-elf.sh` — exact rules (`:1-41`)

- `set -euo pipefail`; requires at least 2 CLI args `<llvm-readelf> <so-path>...` else usage + exit 2 (`:2-7`); first arg is readelf, rest are ELF paths (`:9-10`).
- For each path (`:12-40`):
  1. `file -b "$so" | grep -q 'ELF 64-bit.*aarch64'` else `FAIL: ... is not aarch64 ELF` exit 1 (`:13-14`).
  2. `"$READELF" -h "$so" | grep -q 'AArch64'` else `FAIL: ... machine is not AArch64` exit 1 (`:15-16`).
  3. `"$READELF" -l --wide "$so"` piped to awk (`:17-38`): converts last field of each `LOAD` line (hex, strips optional `0x`) to integer; sets `seen=1`; requires `align >= 16384` and `align % 16384 == 0`, else prints `FAIL: ... PT_LOAD Align ..., expected a positive multiple of 0x4000: <line>` and `bad=1`; in END if no `LOAD` → `FAIL: ... has no PT_LOAD segments` exit 1; if any bad exit 1.
  4. Prints `OK: $so PT_LOAD segments are positive multiples of 0x4000` and dumps `READELF -l --wide | grep 'LOAD'` to stderr (`:39-40`).

### 4.6 `scripts/build-native-git.sh` — versions, Mbed TLS, outputs

- Header (`:1-25`) design D83: outputs staged into Gradle source sets:
  - `android/agent-app/src/main/jniLibs/arm64-v8a/libaragent_git.so` (`:5`)
  - `android/agent-app/src/main/jniLibs/arm64-v8a/libaragent_git_https.so` (`:6`)
  - `android/agent-app/src/main/assets/cacert.pem` (`:7`)
  - Git (GPL-2.0) ships as separate executable, never linked into app/Rust/Go; pins in `.github/versions.env`; reproducible build (fixed NDK API/compiler, `-ffile-prefix-map`, `--build-id=none`, `SOURCE_DATE_EPOCH=0`) (`:9-13`).
  - libcurl statically linked against **mbedTLS** (GPL-2.0-or-later selected from dual `Apache-2.0 OR GPL-2.0-or-later`, for compatibility with GPLv2-only git) and zlib (Zlib), so shipped ELFs need only bionic system libs (no third-party `.so`) (`:14-17`).
  - Both ELFs use `-Wl,-z,max-page-size=16384` for Android 15+ 16 KB pages (`:18`); CA bundle extracted as `assets/cacert.pem` and exported as `GIT_SSL_CAINFO` by GitProvisioning (`:19-20`); no tokens/credentials in build/env/URLs/logs (`:21-22`).
- Version loading (`:28-66`): reads `.github/versions.env` (or `NATIVE_GIT_VERSIONS_FILE`), loads exactly `GIT_VERSION|GIT_SHA256|GIT_CURL_VERSION|GIT_CURL_SHA256|GIT_MBEDTLS_VERSION|GIT_MBEDTLS_SHA256|GIT_ZLIB_VERSION|GIT_ZLIB_SHA256|GIT_CA_BUNDLE_DATE|GIT_CA_BUNDLE_SHA256` (`:41-47`); verifies all present and SHA-256 vars are lowercase 64 hex (`:50-66`). Pins from `.github/versions.env`: Git 2.98.0, curl 8.24.0, mbedTLS 3.6.8, zlib 1.4, CA bundle 2026-12-03 (`versions.env:14-23`).
- Toolchain/host requirements: NDK via `NDK_HOME`/`ANDROID_NDK_HOME` (`:68-72`), host tools `curl cmake make tar sha256sum` (`:73-78`), `API` default 24, target `aarch64-linux-android`, `BUILD_TRIPLE` default `x86_64-pc-linux-gnu`, `NDK_HOST_TAG` default `linux-x86_64`, NDK tools clang/llvm-ar/ranlib/nm/strip must exist, CMake NDK toolchain must exist (`:80-99`). Env determinism `LC_ALL=C`, `TZ=UTC`, `SOURCE_DATE_EPOCH=0`, `umask 022` (`:101-104`); `JOBS` default `nproc || 2`; cache dir `.cache/native-git`, outputs default JNI/assets (`:106-110`); temp work dir/trap cleanup (`:112-113`); flags `LIB_CFLAGS=-O2 -fPIC -fno-ident -ffile-prefix-map=...`, `EXE_CFLAGS=-O2 -fPIE ...`, `PAGE_LDFLAGS=-Wl,-z,max-page-size=16384 -Wl,--build-id=none` (`:117-119`).
- `fetch_source` verifies cached file sha256, downloads with curl retry 3, re-checks sha256, rejects mismatch (`:121-142`); fetch URLs: kernel.org git tar.xz, curl.se download curl tar.xz, GitHub Mbed-TLS release tar.bz2, zlib.net/fossils tar.gz, curl.se/ca cacert PEM (`:144-160`).
- **Mbed TLS build** (`:162-193`): extracted from `mbedtls-${GIT_MBEDTLS_VERSION}.tar.bz2`; CMake Android toolchain, `ANDROID_ABI=arm64-v8a`, `ANDROID_PLATFORM=android-${API}`, `ANDROID_SUPPORT_FLEXIBLE_PAGE_SIZES=ON`, Release, PIC on, `CMAKE_C_FLAGS=$LIB_CFLAGS`, `CMAKE_C_FLAGS_RELEASE="-O2 -DNDEBUG"`, `CMAKE_EXE_LINKER_FLAGS="$PAGE_LDFLAGS -pie"`, install prefix, `ENABLE_PROGRAMS=OFF`, `ENABLE_TESTING=OFF`, `GEN_FILES=OFF`, `MBEDTLS_FATAL_WARNINGS=OFF`, `USE_SHARED_MBEDTLS_LIBRARY=OFF`, `USE_STATIC_MBEDTLS_LIBRARY=ON`; installs and asserts `libmbedtls.a`, `libmbedx509.a`, `libmbedcrypto.a` present. **Status:** pinned 3.6.8; license selection GPL-2.0-or-later (D83 `architecture-decisions.md:503`); static-only, no third-party shared lib; consumed by static curl.
- zlib build (`:195-210`): static `./configure --static --prefix=...`, `make libz.a`, install; asserts `libz.a`.
- libcurl build (`:212-279`): static, HTTP(S) only via mbedTLS+zlib; extensive `--disable-*`/`--without-*` including `--without-openssl --without-gnutls --without-wolfssl --without-rustls --with-mbedtls=... --with-zlib=... --without-ca-bundle --without-ca-path --without-ca-fallback` (`:224-272`); `make install`; asserts `libcurl.a`. Also writes a `curl-config` shim returning static link flags `-L$PREFIX/lib -lcurl -lmbedtls -lmbedx509 -lmbedcrypto -lz -lm` (`:281-295`).
- git build (`:297-361`): writes Bionic API-24 `pthread_setcancelstate` no-op shim header (`:300-312`); configure `--host=$TARGET --prefix=/ --with-curl --without-openssl --without-expat --without-iconv --without-tcltk --without-libpcre2 --with-zlib=$PREFIX`, `CURL_CONFIG` shim, `NO_GETTEXT/NO_ICONV/NO_TCLTK/NO_PERL/NO_PYTHON/NO_EXPAT/NO_OPENSSL/NO_RUST=YesPlease`, `CSPRNG_METHOD=arc4random`, targets `git git-remote-http` (`:314-361`).
- Staging/outputs (`:363-389`): asserts built binaries exist; copies `git` → `$JNI_OUT/libaragent_git.so`, `git-remote-http` → `$JNI_OUT/libaragent_git_https.so`; `llvm-strip --strip-unneeded`; chmod 0755; checks every NEEDED is in `libc.so libdl.so libm.so liblog.so` (`:373-382`); copies CA PEM to `$ASSETS_OUT/cacert.pem` chmod 0644, non-empty (`:384-386`); final echo `build-native-git: staged` + `ls -lh` of three outputs (`:388-389`). CI repeats 16 KB + bionic-only NEEDED gates (`android-apk.yml:502-526`).

### 4.7 Other scripts (behavior + CLI)

- `scripts/e2e-runtime-smoke.py`: docstring says offline E2E smoke for `arag` R9/R11/R10, in-process OpenAI-compatible SSE server, isolated HOME/PTYs, zero external network/credentials (`:1-6`). Default binary: `ARAG_BIN`, newest `~/.cache/rust-agent-artifacts/*/arag`, `target/debug/arag`, else `arag` (`:29-45`). Tests: `test_r9_migration_and_r11_doctor` (`:172-301`), `test_r10_repl_retry_sigint` (`:304-373`), `test_r10_repl_retry_unknown_outcome` (`:376-476`), `test_r10_tui_alt_r` (`:479-546`). CLI `--binary`, `--timeout` (default 60.0), `--skip-doctor-readonly`; requires executable binary; prints `ALL OFFLINE E2E RUNTIME SMOKE CHECKS PASSED` and returns 0 (`:549-570`). Pass markers at `:298,367,471,540`. Not wired into GitHub workflow.
- `scripts/live-9router-smoke.py`: live validation of `arag` against real 9Router (`:1-3`); default binary from `ARAG_BIN`, newest cached artifact, `which arag`, or cached `45906993418/arag` (`:18-32`); args `--binary`, `--model` default `9router/cx/gpt-5.6-luna`, `--secondary-model` default `9router/ocg/deepseek-v4.1-flash`, `--keep`, `--no-isolate-home`, `--require-mcp-fs` (`:163-183`). Sets up synthetic Rust crate + git repo, isolated config/home, runs checks 1–10 with pass markers (`:239-273,288,309,361,399,433,464,483,538,549,608`); success message `ALL LIVE 9ROUTER + ARTIFACT VALIDATIONS PASSED` (`:610`). Not wired into GitHub workflow; requires live 9Router/credentials (not run here, UNVERIFIED).
- `scripts/standalone-smoke.py`: docstring says local OpenAI-compatible fixture server, throwaway config, real CLI print mode; fixture streams `read` tool call, receives result, streams final answer; no external network/credentials (`:1-15`). `--binary` default `target/debug/arag`; `--timeout` default 120.0 (`:308-321`); validates binary executable (`:323-333`), starts `FixtureServer` on `127.0.0.1:0` (`:335-338`), builds isolated env + command with `-p --mode text --cwd ... --model fixture/smoke-model --tools read --no-session ... --max-time 60s` (`:340-375`); checks `check_requests(server.state)` + `EXPECTED_FINAL` in stdout (`:401-412`); prints `standalone-smoke: PASS` or diagnostics (`:414-435`). Not wired into GitHub workflow.
- `scripts/security-scan-home-harness.sh`: header describes required `OMP_BIN`, isolated `$HOME`, deterministic localhost mock provider; flow preflight → seed OAuth row into `agent.db` → start restricted scan session → mock calls `security_publish` → root polls status → reads `security://scans/<id>/findings` → validates finding (`:1-28`). Guardrails refuse symlink/non-empty root, isolate env, create dirs (`:30-88`). Assertions include CLI exit 0, plan/scan/verdict markers, output files `findings.json/report.md/results.sarif/provenance.json/scan.json`, SARIF rule `rust/unsafe-deref`, no email/token in provenance, store scan committed, published session file/journal consistency (`:547-600`); negative cases `--no-tools` no `security_scan` mount (`:602-617`) and `security.enabled:false` with explicit `--tools security_scan` must fail naming the setting (`:619-636`); prints `security harness passed` (`:649`). Invoked by `crates/aragent/tests/security_scan_runtime_harness.rs` per header (`:26-28`).

---

## 5. `docs/contracts/*.md` inventory

All three files have valid YAML frontmatter matching `check-docs.py` rules. `docs-lint.yml` runs `check-docs.py` on the whole docs corpus and `enumerate-contracts.py --check` across all `docs/contracts/*.md` (glob in script `:288`).

| File | Frontmatter (title/kind/status/date/updated/domain) | What contract covers | Checked by | Anchors |
|---|---|---|---|---|
| `docs/contracts/execution-contract.md` (219 lines) | title Russian "Исполнение: контракт runtime (активная поверхность + историческое предложение)"; `kind: contract`; `status: active`; date 2026-11-06; updated 2026-12-27; `domain: runtime` | Runtime execution contract: historical proposal parts (call/tool admission, long-running work, shell/FS, writes/integration, recovery, donor slices) PLUS active section "Протокол движка и встроенные инструменты (фактическая поверхность)" enumerating active methods + builtin tools; PR 2.3 edit details, PR 2.4 hooks/TTSR/compaction details; proof requirements. Status note says active Android contour section is the current contract confirmed by code and `scripts/enumerate-contracts.py --check`; legacy frozen. | **`scripts/enumerate-contracts.py --check`** (method/tool enumeration + schema extraction invariants): active table `:79-118` names 15 methods / 15 tools; script doc says source of truth `engine.rs`/`tools/mod.rs`; `execution-contract.md:81` explicitly says drift is fixed in code/table, not report. Also `check-docs.py` (layout/frontmatter/links). | frontmatter `:1-8`; status note `:12-14`; sections `:16,20,32,40,50,58,69,79,120,155,216`; active tables `:83-99` (methods) and `:101-118` (tools); explicit checker statement `:81` |
| `docs/contracts/provider-mcp-contract.md` (74 lines) | title "Provider/MCP: контракт интеграции"; `kind: contract`; `status: draft`; date 2026-11-06; updated 2026-12-23; `domain: router` | Provider/MCP integration contract: current target (OpenAI-compatible only, endpoint+model identity, etc.), provider flow/assembler/error/retry/attachments, MCP lifecycle + trust/budgets/names/resources/roots/sampling/cancel, historical rmcp facts and updates (Streamable HTTP rmcp migration commits, redirects ban, 64 KiB HTTP error limit, reqwest 0.13 vs transitive 0.12.28, UnknownOutcome behavior), transfer scope, test checklist. Header says implementation proposal, not new accepted defaults. | **`scripts/check-docs.py`** only (structure/frontmatter/links). `enumerate-contracts.py` scans this file for any dotted method names/tool table tokens but the file is not a source-surface enumeration, and no dedicated source checker references it (grep of scripts found no filename reference; enumerate uses glob but only validates names against dispatch/registry). | frontmatter/content `:1-8,10-14`; sections `:16,20,34,65,72`; reqwest 0.12.28 note `:53`; rmcp 3.9.0 fact `:49`; test checklist `:72-74` |
| `docs/contracts/cross-os-exec-pipeline.md` (111 lines) | title "Кросс-платформенный пайплайн изоляции и запуска команд (`pi-sys`)"; `kind: contract`; `status: draft`; date 2026-11-27; updated 2026-12-23; `domain: cross-platform` | Cross-OS exec/isolation pipeline proposal: factual code base (`ToolScheduler::run_single`, `ProcessBackend`, `LazyProcessBackend`, etc.), 7-stage pipeline S0→S6, platform matrix (Linux/Docker/Termux/Android APK/macOS/Windows with containment, fallbacks, license boundaries), minimal `crates/pi-sys` Rust interface sketch (`Caps`, `ExecPlan`, `ExecOutcome`, `run`/`run_bounded`), integration rules. Marked proposal, not normative until encoded in decisions. | **`scripts/check-docs.py`** only (layout/frontmatter/links). No dedicated source-checker reference in scripts (grep found none); enumerate scans for protocol method/tool tokens only, not this contract's APIs. | frontmatter/content `:1-8,10-13`; sections `:19,32,55,68`; platform matrix `:55-66`; Rust sketch `:68-111` |

Index: `docs/README.md:45-47` lists all three contracts with roles. `docs/README.md` itself is `kind: index`, frontmatter `:1-8`; readme index role `:39-53`.

Note on active surface inventory (useful for contract changes; `docs/contracts/execution-contract.md:83-118`):
- Methods documented (15, declaration order): `session.list`, `session.create`, `session.open`, `session.status`, `session.delete`, `session.rename`, `session.fork`, `session.rewind`, `turn.prompt`, `turn.cancel`, `queue.list`, `queue.drop`, `approval.respond`, `ask.respond`, `models.list` (`:85-99`).
- Builtin tools documented (**14**, registration order): `read`, `write`, `edit`, `apply_patch`, `bash`, `glob`, `grep`, `ast_grep`, `todo`, `think`, `web_search`, `ask`, `ast_edit`, `eval` (`:105-118`; table rows at `:105,106,107,108,109,110,111,112,113,114,115,116,117,118`). `enumerate-contracts.py` derives the exact live count from `default_registry()`; do not assume the table count equals the code count without running the script. Method table rows = 15 (`:85-99`). The script prints actual counts at runtime.

---

## 6. `deny.toml` + `about.toml` license policy and CI audit commands

### 6.1 `deny.toml` (79 lines; observed checksum-free config)

- Header: cargo-deny **0.20.2**; `targets=[]` evaluates every target-specific dependency in `Cargo.lock`; `all-features=true` (`deny.toml:1-5`).
- `[advisories] version=2`, `yanked="deny"`, `ignore` list 7 RUSTSEC IDs with reasons (`deny.toml:7-22`):
  - `RUSTSEC-2026-0543` chrono unmaintained (`:12`)
  - `RUSTSEC-2024-0436` paste transitive macro (`:14`)
  - `RUSTSEC-2026-0459` bundled SQLite `<3.54.0` -wal page-size bug, major rusqlite 0.33→0.41 upgrade tracked separately; aragent opens local 0700/0600 SQLite DBs (`:15-16`)
  - `RUSTSEC-2026-0444` astral-tl via html-to-markdown-rs 3.19 (`:18`)
  - `RUSTSEC-2025-0141` bincode 1.3.3 via syntect 5.3 (`:19`)
  - `RUSTSEC-2024-0320` yaml-rust 0.4.5 via syntect 5.3 (`:20`)
  - `RUSTSEC-2026-0192` ttf-parser 0.25.1 via pdf-inspector 1.27 (`:21`)
- `[licenses] version=2`: `include-dev=true`, `include-build=true`, `unused-allowed-license="deny"`, `unused-license-exception="deny"`, `confidence-threshold=0.8` (`:24-30`). Comment: cargo-deny evaluates SPDX expressions existentially across OR and conjunctively across AND (`:31-33`).
- **Allow list** (`:34-48`, 12): `0BSD`, `Apache-2.0`, `Apache-2.0 WITH LLVM-exception`, `BSD-2-Clause`, `BSD-3-Clause`, `BSL-1.0`, `CC0-1.0`, `CDLA-Permissive-2.0`, `ISC`, `MIT`, `Unicode-3.0`, `Zlib`. Comment `:49-52` maps each to a reachable crate in current lock (0BSD/adler2, BSL-1.0/xxhash-rust, CC0-1.0/notify, CDLA/webpki roots, Unicode-3.0/icu+fixed_decimal, Zlib/zlib-rs+foldhash) and says strict unused rule removes stale allowances.
- **Exceptions** (`:53-62`, package-scoped): `terminfo@0.9.0` WTFPL (via vendored brush-core unix terminals) `:55`; `uluru@3.1.0` MPL-2.0 (via gix→gix-pack) `:59`; `option-ext@0.2.0` MPL-2.0 (via fastembed→hf-hub→dirs) `:61`. Comment says no copyleft globally accepted; package-scoped only.
- **Clarify** (`:64-71`): `tree-sitter-graphql@0.1.0` has no SPDX in Cargo.toml; `expression="MIT"`, `license-files = [{path="LICENSE", hash=0xda88ff2a}]`.
- **Sources** (`:73-79`): `unknown-registry="deny"`, `unknown-git="deny"`, `allow-registry=["https://github.com/rust-lang/crates.io-index"]`, `allow-git=[]`; comment says `brush-core`/`rmcp` are `[patch.crates-io]` path overrides, not registry/git sources; path deps bypass sources and are audited in-tree.

### 6.2 `about.toml` (41 lines; cargo-about 0.8.2)

- Header: cargo-about 0.8.2 resolves OR expressions in priority order; generated notice chooses a permissive branch where one exists; cargo-deny clarifications retain AND obligations (`about.toml:1-3`).
- `accepted` list (`:4-18`, 12): `MIT`, `Apache-2.0`, `Apache-2.0 WITH LLVM-exception`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Unicode-3.0`, `Zlib`, `0BSD`, `BSL-1.0`, `CC0-1.0`, `CDLA-Permissive-2.0` — same set as deny allow list, ordered per priority.
- Package-scoped sections: `[terminfo] accepted=["WTFPL"]` `:22-24`; `[uluru] accepted=["MPL-2.0"]` `:26-29`; `[option-ext] accepted=["MPL-2.0"]` `:31-34`; comment says no copyleft globally accepted (`:20`).
- `[tree-sitter-graphql.clarify] license="MIT"` + files path `LICENSE` checksum `5ea7d9...` (`:36-41`).

### 6.3 GPL / D83 stance

- `docs/decisions/architecture-decisions.md:499-503` (`### D83. GPL-кандидаты и лицензионные обязательства`):
  - User permitted considering GPL components with obligations checked, without prior exclusion; before porting source, linking, or including in distribution, check license compatibility and source-distribution obligations; this is not automatic selection of own product license nor general donor compatibility conclusion; external execution / separate binary inclusion are distinguished (`:501`, line truncated in read but start confirmed).
  - Native git implementation (`PR 2.5, WP-4`) (`:503`): separate bionic ELF **GPL-2.0-only git 2.98.0**, built by public `scripts/build-native-git.sh`, pins+SHA-256 in `.github/versions.env`, zlib from `zlib.net/fossils/` as stable source, statically linked with libcurl + mbedTLS + zlib, no third-party `.so`; NEEDED only bionic `libc/libdl/libm/liblog` (gate in script + CI), checked by `check-16kb-elf.sh`; **Mbed TLS dual license: GPL-2.0-or-later selected** for compatibility with GPLv2-only git (Apache-2.0 with patent-termination incompatible with GPLv2).
- `scripts/build-native-git.sh:1-22,162-193` repeats this design and enforces bionic-only NEEDED (`:373-382`).
- Rust dependency policy (`deny.toml`) has **no GPL/AGPL/MPL** in global allow; MPL exceptions only for `uluru` and `option-ext`; `terminfo` WTFPL exception. `about.toml` same permissive accepted list + same package overrides.
- Go modules in router-android get a separate strict D83 gate in the notices assembler: every non-main module must ship a LICEN*/COPYING*/NOTICE*/COPYRIGHT*/UNLICENSE* file and no unapproved copyleft text may appear. `GO_LICENSE_WAIVERS=()` and `COPYLEFT_EXEMPT=()` are empty (no waivers/exemptions currently) (`android-apk.yml:798-860`); copyleft text detection matches `GNU AFFERO GENERAL PUBLIC LICENSE` (AGPL), `SERVER SIDE PUBLIC LICENSE` (SSPL), `GNU GENERAL PUBLIC LICENSE` (GPL) (`:805-813`); missing module dir/license or copyleft causes `SystemExit` failure (`:850-860`). Go modules audited via `go list -deps -json .` etc.
- Native git GPL binary + Mbed TLS GPL-2.0-or-later license texts are included in APK notices (`android-apk.yml:734-747`) and gated by greps (`:945-949`).

### 6.4 Audit commands used in CI

Line anchors in `android-apk.yml`:
- Tool installs: `cargo-deny@0.20.2,cargo-about@0.8.2` (`:560-563`).
- `cargo deny check` (`:579-580`).
- `cargo about generate --fail --locked --workspace --all-features --format json --output-file target/about/licenses.json` (`:581-586`).
- License fetches with `curl -fsSL --retry 3 --retry-delay 5` and non-empty checks + `sha256sum -c` for CA (`:587-629`).
- `./router-android/scripts/prepare-cpa.sh` (`:630-631`).
- `go mod download`; `go mod verify`; grep `github.com/router-for-me/CLIProxyAPI/v8` in `go.mod`; test `assets/management.html`; `test -f go.sum`; `go list -deps -json . > $GITHUB_WORKSPACE/target/about/go-packages.json` (`:632-645`).
- `sha256sum management.html` compared with pinned `assets/management.html.sha256` or Go `managementPanelSHA256` (`:646-669`).
- Other repository gates (not license tools but audited gates): `cargo fmt ... --check` (`:134-135`), `cargo clippy --locked ... --all-targets` (`:136-137`), `check-docs.py`, `enumerate-contracts.py --check`, `gen-protocol-dto.py --check`, `check-16kb-elf.sh`, `go test ./...`, `go test ... TestOpenAIModelsIncludeMetadataPassthrough`, Gradle unit tests/lint.
- Notice assembly `python3 - <<'PY'` inline (`:670-938`) + 16 content greps (`:939-954`).

---

## 7. `THIRD-PARTY-NOTICES.apk.txt`

### 7.1 Generation location and mechanics

- **Generated in CI workflow, not by a repository script**: inline Python heredoc in `license-audit` job step `Assemble THIRD-PARTY-NOTICES.apk.txt` (`android-apk.yml:670-938`). There is no `scripts/` file for this; the root tracked `THIRD-PARTY-NOTICES.txt` is a different file (`git ls-files`).
- Output path `THIRD-PARTY-NOTICES.apk.txt` at repo root (`:679`, written `:937`), `test -s` at `:939`; uploaded as artifact `android-apk-notices` (`:955-960`). It is not committed in this tree (`git ls-files` only lists `THIRD-PARTY-NOTICES.txt`) and is **not copied into APK assets** in `agent-apk` (no download/copy of `android-apk-notices` in `:1121-1179`; only separate upload artifact).
- Script reads env vars `GIT_VERSION`, `GIT_CURL_VERSION`, `GIT_MBEDTLS_VERSION`, `GIT_ZLIB_VERSION`, `GIT_CA_BUNDLE_DATE` (`:683-687`); writes sections with `rule(title)` (78 `=` lines) (`:691-692`).

### 7.2 Inputs (every source)

| Input | Produced/fetched by | Used for | Anchors |
|---|---|---|---|
| `LICENSE` | repo root | project license MIT section | `:710-711` |
| `crates/vendor/rmcp/LICENSE` | vendored crate | `Vendored rmcp 3.9.0: Apache-2.0` | `:713-714` |
| `crates/vendor/brush-core/LICENSE` | vendored crate | `Vendored brush-core 0.5.0: MIT` | `:716-717` |
| `crates/pi-builtins/LICENSE` | repo | in-tree third-party builtins attribution | `:719-720` |
| `crates/pi-shell/NOTICE` | repo | in-tree shell minimizer attribution | `:722-723` |
| `crates/pi-agent/src/utok/data/LICENSE.ctok` | repo | in-tree ctok tokenizer attribution | `:725-726` |
| `target/about/licenses.json` | `cargo about generate ... --format json` (`:581-586`) | dependency license overview + license texts/attribution | `:678-681,909-935` |
| `target/about/python-LICENSE.txt` | fetched `https://raw.githubusercontent.com/python/cpython/v3.14.11/LICENSE` (`:591-593`) | `Bundled CPython 3.14.11 for Android: PSF-2.0` | `:728-729` |
| `target/about/quickjs-ng-LICENSE.txt` | fetched `https://raw.githubusercontent.com/quickjs-ng/quickjs/v0.18.0/LICENSE` (`:594-596`) | `Bundled QuickJS-NG v0.18.0: MIT` | `:731-732` |
| `target/about/git-COPYING.txt` | fetched `git/git/v${GIT_VERSION}/COPYING` (`:604-606`) | `Bundled native git ${GIT_VERSION}: GPL-2.0 (separate executable; scripts/build-native-git.sh)` | `:734-738` |
| `target/about/curl-COPYING.txt` | fetched `curl/curl/curl-${GIT_CURL_VERSION with .→_}/COPYING` (`:603,607-609`) | `Bundled libcurl ${GIT_CURL_VERSION}: curl License` | `:740-741` |
| `target/about/mbedtls-LICENSE.txt` | fetched `Mbed-TLS/mbedtls/mbedtls-${GIT_MBEDTLS_VERSION}/LICENSE` (`:610-612`) | `Bundled Mbed TLS ${GIT_MBEDTLS_VERSION}: GPL-2.0-or-later (dual Apache-2.0 OR GPL-2.0-or-later; GPL-2.0-or-later selected for GPLv2-only git)` | `:743-747` |
| `target/about/zlib-LICENSE.txt` | fetched `madler/zlib/v${GIT_ZLIB_VERSION}/LICENSE` (`:613-615`) | `Bundled zlib ${GIT_ZLIB_VERSION}: Zlib` | `:749-750` |
| `target/about/cacert.pem` | fetched `https://curl.se/ca/cacert-${GIT_CA_BUNDLE_DATE}.pem` (`:616-618`), SHA-256 verified against `GIT_CA_BUNDLE_SHA256` (`:628-629`) | CA bundle header lines starting `##` + MPL-2.0 text | `:752-764` |
| `target/about/mpl-2.0.txt` | fetched `https://www.mozilla.org/media/MPL/2.0/index.txt` (`:619-621`) | MPL-2.0 license text | `:764` |
| `target/about/go-packages.json` | `go list -deps -json .` from router-android (`:643-645`) | Go module license audit section | `:766-860` |
| `router-android/plugin-licenses/cpa-opencode-go-LICENSE.txt` | repo | `Embedded router plugin cpa-opencode-go v0.4.3: MIT` | `:862-863` |
| `router-android/plugin-licenses/apix-LICENSE.txt` | repo | `Embedded router plugin dependency dillonzq/apix v0.4.0: MIT` | `:865-866` |
| inline management panel text | hard-coded in workflow | `Bundled router management panel: Cli-Proxy-API-Management-Center v1.29.5 (MIT)` + bundled frontend dependency names + offline/loopback note | `:868-907` |
| `target/about/licenses.json` overview/licenses | same | `Dependency license overview` section and `License texts and attribution` section (each license item with source path, used_by sorted list, text) | `:909-935` |

### 7.3 Go module license gate inside assembler

- Parses `target/about/go-packages.json` as stream of JSON objects (not array); dedupes modules by `module["Path"]`, skips stdlib without `.Module` (`:766-781`).
- Finds license files in module dir with case-insensitive filename prefixes `("LICEN","COPYING","NOTICE","COPYRIGHT","UNLICENSE")` (`:783-796`).
- `GO_LICENSE_WAIVERS=()` and `COPYLEFT_EXEMPT=()` (empty) (`:798-801`); for each non-main module: resolves `Replace` module if present; if no Dir or no license files → records missing and appends `(MISSING MODULE DIRECTORY)` / `(MISSING LICENSE FILE)`; for each license file, appends `-- <name>:` + text and checks copyleft family; unexempted copyleft records error (`:815-848`). Missing → `FAIL: Go modules ship no LICEN*/...` + review/waiver message (`:850-855`); copyleft → `FAIL: unapproved copyleft Go module license; review and exempt explicitly:` (`:856-860`).
- For cpa-opencode-go/apix/management panel, hard-coded attribution MIT texts appended (`:862-907`).
- Required-content greps (`:939-954`, exact 16):

| # | Grep assertion (must match in file) | Anchor |
|---:|---|---|
| 1 | `CLIProxyAPI` | `:940` |
| 2 | `Cli-Proxy-API-Management-Center v1.29.5` | `:941` |
| 3 | `Bundled CPython 3.14.11 for Android: PSF-2.0` | `:942` |
| 4 | `Python Software Foundation` (case-insensitive `-qi`) | `:943` |
| 5 | `Bundled QuickJS-NG v0.18.0: MIT` | `:944` |
| 6 | `Bundled native git ${GIT_VERSION}: GPL-2.0` | `:945` |
| 7 | `GNU GENERAL PUBLIC LICENSE` | `:946` |
| 8 | `Bundled libcurl ${GIT_CURL_VERSION}: curl License` | `:947` |
| 9 | `COPYRIGHT AND PERMISSION NOTICE` | `:948` |
| 10 | `Bundled Mbed TLS ${GIT_MBEDTLS_VERSION}: GPL-2.0-or-later` | `:949` |
| 11 | `Apache License` | `:950` |
| 12 | `Bundled zlib ${GIT_ZLIB_VERSION}: Zlib` | `:951` |
| 13 | `Jean-loup Gailly` | `:952` |
| 14 | `Bundled CA bundle (curl.se cacert-${GIT_CA_BUNDLE_DATE}, MPL-2.0)` | `:953` |
| 15 | `Mozilla Public License Version 2.0` | `:954` |

Lines 940-954 inclusive are **15** grep assertions (one per line); row numbers above match the file order; `test -s` at `:939` precedes them. No grep lines exist between `:954` and upload at `:955`.

---

## 8. `router-android/`

### 8.1 Directory structure (excluding ignored generated `.cpa-src/`)

```
router-android/
  .gitignore                      # ignores /.cpa-src/ (generated by prepare-cpa.sh)
  assets.go                       # embeds assets/management.html; version + sha256 pin
  assets/management.html           # bundled panel (4051439 B per ls)
  assets/management.html.sha256    # pinned sha256 (d072c8...)
  ca.go                           # platform-neutral TLS/HTTP bootstrap; cert pool/fallback roots; DNS fallback helpers
  ca_android.go                   # Android cert dirs + bootstrapAndroid
  ca_test.go                      # 212-line cert pool/DNS/dialer/panel tests
  cabi.go                         # cgo C ABI exports + required main()
  embed/.gitkeep                  # only tracked file in embed/; build-opencode-plugin.sh generates embed/cpa-opencode-go.so (not git-ignored; currently absent locally)
  go.mod / go.sum                 # module, CPA v8.1.38, moego alpha.6, deps
  jni_android.c                   # JNI bridge (librouter.so on Android)
  log.go                          # router logrus/logcat/redaction helpers
  log_android.go                  # android logcat writer
  log_stub.go                     # non-android stderr writer
  opencode_plugin.go              # embedded plugin gating/injection/extraction
  opencode_plugin_embed_android.go# //go:embed embed/cpa-opencode-go.so (android)
  opencode_plugin_embed_stub.go   # nil plugin binary (non-android)
  patches/cpa/*.patch             # 0001..0007 Android patches to CLIProxyAPI
  plugin-licenses/*.txt           # cpa-opencode-go + apix license texts
  router.go                       # 1303-line core runtime/config/HTTP/plugin-enablement
  router_test.go                  # 1330-line Go tests
  scripts/prepare-cpa.sh          # clone pinned CPA via go mod download, copy .cpa-src, apply patches, build shim
  scripts/build-opencode-plugin.sh# build cpa-opencode-go v0.4.3 c-shared .so
```

`router-android/.gitignore:1-2`: `# Generated by scripts/prepare-cpa.sh; never commit the patched upstream tree.` / `/.cpa-src/`. Current tree has `.cpa-src/` materialized locally (ignored); no `plugin_shim_android_arm64` binary present locally; `embed/cpa-opencode-go.so` not present locally (only `.gitkeep`), both are built in CI (`android-apk.yml:236-237,251-252`).

### 8.2 Go entry points / ABI / JNI

- `router-android/router.go` has **no `func main`**; package main is driven via C ABI/JNI. `func main() {}` is required by `-buildmode=c-shared` at `router-android/cabi.go:46-48`.
- C ABI exports (in `cabi.go:1-44`, build tag `cgo`):
  - `StartRouter(configJSON *C.char) *C.char` → `startRouterPayload(C.GoString(configJSON))`; caller frees with `FreeCString`; never returns NULL (`cabi.go:11-18`).
  - `StopRouter() C.int` → `stopRouterPayload()`; 0 stopped incl. not running, -1 timeout (`cabi.go:20-26`).
  - `RouterStatus() *C.char` → `routerStatusPayload()` (`cabi.go:28-34`).
  - `FreeCString(*C.char)` (`cabi.go:36-44`).
- JNI C bridge `router-android/jni_android.c:1-150`: `#include <jni.h>`, extern C ABI functions (`:13-16`), modified-UTF8 conversion of Go JSON (replaces 4-byte/invalid with `?`) (`:41-114`), JNI exports `Java_dev_aragent_core_nativebridge_RouterJni_nativeStartRouter` (`:128-136`), `...nativeStopRouter` (`:138-144`), `...nativeRouterStatus` (`:146-150`); log tag `AragentRouter` (`:12`). Compiled into `librouter.so` on Android per header (`:3-5`).
- `router.go` lifecycle state machine: states `stopped/starting/running/stopping` (`:55-60`); `startRouterPayload` returns JSON always (never nil/panic; `:233-235`), handles concurrent start/already-running/different-config/stale plugin key restart (`:236-303`), resolves input (`:305`), prepares state dir/panel/merge/persist/env (`:309-321`), platform bootstrap warning (`:323-327`), readiness nonce + panel session token (`:328-335`), builds CLIProxyAPI service via `cliproxy.NewBuilder().WithConfig(cfg).WithConfigPath(<stateDir>/config.yaml).WithServerOptions(WithMiddleware(panelSessionMiddleware, stripIsWebUIMiddleware), WithRouterConfigurator(...ready nonce route...)).Build()` (`:337-351`), starts `svc.Run(ctx)` goroutine (`:376-383`), waits ready (`waitForReady`, `:384-390`), verifies loopback listeners (`:391-397`), starts OAuth forwarders (`:399`), commits running/status (`:401-421`).
- `stopRouterPayload` starts at `:497`; `routerStatusPayload`/`statusLocked` `:585-618`; `waitDone` `:632-647`; `newReadyNonce` 16 random bytes hex `:668-674`.

### 8.3 Config build & hardening (`parseStartInput`, `enforceConfig`, persistence)

- Input accepted (`parseStartInput` `router.go:676-751`): either envelope JSON `{stateDir, port, fallbackDNS, config, openCodeKey?}` (`startEnvelope` `:76-82`) or bare CLIProxyAPI config JSON/YAML; config text parsed by `sdkconfig.ParseConfigBytes` after `injectOpenCodeGoPluginConfig` (`:723-731`); stateDir from envelope or `ROUTER_STATE_DIR` env (`:693`, `:31-33`), must be absolute (`:740-746`); `rawMgmtKey` extracted from YAML `remote-management.secret-key` before parse (`:681-685,725-727`); envelope `port` overrides `cfg.Port` if >0 (`:736-738`); `openCodeKey` in envelope applied via `applyEnvelopeOpenCodeKey`/`applyOpenCodeGoKey` (`:84-105,705-707`).
- `enforceConfig` (`:753-825`) hardening contract:
  - Host must be `127.0.0.1` (empty or exactly that) else error; sets `cfg.Host="127.0.0.1"` (`:757-761`).
  - Port must be 1..65535 (`:763-765`); `remote-management.secret-key` required (`:766-768`); sets `RemoteManagement.AllowRemote=false`, `DisableAutoUpdatePanel=true`, `DisableControlPanel=false` (`:769-771`).
  - Disables `Pprof.Enable`, `TLS.Enable`, `Discovery.Enabled` (`:773-777`); `RequestRetry=0` (`:779`).
  - Sets `AuthDir = <stateDir>/auth` (`:780`); `LoggingToFile = true` (`:781`).
  - Plugin dir: if empty or not absolute, `filepath.Join(stateDir,"plugins")` (`:782-784`). Plugin gate logic (`:785-809`): explicit gate off (`ARAGENT_OPENCODE_GO_PLUGIN=0`): disable plugin instance and remove extracted plugin binary if present; otherwise extract embedded `cpa-opencode-go.so` into plugins dir and if plugin enabled (env gate/API key/config) set instance enabled and `cfg.Plugins.Enabled=true` when extracted. `openCodeGoPluginPath` = `<pluginsDir>/android/arm64/cpa-opencode-go.so` (`opencode_plugin.go:69-73`); extraction atomic write 0700 (`opencode_plugin.go:92-134`).
  - `LogsMaxTotalSizeMB`: if `<=0 || >5`, set **5** (`router.go:810-812`). If a value 1..5 is supplied, it is preserved. Thus current effective max for default/invalid is 5 MB; hard upper clamp is 5.
  - Process env changes only after validation (`:814-823`): sets `WRITABLE_PATH = stateDir` (`:818`), `cliproxy.ApplyAndroidRuntimeTuning()` (`:819`), `cliproxy.ConfigureLogging(cfg)` (`:820`), `ensureRouterLogcatHook()` (`:823`).
- State dir prep `prepareStateDir` (`:827-842`): creates `<stateDir>` and subdirs `static`, `auth`, `logs`, `home`, `plugins`, `tmp` with mode 0700; returns error on failure.
- Management panel `ensureManagementPanel` (`:900-916`): reads `<stateDir>/static/management.html`; if read fails or bytes differ, writes atomically mode 0600, re-reads, and returns error if verification bytes still differ; `managementHTML` embedded from `assets/management.html` (`assets.go:9-15`), version `v1.29.5` (`assets.go:20`), SHA256 `d072c8...` (`assets.go:23`) matches `assets/management.html.sha256:1` (verified).
- Persist/merge: `mergeExistingConfig` (`:918-969`) preserves existing providers/aliases/API keys/plugin entries from `<stateDir>/config.yaml` and re-applies enforceConfig; `mergeAPIKeys` etc (`:952-969`); `persistConfig` marshals YAML to `<stateDir>/config.yaml` mode 0600 using `writeFileAtomic` (`:970-980`); `writeFileAtomic` creates temp `.tmp-*` in target dir, chmods, writes, Syncs, Closes, Renames (`:982-1014`).
- Process env `prepareProcessEnv` (`:844-863`): creates `<stateDir>/home` 0700, sets `HOME`, `WRITABLE_PATH`, sets `TMPDIR=<stateDir>/tmp` (saves/restores prior TMPDIR `:865-898`), sets `ANDROID_FALLBACK_DNS` or unsets if empty; comment notes plugin shim extraction/shadow copies kept out of `/data/local/tmp` (`:853-855`).
- Network bootstrap: `platformBootstrap` no-op baseline (`ca.go:23-25`), Android sets `bootstrapAndroid` in `init` (`ca_android.go:20-22`); Android cert dirs `/apex/com.android.conscrypt/cacerts`, `/system/etc/security/cacerts`, `/data/misc/user/0/cacerts-added` (`ca_android.go:8-18`), fallback to embedded Mozilla roots when no system anchor loads (`ca.go:47-80`), optional fallback DNS env (`ca_android.go:24-33`). CertPoolInfo surfaced in status (`router.go:613-616`, `ca.go:39-45`).
- OAuth callback forwarders: fixed localhost ports/provider/target list codex 1455, gemini 8085, anthropic 54545, antigravity 51121 (`router.go:62-74`); `startOAuthForwarders` binds `127.0.0.1` and optionally `[::1]` (`:1163-1205`), returns `callbackPortStatus`; readiness check requires nonce at `/_aragent_ready/<nonce>` (`:1231-1261`); loopback listener check parses `/proc/net/tcp{,6}` and rejects non-loopback LISTEN for port (`:1263-1303`).
- Middleware: `panelSessionMiddleware` (`:1044-1081`) issues HttpOnly panel session cookie for authenticated `GET /management.html`, rewrites/validates management API requests; `stripIsWebUIMiddleware` (`:1090-1152`) deletes `is_webui` query param, and on OAuth start paths (`isOAuthStartPath` `:1159-1161`) reads bounded OAuth request body (`maxOAuthBodyBytes=1<<20` `router.go:41`), strips JSON `is_webui` or rejects any surviving/non-JSON `is_webui` with HTTP 400 (comment `:1083-1089`; test `TestStripIsWebUIMiddlewareRemovesFlagOnly` `router_test.go:302`, encoded test `TestOAuthGateRejectsEncodedIsWebUI` `router_test.go:425`).
- OpenCode plugin config injection (`opencode_plugin.go`): env gate `ARAGENT_OPENCODE_GO_PLUGIN` (`:20-23`), API key env `OPENCODE_GO_API_KEY` (`:25-28`), env gate resolver (`:30-46`), config instance enabled (`:48-56`), overall enabled (`:58-67`), `extractOpenCodeGoPlugin` (`:92-134`), `injectOpenCodeGoPluginConfig` (`:136-247`): explicit `1` forces/adds plugin entry with `api-keys: [{value: "${OPENCODE_GO_API_KEY}"}]` and `enabled: true`; explicit `0` disables existing entry (keeps entry); unset with key adds missing entry but leaves existing alone; parse/marshal failure leaves input untouched (`:136-146`, `:147-247`).

### 8.4 Log paths and log flags (current values)

- Router sets **`cfg.LoggingToFile = true`** unconditionally (`router.go:781`) and **`cfg.LogsMaxTotalSizeMB = 5`** when incoming `<=0 || >5` (`router.go:810-812`). Default upstream config init has `LoggingToFile=false`, `LogsMaxTotalSizeMB=0` (`.cpa-src/internal/config/parse.go:67-68`), overridden by router.
- Log root: router sets env `WRITABLE_PATH = stateDir` before `cliproxy.ConfigureLogging(cfg)` (`router.go:816-821`). `cliProxy.ConfigureLogging` wrapper (`router-android/patches/cpa/0005-sdk-logging.patch:1-23` / `.cpa-src/sdk/cliproxy/logging.go:10-16`) calls `logging.ConfigureLogOutput(cfg)`. `ResolveLogDirectory` returns `filepath.Join(util.WritablePath(), "logs")` when `WRITABLE_PATH` set (`.cpa-src/internal/logging/global_logger.go:204-223`), so main log dir = **`<stateDir>/logs`**; `prepareStateDir` creates it 0700 (`router.go:832`). `ConfigureLogOutput` with `LoggingToFile=true` sets lumberjack logger filename **`<logDir>/main.log`**, `MaxSize: 10` (MB), `MaxBackups: 0`, `MaxAge: 0`, `Compress: false` (`.cpa-src/internal/logging/global_logger.go:225-263`); directory cleaner bounded by `LogsMaxTotalSizeMB` with `main.log` protected (`.cpa-src/internal/logging/global_logger.go:261`; patch comment `0005:10-13`). Note file logger path is generated in `.cpa-src` by upstream code + patch; the router patch comment says management log endpoints read same dir.
- Router's own logging (`router-android/log.go`): logrus standard logger level Debug (`:42-45`); on Android `routerDiscardStdoutStderr()==true` (`log_android.go:23-25`), sets logrus output discard and installs logcat hook (`log.go:46-54,58-75`); `emitRouterLog` redacts secrets with regexes for Bearer/management key/`sk-`/panel cookie (`log.go:29-32,93-104,126-132`); truncates to `maxLogBytes=3500` (`log.go:22,98-100`); logcat hook writes directly to logcat to avoid duplicate (`log.go:148-188`); log tag `AragentRouter` (`log.go:17`; JNI tag `jni_android.c:12`); non-Android writes stderr only for warn/error or `ARAGENT_LOGCAT` env (`log_stub.go:1-22`).
- Status payload includes state, baseUrl `http://127.0.0.1:<port>`, port, stateDir, panel version/sha, callbackPorts, certPool, warning/error (`router.go:139-150,591-617`); `openCodeKeyFingerprint` logs only sha256 first 4 bytes / absent (`router.go:221-231`), key never in logs/status (`:222-223`).

### 8.5 `go.mod` / `go.sum`

- `router-android/go.mod` lines `1-82`: module `github.com/router-for-me/rust-agent/router-android` (`:1`), `go 1.26.10` (`:3`), `require github.com/router-for-me/CLIProxyAPI/v8 v8.1.38` (`:5`), `replace github.com/router-for-me/CLIProxyAPI/v8 => ./.cpa-src` (`:7`). Direct requires (`:9-14`): `github.com/gin-gonic/gin v1.10.1`, `github.com/sirupsen/logrus v1.9.3`, `golang.org/x/crypto/x509roots/fallback v0.0.0-20261204221139-988db5b9fb6e`, `gopkg.in/yaml.v3 v3.0.1`. Indirect includes **`github.com/MoeForge/moego v0.1.0-alpha.6`** (`:18`) and many others (`:16-82`, e.g. `golang.org/x/crypto v0.58.0`, `wlynxg/anet v0.0.5`, `lumberjack.v2 v2.2.1`, `go.etcd.io/bbolt v1.5.0`).
- `go.sum` present (17621 B per ls). `router-android/scripts/prepare-cpa.sh:2` comment says materialize CLIProxyAPI `v8.1.38`; `prepare-cpa.sh:39-46` derives `VERSION` from `go.mod` unless `CPA_VERSION` env override; `:58-72` downloads module with `go mod download -json` outside module then copies dir to `router-android/.cpa-src`; `:84-100` applies `patches/cpa/*.patch` with `patch -p1 --batch --forward --no-backup-if-mismatch`; `:102-118` optionally compiles shim.

### 8.6 Patches `router-android/patches/cpa/` (7 files)

All tracked (`git ls-files`); applied in alphabetical order by `prepare-cpa.sh:84-100`. Patch filenames and one-line scope:

| Patch file | Scope (one line) | Files touched / anchors |
|---|---|---|
| `0001-android-pluginhost.patch` | Android pluginhost loader + out-of-process plugin shim source; excludes native v2 loader from android build tag; updates support/shadow/loader files | touches `internal/pluginhost/{host_callbacks_unix.go,loader_android.go,loader_android_arm64.go,loader_android_other.go,loader_unix.go,loader_unsupported.go,loader_v2_native.go,shadow.go,shadow_unix.go,shim/plugin_shim_android.c,support_cgo.go,support_nocgo.go}` (header paths `0001:1-...`; `loader_android_arm64.go` embeds `plugin_shim_android_arm64` at patch line ~789; `loader_v2_native.go` build tag changed; `plugin_shim_android.c` new file line 866+) |
| `0002-android-runtime.patch` | Android runtime tuning + Bionic DNS dialer/cache helpers under `internal/androidenv` | touches `internal/androidenv/{android.go,cache.go,dns_dialer.go,helpers.go,other.go}` (all new per patch headers) |
| `0003-android-config-store.patch` | Android config file atomic/lock handling and store git checkout Android variants | touches `internal/config/{config_file.go,config_file_android.go,config_file_flock.go,config_file_other.go,config_file_shared.go,config_file_unsupported.go}` and `internal/store/{git_checkout.go,git_checkout_android.go,git_checkout_other.go}` |
| `0004-management-local-password.patch` | Management auth allows local password path and registers management routes when local password set | `internal/api/handlers/management/handler.go` (`hasLocalPassword` line around 470 diff) + `internal/api/server_reload.go` |
| `0005-sdk-logging.patch` | Adds `sdk/cliproxy/logging.go` wrappers `ConfigureLogging(cfg)` -> `logging.ConfigureLogOutput(cfg)` and `ApplyAndroidRuntimeTuning()` -> `androidenv.ApplyRuntimeTuning()` (deliberately not `androidenv.Configure`) | `sdk/cliproxy/logging.go` (new file, patch lines 1-23) |
| `0006-models-metadata-passthrough.patch` | Pass optional `/v1/models` metadata through OpenAI handler and registry conversion for openai format: adds input/output modalities, thinking, reasoning and extra optional keys | `sdk/api/handlers/openai/openai_handlers.go` + `internal/registry/model_registry.go`; details §8.8 |
| `0007-models-metadata-registry-test.patch` | Adds registry test `TestOpenAIModelsIncludeMetadataPassthrough` covering patch 0006 metadata (`reasoning`, `thinking`, `input_modalities`, `output_modalities`) | new file `internal/registry/model_registry_metadata_test.go` (61 lines); tracked in git; current local `.cpa-src` also contains the applied file (`ls` 2060 B); CI runs this test (`android-apk.yml:216-220`). Test pass status **UNVERIFIED** (no local Go test run in this read-only task; CI job is the gate) |

- Patch 0001 current header check: `loader_v2_native.go` hunk at patch line 822+ (commit `fef1e586` added android exclusion per `docs/status/router-cpa-update-2026-12-27.md:31-39`; current patch applied in `.cpa-src` and CI builds with `GOOS=android`).
- `prepare-cpa.sh` shim build (`:102-118`): source `$dest/internal/pluginhost/shim/plugin_shim_android.c`; output `$dest/internal/pluginhost/plugin_shim_android_arm64`; build when `--build-shim` or `CC` set; uses `$CC` or `cc`/`clang`; command `-O2 -fPIE -pie -Wl,-z,max-page-size=16384 -o <out> <src> -ldl -pthread`; chmod 0755. CI sets NDK `CC`/`CXX` before `prepare-cpa.sh --build-shim` (`android-apk.yml:227-237`) and asserts 16 KB alignment on shim (`:244-252`).
- `0006` exact model metadata fields (current source in patch):
  - OpenAI handler (`router-android/patches/cpa/0006-models-metadata-passthrough.patch`, `openai_handlers.go` hunk; current generated source `.cpa-src/sdk/api/handlers/openai/openai_handlers.go:84-137`): always emits `id`, `object`; conditionally `created`, `owned_by` if present; conditionally `display_name`, `context_length`, `max_completion_tokens`, `max_context_length`; then loops keys `{"thinking","reasoning","input","input_modalities","output_modalities","modalities","cost","pricing","capabilities"}` and copies each if present. Absent fields stay absent (comment `0006:4-9` / source `:87-91`). Note `supported_parameters` is not in this filter passthrough list even though upstream registry `convertModelToMap` emits it (`model_registry.go:2401`).
  - Registry patch adds (`model_registry.go` hunk; current source lines `2403-2413`): if `SupportedInputModalities` non-empty -> `input_modalities` copy; if `SupportedOutputModalities` non-empty -> `output_modalities` copy; if `Thinking != nil` -> `thinking` = model.Thinking and `reasoning=true`; else if `ExplicitThinking` -> `reasoning=false`. (This commit `848abaec` added output modalities; surrounding tests in patch 0007 assert both arrays.)
  - Current `/v1/models` response envelope: `{"object":"list","data": filteredModels}` (`openai_handlers.go:140-143`); client_version query branch bypasses this filter and uses Codex catalog (`:66-82`, not patched by 0006).
- **`/v1/models` metadata emitted current state**: via patch 0006, the openai handler exposes `display_name`, `context_length`, `max_completion_tokens`, `max_context_length`, `thinking`, `reasoning`, `input`, `input_modalities`, `output_modalities`, `modalities`, `cost`, `pricing`, `capabilities` if the registry map contains them. The registry `convertModelToMap("openai")` visibly provides `display_name` (`model_registry.go:2383`), `context_length` (`:2392`), `max_context_length` (`:2395`), `max_completion_tokens` (`:2398`), `supported_parameters` (`:2401`), and patched `input_modalities`/`output_modalities`/`thinking`/`reasoning` (`:2403-2413`). No other code in repo emits those fields into the map, so fields like `cost`/`pricing`/`capabilities`/`input`/`modalities` are passthrough-capable but only present if upstream registry/model provider supplies them. `MODELREG` metadata also comes from cpa-opencode-go plugin `handleModels` fields (`display_name/context_length/max_completion_tokens/supported_input_modalities/supported_output_modalities/thinking`) (`external: ~/go/pkg/mod/github.com/dillonzq/cpa-opencode-go@v0.4.3/internal/plugin/plugin.go:462-488`); this plugin is outside repo module source (fetched module cache).
- `0007` test status: patch file tracked; commit `33fd0e00` message says "CPA registry test moves into patch 0007"; current local `.cpa-src/internal/registry/model_registry_metadata_test.go:1-61` exists with test body; `router-android/router_test.go` does not contain metadata test (grep showed none; test is in CPA registry). CI runs it only in `router-android` job (`android-apk.yml:216-220`). Whether it currently passes locally: **UNVERIFIED** (no Go execution performed by this task; CI is authoritative).

### 8.7 Plugin shim / embedded plugin build and version

- `router-android/scripts/build-opencode-plugin.sh`:
  - Header `:1-4`: builds community `cpa-opencode-go` plugin for android/arm64 c-shared `.so`; pinned `PLUGIN_VERSION=v0.4.3` and provenance commit `43a4c989d6c962740c05206be2f5a93cd62806fd` (tag v0.4.3) recorded but **not verified** (module zip carries no commit; integrity relies on `go mod download` checksum database with default GOPROXY/GOFLAGS/GOSUMDB; env overrides allowed) (`:4,10-11`).
  - Module `github.com/dillonzq/cpa-opencode-go` (`:13`), CPA module `github.com/router-for-me/CLIProxyAPI/v8` (`:14`), requires `.cpa-src` existing (`:22-25`); sets NDK clang CC/CXX if `NDK_HOME` and CC unset (`:27-32`); downloads module version via `go mod download -json` in temp outside module (`:34-53`), copies to temp workdir (`:55-60`), `go mod edit -replace "$CPA_MODULE=$CPA_SRC"` + `go mod tidy` (`:62-67`), builds with `GOOS=android GOARCH=arm64 CGO_ENABLED=1 go build -trimpath -buildmode=c-shared -ldflags="-s -w -checklinkname=0 -X github.com/dillonzq/cpa-opencode-go/internal/plugin.pluginVersion=$plugin_version_no_v" -o "$ROOT/embed/cpa-opencode-go.so" .` (`:69-80`). `plugin_version_no_v` = `0.4.3` (`:71`); upstream plugin default `pluginVersion = "0.0.0-dev"` overridden by ldflags (`external: .../internal/plugin/plugin.go:35-36`); `User-Agent` uses `cpa-opencode-go/<pluginVersion>` (`external: .../internal/plugin/hostbridge.go:341`).
  - Current repo has `router-android/embed/.gitkeep` only; `embed/cpa-opencode-go.so` is generated in CI (`android-apk.yml:237`) and asserted 16 KB aligned (`:244-252`). Embedding: `opencode_plugin_embed_android.go:1-8` `//go:embed embed/cpa-opencode-go.so` (`opencodePluginBinary`), stub nil for non-Android (`opencode_plugin_embed_stub.go:1-7`). `router-android/.gitignore` ignores only `.cpa-src`; `.so` not tracked in current git (`git ls-files` only `embed/.gitkeep`).
- **cpa-opencode-go version**: `v0.4.3` in `build-opencode-plugin.sh:4,10`; license text in `router-android/plugin-licenses/cpa-opencode-go-LICENSE.txt` and notices hardcode `v0.4.3` (`android-apk.yml:862`); dependency `dillonzq/apix v0.4.0` license in `plugin-licenses/apix-LICENSE.txt` and notices (`:865-866`). The recorded provenance commit `43a4c989d6c962740c05206be2f5a93cd62806fd` is explicitly marked unverified by script (`build-opencode-plugin.sh:4`).
- External plugin source facts (read from module cache `~/go/pkg/mod/github.com/dillonzq/cpa-opencode-go@v0.4.3`, outside repo; **external anchor**):
  - `go.mod`: module `github.com/dillonzq/cpa-opencode-go`, `go 1.26.10`, requires `github.com/dillonzq/apix v0.4.0`, `github.com/router-for-me/CLIProxyAPI/v8 v8.0.0`, `gopkg.in/yaml.v3 v3.0.1`, indirect `github.com/MoeForge/moego v0.1.0-alpha.1` (repo build replaces CPA with `.cpa-src`; alpha.1 in plugin go.mod is before replace/tidy by build script) (`external: ~/go/pkg/mod/.../go.mod:1-11`).
  - `handleModels` maps catalog record to `pluginapi.ModelInfo{ID, Object:"model", OwnedBy:ProviderID, DisplayName, Description, ContextLength, MaxCompletionTokens, SupportedInputModalities, SupportedOutputModalities, Thinking, UserDefined}`; empty catalog returns empty slice not error (`external: .../internal/plugin/plugin.go:462-489`).
  - Catalog raw model fields: `id`, `display_name`, `description`, `context_window`, `max_tokens`, `input_modalities`, `output_modalities`, `supported_reasoning_levels` (`effort`) (`external: .../internal/catalog/catalog.go:133-152`); modelmeta override YAML keys `display-name`, `description`, `max-context-length`, `max-tokens`, `input-modalities`, `output-modalities`, `thinking` (`external: .../internal/modelmeta/metadata.go:6-24`).

### 8.8 `reasoning_effort` / thinking-suffix handling facts

Four layers; cite each:

1. **Android Rust client → router request body** (`crates/aragent-android/src/router.rs`): `chat_request_body` builds JSON head `{model, stream:true, stream_options:{include_usage:true}, messages}`, splices cached tools and `tool_choice:"auto"`, then appends per-prompt optional fields in order `reasoning_effort` (from `request.thinking_level`) and `max_completion_tokens` only when `Some` (`router.rs:1280-1344`). Tests assert absent when None, key order after `tool_choice`/messages, JSON escaping, and byte-identical pre-field shape when both None (`router.rs:1685-1790`). This means the Android client sends OpenAI `reasoning_effort` in the body; it does not append a parenthesized model suffix here.
2. **CPA core `internal/thinking` suffix parsing** (generated `.cpa-src`, upstream behavior): `ParseSuffix` parses `model(value)` using last `(` and trailing `)` (`router-android/.cpa-src/internal/thinking/suffix.go:12-44`); `HasThinkingSuffix` uses `hasThinkingConfig(parseSuffixToConfigSilent(...))` (`:46-50`); `ParseNumericSuffix` accepts non-negative integer budget, leading zeros, rejects negative (`:52-89`); `ParseSpecialSuffix` maps case-insensitive `none`→ModeNone, `auto`/`-1`→ModeAuto (`:91-113`); `ParseLevelSuffix` accepts case-insensitive `minimal,low,medium,high,xhigh,max` (`:115-154`). CPA AGENTS doc says `ApplyThinking()` parses suffixes in `suffix.go`, "suffix overrides body", canonical `ThinkingConfig`, provider-specific applier (`router-android/.cpa-src/AGENTS.md:29`). (Generated tree is ignored/regenerated; anchors are to upstream files materialized by `prepare-cpa.sh`.)
3. **cpa-opencode-go plugin suffix handling**: plugin receives raw model ID from CPA for its own executor path and parses suffix itself (`external: .../internal/plugin/executor.go:69-78`); `resolveExecution` looks up stripped base model; if base not found but raw ID exists, keeps literal ID and clears suffix (`executor.go:74-88`); `resolvedExecution.suffix` carries suffix (`:40-52`); `handleModels`/executor routes use catalog record. `buildUpstreamBody` translates payload, strips superseded reasoning when suffix recognized, applies suffix control after translation with suffix priority over body, normalizes DeepSeek thinking (`external: .../internal/plugin/reasoning_suffix.go:10-38`); `applyReasoningSuffix` calls `reasoning.ApplySuffix(target, body, suffix)` (`:54-61`); tests cover suffix `(high)` overriding body `reasoning_effort:"low"`, `(auto)`/`(-1)` clearing effort, unknown suffix leaving body, Claude adaptive thinking/numeric suffix mapping, `(none)` disabling/dropping `reasoning_effort`, DeepSeek `none` conversion (`external: .../internal/plugin/reasoning_suffix_test.go:56-159,190-205,233-254`; `deepseek_thinking.go:18-36`). OpenAI chat integration test asserts `reasoning_effort:"high"` passes upstream (`integration_test.go:1058-1074`). Plugin README/config docs not needed; behavior source is module cache.
4. **Router-side config/plugin gate does not rewrite model IDs or reasoning fields**: `router-android/router.go` only injects/loads plugin config and `enforceConfig`; no `reasoning_effort`/suffix literal appears in `router-android/*.go` (grep of router-android repo Go files found none; only `.cpa-src` matches). Model picker metadata metadata flows from plugin → CPA registry → `/v1/models` patch 0006 (see §8.6).

### 8.9 Router tests inventory (`router_test.go` 1330 lines; `ca_test.go` 212 lines)

`router-android/router_test.go` functions (line anchors):
- `TestEnvelopeRejectsNonLoopbackHost` `:89`
- `TestEnvelopeRequiresSecretKey` `:104`
- `TestEnvelopeRequiresAbsoluteStateDir` `:112`
- `TestEnvelopeRejectsInvalidPort` `:120`
- `TestPersistedConfigEnforcesAndroidDefaults` `:130`
- `TestOAuthForwardHandlerRedirectsToLoopbackCallback` `:192`
- `TestStartStopServesOfflinePanelOnLoopback` `:213`
- `TestRouterStatusStoppedBeforeStart` `:290`
- `TestStripIsWebUIMiddlewareRemovesFlagOnly` `:302`
- `TestWaitForReadyRejectsForeignListener` `:336`
- `TestVerifyLoopbackListenersRejectsWildcard` `:356`
- `TestStopTimeoutMarksStoppedAndBlocksStart` `:382`
- `TestOAuthGateRejectsEncodedIsWebUI` `:425`
- `TestConcurrentStartStopDoesNotDeadlock` `:498`
- `TestFinishAbortedStartIgnoresStaleGeneration` `:539`
- `TestPanelSessionCookieExchange` `:563`
- `TestStartRouterCreatesMainLogAndServesLogs` `:631`
- `TestPrepareStateDirAndProcessEnv` `:708`
- `TestEnforceConfigSetsPluginsDirAndKeepsEnabled` `:744`
- `TestOpenCodeGoPluginGate` `:796`
- `TestExtractOpenCodeGoPlugin` `:883`
- `TestInjectOpenCodeGoPluginConfig` `:955`
- `TestMergeExistingConfigInjectsOpenCodeGoPlugin` `:1052`
- `TestParseStartInputEnvelopeOpenCodeKey` `:1085`
- `TestStartStopStartKeepsLocalAuth` `:1126`
- `TestStartRouterKeyChangeWhileRunningRestarts` `:1179`
- `TestMergeExistingConfigPreservesPluginsEnabled` `:1214`
- `TestRedactRouterLog` `:1258`
- `TestMergeExistingConfigPreservesProvidersAndEnforcesDefaults` `:1267`

`router-android/ca_test.go` tests: `TestCertPoolFromDirsLoadsHashedStore` `:49`, `TestCertPoolFromDirsFallsBackToEmbeddedRoots` `:68`, `TestParseDNSServersKeepsIPsOnly` `:81`, `TestDialWithFallbackOnlyRetriesDNSFailures` `:97`, `TestInstallHTTPTransportKeepsDialerWithoutFallback` `:132`, `TestManagementPanelIsPinnedAndSelfContained` `:166`, `TestManagementPanelSHAFileMatchesEmbedded` `:178`, `TestInstallHTTPTransportDoesNotStackDialers` `:195`. Note `router_test.go` has a test checking `/v1/models` unauthenticated 401 at line 249 (from grep; not metadata test).

### 8.10 Caveats / stale docs in router area

- `docs/status/router-cpa-update-2026-12-27.md:12-14` says worktree in progress/not committed; current `go.mod` and patch files are actually tracked/committed at current HEAD (latest relevant commits `848abaec`, `33fd0e00`). Treat this status doc as stale snapshot; `docs/status/router-cpa-update-2026-12-27.md:26-28,40-48` also describes six patches and registry unchanged — current tree has **7 patches** and patch 0006 changes registry/handler (see §8.6). Do not rely on old status text for current behavior.
- `router-android/router.go:63` and workflow header `android-apk.yml:9` retain stale `v8.1.17` references; actual pin `go.mod:5` is `v8.1.38`.
- `router-android/.cpa-src/` is generated and ignored; any line anchors under it reflect current local materialization and require `./router-android/scripts/prepare-cpa.sh` on a clean clone. **UNVERIFIED**: local build/test of router/shim/plugin not run.

---

## 9. Native packaging (CI staging, python314.zip, APK contents)

### 9.1 Staging into `agent-apk` (all paths from workflow)

`agent-apk` downloads artifacts into workspace dirs (`android-apk.yml:1121-1145`) and copies into Gradle source sets in `Assemble release APK` (`:1146-1179`):

| Destination in APK / source set | Source (CI job → artifact path) | Copy / assertions | Anchors |
|---|---|---|---|
| `jniLibs/arm64-v8a/libaragent_android.so` | built in `agent-apk` from `target/aarch64-linux-android/android-apk/libaragent_android.so` (`-p aragent-android`, profile android-apk); stripped; 16 KB checked before upload | source built `:1099-1120`; `cp dist-agent/libaragent_android.so` at `:1151`; chmod 0755 `:1175` | `android-apk.yml:1099-1120,1146-1179` |
| `jniLibs/arm64-v8a/librouter.so` | artifact `android-router-lib` (`router-android` job builds `dist-native/librouter.so` with Go c-shared, NDK CC/CXX, `-trimpath -buildmode=c-shared -ldflags="-s -w -checklinkname=0"`, then 16 KB check) | download `:1121-1125`; `cp native-libs/librouter.so` `:1152`; chmod 0755 `:1175` | `android-apk.yml:221-252,1121-1125,1152,1175` |
| `jniLibs/arm64-v8a/*.so*` eval libs | artifact `android-native-eval` from `android/agent-app/src/main/jniLibs/arm64-v8a/` after `build-native-eval` step; includes `libaragent_py.so`, `libaragent_qjs.so`, `libpython3.14*.so`, `lib*_python.so`, `libssl_python.so*`, `libcrypto_python.so*`, `libsqlite3*.so*`, `libffi*.so*`, flattened `lib-dynload/*.so` | download `:1126-1130`; `find native-eval-libs -maxdepth 1 -type f -name '*.so*' -exec cp -f {} "$jnilibs/" \;` `:1157-1158`; test `libaragent_py.so` and `libpython3.14.so` `:1159-1160`; chmod 0755 py/qjs `:1173` | `android-apk.yml:312-457,458-463,1126-1130,1157-1160,1173` |
| `jniLibs/arm64-v8a/libaragent_git.so`, `libaragent_git_https.so` | artifact `android-native-git` built by `scripts/build-native-git.sh` | download `:1136-1140`; cp/test `:1163-1166`; chmod 0755 `:1174` | `android-apk.yml:471-540,1136-1140,1163-1174` |
| `assets/python314.zip` | artifact `android-python-stdlib` from `build-native-eval` (`assets/python314.zip` staged there) | download into `native-eval-libs/python-stdlib` `:1131-1135`; cp to `assets/python314.zip` `:1168-1169` | `android-apk.yml:464-469,1131-1135,1168-1169` |
| `assets/cacert.pem` | artifact `android-git-cacert` from `build-native-git` (`assets/cacert.pem`) | download into `native-git-libs/cacert` `:1141-1145`; cp `:1170-1171`; test `:1172` | `android-apk.yml:535-540,1141-1145,1170-1172` |

### 9.2 `python314.zip` provenance step-by-step

1. Job env pins `PYTHON_ANDROID_VERSION=3.14.11` and `PYTHON_ANDROID_URL` to `https://www.python.org/ftp/python/3.14.11/python-3.14.11-aarch64-linux-android.tar.gz`; QuickJS `v0.18.0` URL (`android-apk.yml:264-268`).
2. Cache/download tarball at `.cache/python-android/python-3.14.11-aarch64-linux-android.tar.gz`; cache key `$runner.os-python-android-3.14.11-v1`; download uses curl retry 3 (`:285-298`). No cryptographic digest check in this step (observed).
3. Build step extracts tar to temp `PY_ROOT`; finds `lib/libpython3.14*.so*`; asserts `lib/python3.14/lib-dynload` exists; sets `JNI=android/agent-app/src/main/jniLibs/arm64-v8a`, `ASSETS=android/agent-app/src/main/assets`; copies `libpython3.14*.so*` to `$JNI` and ensures `libpython3.14.so` exists (copies found versioned name to unversioned if needed) (`:327-343`).
4. Copies CPython-built suffixed deps patterns `'lib*_python.so' 'libssl_python.so*' 'libcrypto_python.so*' 'libsqlite3*.so*' 'libffi*.so*'` from `$PY_PREFIX/lib` into `$JNI`; explicitly skips plain libssl/libcrypto; asserts `libcrypto_python.so*` and `libssl_python.so*` staged (`:344-357`); copies `lib-dynload/*.so` into `$JNI` (`:358-359`).
5. Strips source `lib-dynload` copies (`:360-363`), strips all `$JNI/*.so*` (`:365-367`), runs `check-16kb-elf.sh` on every `$JNI/*.so*` (`:368-369`).
6. Builds zip with Python inline (`:371-393`): root `$PY_PREFIX/lib/python3.14`; output `$ASSETS/python314.zip`; skip dirs `test`, `tkinter`, `idlelib`, `__pycache__`, `ensurepip`; skip `.pyc`/`.pyo`; `ZIP_DEFLATED compresslevel=9`; excludes dirs from walk; writes files preserving relative path from root.
7. Validates zip (`:394-417`): `test -s`; requires `os.py`, `encodings/__init__.py`, `json/__init__.py`; requires at least one `lib-dynload/*.so`; bans entries starting `test/`,`tkinter/`,`idlelib/`,`ensurepip/` or containing `__pycache__/`.
8. Uploads artifact `android-python-stdlib` (`:464-469`); `agent-apk` downloads and stages (`:1131-1135,1168-1169`); final APK verification checks `assets/python314.zip` entry (`:1195`).

Also in same build-native-eval step:
- QuickJS build: extracts `v0.18.0.tar.gz`; CMake Android toolchain arm64-v8a, platform API, `ANDROID_SUPPORT_FLEXIBLE_PAGE_SIZES=ON`, Release, PIC, `-O2 -fPIE`, linker `-Wl,-z,max-page-size=16384 -pie`, `QJS_ENABLE_INSTALL=OFF`, `QJS_BUILD_EXAMPLES=OFF`; builds target `qjs_exe`; copies `qjs` to `$JNI/libaragent_qjs.so`; strips; checks 16 KB (`:419-438`).
- Python argv launcher: NDK clang compiles `android/agent-app/src/main/cpp/aragent_py_launcher.c` to `$JNI/libaragent_py.so` with `-O2 -fPIE -pie -L$JNI -lpython3.14 -Wl,-rpath,'$ORIGIN' -Wl,-z,max-page-size=16384`; strips; checks NEEDED contains `libpython3.14.so` and `$ORIGIN`; 16 KB check (`:440-450`).
- staging assertions: chmod 0755 both launchers; count `*.so` >=5; logs `du -sh "$JNI" "$ASSETS/python314.zip"` and `ls -lh "$JNI"` (`:452-457`).

### 9.3 APK verification / contents / size logging

- `Verify Aragent APKs` (`android-apk.yml:1180-1203`) locates first `*.apk` under `android/agent-app/build/outputs/apk/release`, tests non-empty; `unzip -l` then required entry list: 7 `.so` under `lib/arm64-v8a/` (`libaragent_android.so`, `librouter.so`, `libaragent_py.so`, `libaragent_qjs.so`, `libpython3.14.so`, `libaragent_git.so`, `libaragent_git_https.so`), `assets/python314.zip`, `assets/cacert.pem`, `classes.dex`; writes `<apk>.sha256` sidecar; logs `ls -lh` and `stat -c 'APK bytes: %s'` (`:1187-1203`). No APK size threshold/gate; no printed full `unzip -l` summary (only loop grep).
- APK uploaded as artifact `agent-apk` with `*.apk` and `*.sha256` (`:1204-1211`).
- Other size logs: build-native-eval logs `du -sh "$JNI" "$ASSETS/python314.zip"` + `ls -lh "$JNI"` (`:456-457`); build-native-git logs `ls -lh` of git libs + cacert (`scripts/build-native-git.sh:388-389`). No `du` of APK, no budget check.
- Notice artifact `android-apk-notices` is uploaded separately (`:955-960`) and **not** copied into APK assets in this workflow (observed: no download/copy references in `agent-apk`). If an APK-embedded notices file is required, implementer must add staging; do not assume current workflow packs it.
- 16 KB alignment is gated at build time for: librouter.so + plugin shim + plugin .so (`:248-252`), every eval `$JNI/*.so*` (`:368-369`), qjs (`:438`), py launcher (`:450`), git libs (`:502-526,512-513`), agent `.so` (`:1119-1120`). No 16 KB check is run on the final APK itself in workflow (only on staged ELFs).

---

## 10. Detekt / ktlint configuration

- **Detekt config location:** there is **no `detekt.yml`** and no detekt Gradle plugin/config in `android/**/*.gradle.kts` or `gradle.properties` (grep for `detekt`/`ktlint` in android gradle/properties returned none). Detekt runs standalone in CI with `--build-upon-default-config` (`android-apk.yml:178-182`), so defaults + CLI flags are the configuration.
- **Baseline:** `.github/detekt-baseline.xml` (259022 B, **1723 lines**; **1717** `<ID>` entries counted by `grep -c '<ID>'` and `grep -c '^[[:space:]]*<ID>'`; `<ManuallySuppressedIssues/>` empty at `:3`; `<CurrentIssues>` at `:4`; entries begin `:5`; closing `</CurrentIssues>`/`</SmellBaseline>` at `:1722-1723`). CLI passes `--baseline .github/detekt-baseline.xml` (`android-apk.yml:176-182`). Baseline sample entry format `<ID>ComplexCondition:AgentChatViewModel.kt$...` (`detekt-baseline.xml:5`); latest workflow commit `33fd0e00` message: "detekt baseline gates new issues only"; job comment says gating since `32801670` (`android-apk.yml:143-144`). Count/line numbers are [measured] as of this reading.
- **Ktlint config location:** root `.editorconfig` (1581 B, `root = true` `:1`), `[*.{kt,kts}]` section `:19-45`: `ktlint_code_style = intellij_idea` (`:24`), `ktlint_function_naming_ignore_when_annotated_with = Composable` (`:25`), `max_line_length = off` (`:26`), and disabled rules list `:27-45` (indent, blank-line-between-when-conditions, argument-list-wrapping, function-signature, trailing-comma declaration/call, no-consecutive-blank-lines, import-ordering, statement-wrapping, multiline-if-else, wrapping, spacing-between-declarations-with-comments/annotations, semicolon, no-blank-line-before-rbrace, function-literal, function-expression-body, property-naming, filename). No separate `.ktlint*` file exists (find found none).
- Tool pins/SHA: ktlint jar `2.0.0` downloaded from GitHub releases, sha256 `863fb449dff3d682a28eef9d00efec86e7da80228a413a11d235eda7472478e5`; detekt-cli `1.23.8` all jar, sha256 `2ce2ff952e150baf28a29cda70a363b0340b3e81a55f43e51ec5edffc3d066c1` (`android-apk.yml:160-172`); cache key `...-ktlint-2.0.0-detekt-1.23.8-v2` (`:154-159`); JDK 21 temurin (`:149-153`).
- Working directory: workflow job runs from repo root (no `cd android` in kotlin-lint). Ktlint command: `java -jar .cache/kotlin-lint/ktlint.jar "android/**/*.kt" "!**/build/**"` (`:173-175`). Detekt command: `java -jar .cache/kotlin-lint/detekt-cli.jar --build-upon-default-config --input android --excludes '**/build/**' --baseline .github/detekt-baseline.xml` (`:176-182`).
- Gating status: comment `# Gating since 32801670: ktlint/detekt passed on the green run, so findings now fail the run instead of being report-only.` (`:143-144`); no `continue-on-error`; not in `agent-apk.needs`, but job failure fails workflow run.

---

## 11. Pass 2 verification record

### 11.1 Reconciled counts / spot re-reads

Re-ran read-only checks after Pass 1; all counts below observed directly:
- `find .github/workflows -maxdepth 1 -type f` → 2 files; `wc -l` → `1211 android-apk.yml`, `41 docs-lint.yml`.
- `find scripts -maxdepth 1 -type f` → exactly 7 names listed in §4.1 (no extra hidden file; `scripts/__pycache__/` directory excluded from regular file count).
- `find .github/scripts -maxdepth 1 -type f` → 2 (`check-16kb-elf.sh`, `check-docs.py`); `router-android/scripts` → 2 (`prepare-cpa.sh`, `build-opencode-plugin.sh`).
- `find router-android/patches/cpa -maxdepth 1 -type f` → 7 files `0001`…`0007`.
- `ls docs/contracts/*.md` → 3 files; `docs/status/handoff-packs/` created for this pack.
- Workspace members counted from `Cargo.toml:2-17` → 14 entries; `default-members` 2 (`:22`).
- Detekt baseline `wc -l` 1723; `grep -c '<ID>'` 1717; `<ManuallySuppressedIssues/>` line 3; `<CurrentIssues>` line 4; first `<ID>` line 5; closing tag lines 1722-1723.
- `.github/versions.env` re-read lines 1-23 (pins in §3.3).
- `router-android/go.mod` re-read lines 1-82: CPA `v8.1.38` line 5; moego `v0.1.0-alpha.6` line 18; replace `./.cpa-src` line 7.
- `router-android/router.go` re-read key ranges 1-120, 120-235, 230-430, 585-755, 756-905, 1300-1303; line numbers for `LoggingToFile` (781), `LogsMaxTotalSizeMB` clamp (810-812), `WRITABLE_PATH` (818), `logs` dir (832), EOF (1303) confirmed.
- `.cpa-src/internal/logging/global_logger.go:204-263` re-read: `ResolveLogDirectory` base=`WritablePath()`/`logs`; `main.log` at `:244`; lumberjack MaxSize 10 at `:247`; cleaner configured `:261`.
- `.cpa-src/sdk/api/handlers/openai/openai_handlers.go:84-143` re-read: current passthrough keys confirmed; registry `.cpa-src/internal/registry/model_registry.go:2383-2413` re-read: field map confirmed; patch 0006/0007 files re-read.
- `router-android/patches/cpa/0007...` test file present in local ignored `.cpa-src`; no binary plugin shim generated locally.
- `.github/workflows/android-apk.yml` re-read job/step line anchors: jobs at 35,67,108,139,184,260,471,542,962,1037; `agent-apk.needs` at 1039; notices greps 939-954 (15 greps); APK verify entries 1187-1197; size log 1203.
- `docs/contracts` frontmatter and active tables re-read: 15 method rows lines 85-99 and 14 tool rows 105-118; no extra table rows in between (line 120 starts next section).
- `check-16kb-elf.sh` re-read all 41 lines; `build-native-git.sh` re-read all 389 lines; `enumerate-contracts.py` re-read 198-408; `gen-protocol-dto.py` re-read docstring/constants/main; `check-docs.py` re-read all 222 lines in raw.
- `crates/pi-*` / `aragent*` manifests re-read in full or targeted line ranges; features exact anchors recorded above.
- `docs/README.md:45-47` re-read lists all three contract docs.
- `router-android/assets.go:20,23` vs `assets/management.html.sha256:1` vs computed `sha256sum router-android/assets/management.html` all equal `d072c8...`.

### 11.2 Authoritative numbered `Cargo.toml` dependency block (re-read; use this for exact line mapping)

```text
Cargo.toml lines 236-386 (re-read with nl -ba during Pass 1/2):
236 [workspace.dependencies]
237 (blank)
238 anyhow = "1.0"
239 ast-grep-core = { version = "0.39", default-features = false, features = ["tree-sitter"] }
240 async-trait = "0.1"
241 base64 = "0.22"
242 brush-core = { path = "crates/vendor/brush-core" }
243 brush-parser = "0.3"
244 bytes = "1"
245 bzip2-rs = "0.1"
246 clap = { version = "4", features = ["derive"] }
247 dashmap = "6.1"
248 encoding_rs = "0.8"
249 flate2 = { version = "1.1", default-features = false, features = ["zlib-rs"] }
250 flume = "0.11"
251 fastembed = { version = "7.8", default-features = false, features = [
252    "onnx",
253    "ort-load-dynamic",
254    "hf-hub-rustls-tls",
255    "fancy-regex",
256 ] }
257 futures = "0.3"
258 globset = "0.4"
259 html-to-markdown-rs = { version = "3.19", default-features = false }
260 httpdate = "1.0.4"
261 image = { version = "0.25", default-features = false, features = ["png", "jpeg", "gif", "webp", "bmp", "ico"] }
262 lzma-rs = "0.3"
263 grep-matcher = "0.1"
264 grep-pcre2 = "0.1"
265 grep-regex = "0.1"
266 grep-searcher = "0.1"
267 # gix powers the in-process git backend. No transport/credential features:
268 # network ops (clone/fetch/push) deliberately shell out to the git CLI for
269 # auth parity.
270 gix = { version = "0.91", default-features = false, features = [
271    "attributes",
272    "blob-diff",
273    "dirwalk",
274    "excludes",
275    "index",
276    "max-performance",
277    "merge",
278    "revision",
279    "sha1",
280    "sha256",
281    "status",
282    "worktree-mutation",
283 ] }
284 gix-fs = "1.0.0"
285 ignore = "0.4"
286 jni = "0.22"
287 libc = "0.2"
288 os_pipe = "1"
289 parking_lot = "0.12.5"
290 pdf-inspector = { version = "1", default-features = false }
291 phf = { version = "0.13", features = ["macros"] }
292 pi-ast = { path = "crates/pi-ast" }
293 pi-builtins = { path = "crates/pi-builtins" }
294 pi-iso = { path = "crates/pi-iso" }
295 pi-vcs = { path = "crates/pi-vcs" }
296 pi-shell = { path = "crates/pi-shell" }
297 pi-sys = { path = "crates/pi-sys" }
298 pi-walker = { path = "crates/pi-walker" }
299 portable-pty = "0.9"
300 rayon = "1.12"
301 regex = "1"
302 reqwest = { version = "0.13", default-features = false, features = ["json", "stream", "gzip", "rustls-no-provider", "form"] }
303 # reqwest 0.13's `rustls` feature is aws-lc-rs (aws-lc-sys + cmake, breaks
304 # local bionic builds). `rustls-no-provider` + ring here keeps exactly one
305 # provider compiled; rustls auto-installs it, main.rs pins it explicitly.
306 rustls = { version = "0.23", default-features = false, features = ["ring", "std", "logging", "tls12"] }
307 russh = { version = "0.66", default-features = false, features = ["ring", "flate2", "cipher-aes-cbc", "cipher-aes-ctr", "cipher-aes-gcm", "kex-dh", "kex-ecdh", "key-ecdsa", "key-rsa", "key-encryption", "hash-sha1"] }
308 roxmltree = "0.21"
309 ruzstd = "0.9"
310 serde = { version = "1.0", features = ["derive", "rc"] }
311 serde_json = { version = "1.0", features = ["preserve_order"] }
312 sevenz-rust2 = { version = "0.27", default-features = false, features = ["aes256", "deflate", "ppmd"] }
313 similar = "3.1.0"
314 smallvec = { version = "1.15.1", features = ["serde", "write", "union", "const_new"] }
315 syntect = { version = "5.3", default-features = false, features = ["default-syntaxes", "default-themes", "regex-fancy", "yaml-load"] }
316 tar = { version = "0.4", default-features = false }
317 thiserror = "2"
318 tokio = { version = "1", features = ["full"] }
319 tokio-util = { version = "0.7", features = ["full"] }
320 toml = "1.1"
321 tree-sitter = "0.25"
322 tree-sitter-astro = { version = "0.1.1", package = "tree-sitter-astro-next" }
323 tree-sitter-bash = "0.25"
324 tree-sitter-c = "0.24"
325 tree-sitter-c-sharp = "0.23"
326 tree-sitter-clojure = "0.1"
327 tree-sitter-cmake = "0.7.1"
328 tree-sitter-cpp = "0.23"
329 tree-sitter-css = "0.25"
330 tree-sitter-dart = "0.2"
331 tree-sitter-diff = "0.1"
332 tree-sitter-dockerfile = { version = "0.2.0", package = "tree-sitter-dockerfile-updated" }
333 tree-sitter-elisp = "1.6.1"
334 tree-sitter-elixir = "0.3"
335 tree-sitter-erlang = "0.16.0"
336 tree-sitter-fortran = "0.6.0"
337 tree-sitter-go = "0.25"
338 tree-sitter-graphql = "0.1.0"
339 tree-sitter-haskell = "0.23"
340 tree-sitter-hcl = "1.1"
341 tree-sitter-html = "0.23"
342 tree-sitter-ini = "1.4.0"
343 tree-sitter-java = "0.23"
344 tree-sitter-javascript = "0.25"
345 tree-sitter-json = "0.24"
346 tree-sitter-julia = "0.23"
347 tree-sitter-just = "0.2.0"
348 tree-sitter-kotlin = { version = "0.4", package = "tree-sitter-kotlin-sg" }
349 tree-sitter-lua = "0.5"
350 tree-sitter-make = "1.1"
351 tree-sitter-md = "0.5"
352 tree-sitter-nix = "0.3"
353 tree-sitter-objc = "3.0"
354 tree-sitter-ocaml = "0.24.2"
355 tree-sitter-odin = "1.3"
356 tree-sitter-php = "0.24"
357 tree-sitter-powershell = "0.26.4"
358 tree-sitter-proto = "0.4.0"
359 tree-sitter-python = "0.25"
360 tree-sitter-r = "1.2.0"
361 tree-sitter-regex = "0.25"
362 tree-sitter-ruby = "0.23"
363 tree-sitter-rust = "0.24"
364 tree-sitter-scala = "0.26"
365 tree-sitter-solidity = "1.2"
366 tree-sitter-sql = { version = "0.3.11", package = "tree-sitter-sequel" }
367 tree-sitter-starlark = "1.3"
368 tree-sitter-svelte = { version = "0.1.1", package = "tree-sitter-svelte-next" }
369 tree-sitter-swift = "0.7"
370 tree-sitter-tags = "0.25"
371 tree-sitter-tlaplus = "1.5"
372 tree-sitter-toml-ng = "0.7"
373 tree-sitter-typescript = "0.23"
374 tree-sitter-verilog = "1.0"
375 tree-sitter-vue = { version = "0.1.0", package = "tree-sitter-vue-next" }
376 tree-sitter-xml = "0.7"
377 tree-sitter-yaml = "0.7"
378 tree-sitter-zig = "1.1"
379 uuid = { version = "1", features = ["v4"] }
380 webpki-roots = "1.0.11"
381 windows-sys = { version = "0.61", features = ["Win32_Foundation", "Win32_Media_Audio", "Win32_Media_Multimedia", "Win32_Security", "Win32_Storage_FileSystem", "Win32_Storage_ProjectedFileSystem", "Win32_System_Com", "Win32_System_LibraryLoader", "Win32_System_IO", "Win32_System_Ioctl", "Win32_System_Threading"] }
382 winreg = "0.56"
383 xutf = "1.4"
384 xxhash-rust = { version = "0.8", features = ["xxh64", "xxh32", "xxh3"] }
385 zip = { version = "9", default-features = false, features = ["deflate-flate2-zlib-rs", "aes-crypto", "lzma", "xz", "ppmd"] }
386 zune-jpeg = { version = "0.5", default-features = false, features = ["log"] }
```

Pass 2 note: this §11.2 dump matches §1.5 and `nl -ba Cargo.toml` verbatim for lines 236-386. No other workspace dependencies exist outside lines 238-386; comments at 267-269 and 303-305 are included.

### 11.3 UNVERIFIED / non-verified items

- No builds, tests, linters, Go tests, Gradle, cargo, ktlint/detekt, or shell smoke suites were run (read-only assignment). Therefore: CI green status, local test passes, `0007` test pass, router Go compile, Android APK assembly, 16 KB alignment of actual outputs, and notices generation success are **UNVERIFIED**; workflow commands and gates are described from source only.
- `cpa-opencode-go` provenance commit `43a4c989d6c962740c05206be2f5a93cd62806fd` is explicitly recorded as unverified by `router-android/scripts/build-opencode-plugin.sh:4` (**UNVERIFIED**; module integrity relies on Go checksum DB per script).
- External module-cache source `~/go/pkg/mod/github.com/dillonzq/cpa-opencode-go@v0.4.3` is outside repo; facts from it are read-only provenance, not repo files. Its presence on another machine depends on Go module download; mark as external anchors.
- `.cpa-src/*` anchors are materialized generated tree (`router-android/.gitignore:1-2`); a clean checkout does not contain them until `prepare-cpa.sh` runs (requires Go/network/module cache). Any behavior attributed to `.cpa-src` is from current local materialized tree, **UNVERIFIED** against a fresh CI checkout/build except where patch files themselves are cited.
- `docs/status/router-cpa-update-2026-12-27.md` is stale relative to current `go.mod`/patch count as noted in §8.10; its claims were not used as current facts.
- Line numbers for `scripts/security-scan-home-harness.sh`, `scripts/live-9router-smoke.py`, `scripts/standalone-smoke.py`, `scripts/e2e-runtime-smoke.py` are from `nl`/`grep` reads; no runtime execution of them.
- Slice C (cards/presentation) files not present in main tree; any `android/agent-app` presenter/card anchors in this pack reflect the main tree before slice-C merge and will change. **[assignment-frozen]**
