---
title: "ATT-45 6.3: grammar audit for Android parity"
kind: status
status: active
date: 2027-01-01
updated: 2027-01-01
domain: cross-platform
---

# ATT-45 6.3 — grammar audit for Android parity (2027-01-01)

Scope: every grammar crate in `crates/pi-ast/Cargo.toml` (`core-grammars` +
`full-grammars`), evaluated for `aarch64-linux-android` (NDK) compilation so
the Android build can enable the full host set instead of the former
core+Kotlin/Java subset. `android-grammars` is now an alias for
`full-grammars`; no grammar is excluded.

## Method

- Versions read from `Cargo.lock` (`[[package]]` entries); sources inspected
  in the local registry after `cargo fetch --locked` (fetch of the
  tree-sitter crates completed; the command timed out at 300 s on unrelated
  crates before finishing the whole workspace download).
- Scanner type read from each crate's `src/` tree (recursive) and from its
  `bindings/rust/build.rs` (or crate-root `build.rs`) `cc::Build` files.
- ABI read from `#define LANGUAGE_VERSION` in each generated `parser.c`.
  The linked runtime is `tree-sitter 0.25.10`:
  `TREE_SITTER_LANGUAGE_VERSION 15`,
  `TREE_SITTER_MIN_COMPATIBLE_LANGUAGE_VERSION 13`
  (`tree-sitter-0.25.10/include/tree_sitter/api.h`). Every grammar below is
  ABI 13–15, i.e. inside the runtime's compatible range.
- Android status is reasoned from source: every crate compiles plain C
  (`parser.c`, plus `scanner.c` where present) through the `cc` crate, which
  the NDK build drives with the NDK clang for `aarch64-linux-android`. The
  twelve core grammars already proved this path in the APK. Real compile
  proof for the remaining crates is CI: the `android-apk` workflow's APK job
  builds `aragent-android` (which now pulls pi-ast with
  `android-grammars` = full) for `aarch64-linux-android`, and leg `a` of
  `rust-host-tests` runs
  `cargo nextest run -p pi-ast --no-default-features --features android-grammars`.

## Findings that matter

- **No C++ scanners anywhere.** None of the 56 grammar crates ships a
  `scanner.cc`/`scanner.cpp`. Several `build.rs` files contain a
  `cpp(true)` block, but it is the commented-out template stub (e.g.
  tree-sitter-diff, tree-sitter-nix); the active `cc_config` compiles only
  `parser.c` (and `scanner.c` where the grammar has one). No grammar needs
  an NDK C++ toolchain change, and none is excluded.
- **YAML needs no replacement.** The historically C++-scanner
  `tree-sitter-yaml` line is not what is locked here:
  `tree-sitter-yaml 0.7.2` ships `src/parser.c` (ABI 14) plus a pure-C
  `src/scanner.c` (and `schema.*.c` helpers), built by a plain `cc::Build`
  with `-std=c11`. It already compiles into the APK as a core grammar
  today, so no modern-fork swap or `Cargo.toml`/`Cargo.lock` change is
  required. (If a future bump reintroduces a C++ scanner, revisit then.)
- **ABI spread is 13–15, all compatible.** Only tree-sitter-nix is ABI 13
  (the runtime minimum); the rest are 14 or 15. No grammar exceeds the
  runtime's `TREE_SITTER_LANGUAGE_VERSION 15`.
- **Multi-grammar crates** compile more than one `parser.c`:
  tree-sitter-md (block + inline, ABI 15, both `scanner.c`),
  tree-sitter-ocaml (interface/ocaml/type — pi-ast uses `LANGUAGE_OCAML`,
  ABI 14, `scanner.c` shim over `common/scanner.h`),
  tree-sitter-php (php + php_only — pi-ast uses `LANGUAGE_PHP_ONLY`,
  ABI 15), tree-sitter-typescript (typescript + tsx, ABI 14, provides two
  `SupportLang` variants), tree-sitter-xml (dtd + xml — pi-ast uses
  `LANGUAGE_XML`, ABI 14).
- **Counts:** 56 grammar crates → 57 `SupportLang` variants
  (tree-sitter-typescript provides both `TypeScript` and `Tsx`).
  `core-grammars` = 12 crates / 13 variants; `full-grammars` adds 44 crates /
  44 variants. Host (default) and Android (`android-grammars`) now link the
  identical 57-variant set.

## Per-language table

Scanner: `none` = no external scanner (parser.c only), `C` = pure-C
`scanner.c`, `C++` = `scanner.cc`. No row is `C++`.

CI build impact key: `H` = host default-features tests compile it;
`A` = leg-a `android-grammars` pi-ast test compiles it on host;
`APK` = APK job cross-compiles it for `aarch64-linux-android` (the real
NDK proof, via `aragent-android`/`aragent-engine` → pi-ast
`android-grammars`). Core rows were already in the APK; non-core rows are
new to the APK with this change.

| Language | Crate/version (Cargo.lock) | ABI | Scanner | Android status | CI build impact |
|---|---|---|---|---|---|
| Astro | tree-sitter-astro-next 0.1.1 | 14 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Bash | tree-sitter-bash 0.25.1 | 15 | C | Yes — core, already in APK | H+A+APK |
| C | tree-sitter-c 0.24.2 | 15 | none | Yes — core, already in APK | H+A+APK |
| Cmake | tree-sitter-cmake 0.7.4 | 14 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Cpp | tree-sitter-cpp 0.23.4 | 14 | C | Yes — core, already in APK | H+A+APK |
| CSharp | tree-sitter-c-sharp 0.23.5 | 15 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Dart | tree-sitter-dart 0.2.0 | 15 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Clojure | tree-sitter-clojure 0.1.0 | 14 | none | Yes — parser.c only (scanner block disabled in build.rs) | H+A+APK (new) |
| Css | tree-sitter-css 0.25.0 | 15 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Diff | tree-sitter-diff 0.1.0 | 14 | none | Yes — parser.c only; cpp(true) template block is commented out | H+A+APK (new) |
| Dockerfile | tree-sitter-dockerfile-updated 0.2.0 | 14 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| EmacsLisp | tree-sitter-elisp 1.7.2 | 15 | none | Yes — parser.c only | H+A+APK (new) |
| Elixir | tree-sitter-elixir 0.3.5 | 14 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Erlang | tree-sitter-erlang 0.16.0 | 14 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Fortran | tree-sitter-fortran 0.6.0 | 15 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Go | tree-sitter-go 0.25.0 | 15 | none | Yes — core, already in APK | H+A+APK |
| Graphql | tree-sitter-graphql 0.1.0 | 15 | none | Yes — parser.c only | H+A+APK (new) |
| Haskell | tree-sitter-haskell 0.23.1 | 14 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Hcl | tree-sitter-hcl 1.1.0 | 15 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Html | tree-sitter-html 0.23.2 | 14 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Ini | tree-sitter-ini 1.4.0 | 15 | none | Yes — parser.c only | H+A+APK (new) |
| Java | tree-sitter-java 0.23.5 | 14 | none | Yes — parser.c only (was in old android set) | H+A+APK |
| JavaScript | tree-sitter-javascript 0.25.0 | 15 | C | Yes — core, already in APK | H+A+APK |
| Json | tree-sitter-json 0.24.8 | 14 | none | Yes — core, already in APK | H+A+APK |
| Just | tree-sitter-just 0.2.0 | 15 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Julia | tree-sitter-julia 0.23.1 | 14 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Kotlin | tree-sitter-kotlin-sg 0.4.1 | 14 | C | Yes — pure-C scanner.c (was in old android set) | H+A+APK |
| Lua | tree-sitter-lua 0.5.0 | 15 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Make | tree-sitter-make 1.1.1 | 14 | none | Yes — parser.c only | H+A+APK (new) |
| Markdown | tree-sitter-md 0.5.3 | 15 | C | Yes — block+inline parser.c, both scanner.c; core, already in APK | H+A+APK |
| Nix | tree-sitter-nix 0.3.0 | 13 | C | Yes — pure-C scanner.c; ABI 13 = runtime minimum, still compatible | H+A+APK (new) |
| ObjC | tree-sitter-objc 3.0.2 | 14 | none | Yes — parser.c only | H+A+APK (new) |
| Ocaml | tree-sitter-ocaml 0.24.2 | 14 | C | Yes — scanner.c shim over common/scanner.h | H+A+APK (new) |
| Odin | tree-sitter-odin 1.3.0 | 14 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Php | tree-sitter-php 0.24.2 | 15 | C | Yes — php_only parser.c + scanner.c shim; pi-ast uses LANGUAGE_PHP_ONLY | H+A+APK (new) |
| Powershell | tree-sitter-powershell 0.26.4 | 15 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Proto | tree-sitter-proto 0.4.0 | 15 | none | Yes — parser.c only | H+A+APK (new) |
| Python | tree-sitter-python 0.25.0 | 15 | C | Yes — core, already in APK | H+A+APK |
| R | tree-sitter-r 1.3.0 | 14 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Regex | tree-sitter-regex 0.25.0 | 15 | none | Yes — parser.c only | H+A+APK (new) |
| Ruby | tree-sitter-ruby 0.23.1 | 14 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Rust | tree-sitter-rust 0.24.2 | 15 | C | Yes — core, already in APK | H+A+APK |
| Scala | tree-sitter-scala 0.26.2 | 15 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Solidity | tree-sitter-solidity 1.2.13 | 15 | none | Yes — parser.c only | H+A+APK (new) |
| Sql | tree-sitter-sequel 0.3.11 | 14 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Starlark | tree-sitter-starlark 1.3.0 | 14 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Svelte | tree-sitter-svelte-next 0.1.1 | 14 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Swift | tree-sitter-swift 0.7.3 | 15 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Toml | tree-sitter-toml-ng 0.7.0 | 14 | C | Yes — core, already in APK | H+A+APK |
| Tlaplus | tree-sitter-tlaplus 1.5.0 | 14 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Tsx | tree-sitter-typescript 0.23.2 | 14 | C | Yes — tsx parser.c + scanner.c shim; same crate as TypeScript | H+A+APK |
| TypeScript | tree-sitter-typescript 0.23.2 | 14 | C | Yes — typescript parser.c + scanner.c shim; core, already in APK | H+A+APK |
| Verilog | tree-sitter-verilog 1.0.3 | 14 | none | Yes — parser.c only | H+A+APK (new) |
| Vue | tree-sitter-vue-next 0.1.0 | 15 | C | Yes — pure-C scanner.c | H+A+APK (new) |
| Xml | tree-sitter-xml 0.7.0 | 14 | C | Yes — xml parser.c + scanner.c shim; pi-ast uses LANGUAGE_XML | H+A+APK (new) |
| Yaml | tree-sitter-yaml 0.7.2 | 14 | C | Yes — pure-C scanner.c (no C++ scanner in this line); core, already in APK | H+A+APK |
| Zig | tree-sitter-zig 1.1.2 | 14 | none | Yes — parser.c only | H+A+APK (new) |

## Exclusions

None. No grammar showed a factual NDK/ABI blocker in source audit; the
default-include-all rule therefore applies to all 56 crates / 57 variants.
If the CI APK cross-compile nevertheless fails on a specific crate, that
crate alone should be excluded from `android-grammars` with the CI log as
the documented proof — the alias shape makes that a one-line follow-up.

## CI changes

None needed. The existing leg-a step in `rust-host-tests`
(`cargo nextest run -p pi-ast --no-default-features --features android-grammars`)
now exercises the full variant set because the feature aliases
`full-grammars`; the APK job cross-compiles the same set for
`aarch64-linux-android` through `aragent-android`/`aragent-engine`.
