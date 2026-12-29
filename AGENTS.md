# AGENTS.md — working contract for `~/rust-agent`

This file is the stable contract an agent (human or automated) works
against. `PLAN.md` holds the current block plan (A–E); this file holds
the invariants that outlive any single plan.

## Architecture invariants (hard rules)

1. No scaffolding beyond the plan: never add `evalgate`, `StopGate`,
   `VerificationRecord`, `DiscoveryProbe`, `displays[]`, `ZIP`,
   `Sidecar` or equivalents. Smallest correct diff wins.
2. `aragent-engine` stays 100% portable: zero dependencies on
   Android/JNI/HTTP/SQLite/gix/rmcp/russh/`omp-*`, and zero `std::fs`
   in production code under `crates/aragent-engine/src/`. All file
   access goes through the `Workspace`/`SessionLog` ports.
3. Cryptography is strictly `rustls-no-provider` + `ring`; Android
   `.so` builds use `panic = "unwind"`, `opt-level = 3`, `strip`, and
   16 KB ELF alignment (enforced by `.github/scripts/check-16kb-elf.sh`).
4. Token accounting invariant: `total_prompt = input_tokens +
   cache_read_tokens`. Cache writes fold into `input_tokens` at parse
   time; `cache_write_tokens` survives only as a legacy-journal
   carrier and never enters live totals.
5. Donor code is ported only with MIT attribution in
   `THIRD-PARTY-NOTICES.txt` (donor path, license, copyright).
   Never depend on `omp-*` crates directly.

## Protected paths (policy rails, E.2)

Filesystem writes to these paths always require approval (Ask floor
above YOLO, `protected_write` in `crates/aragent-engine/src/policy.rs`):

- `.aragent/hooks/**`
- `.github/workflows/**`
- `deny.toml` (workspace root)

Git rails (`BashAwarePolicy`, `crates/aragent-android/src/policy.rs`):

- `git reset --hard` — Deny (bash and typed `git` tool).
- `git push --force` to `main`/`HEAD` — Deny; force-push elsewhere
  requires approval. The pi-shell Prompt tier floors at Ask.

## Workflow

- One sub-point = one atomic commit with a Conventional Commits
  message. Blocks follow `PLAN.md` order; parallel slices only when
  file ownership is disjoint and the owner asks for pipelining.
- Every change gets an independent read-only `Reviewer` verdict
  before push (ship / fix-first with P0–P3). The implementer fixes
  findings; the same reviewer re-checks. Self-review does not
  substitute for the independent pass.
- Push only after review; CI must be green before the next block
  gate. Batch pushes when several reviewed commits are ready.
- Commits carry author/committer
  `SklUpp <243209465+SklUpp@users.noreply.github.com>`. Scan the
  diff for secrets before any push.
- Never commit generated lockfile churn, binaries, or local secrets.

## Mandatory checks

Termux (light, always):

```sh
rustfmt --edition 2024 --check <touched .rs files>
ktlint --editorconfig .editorconfig <touched .kt files>
python3 scripts/gen-protocol-dto.py --check
python3 scripts/enumerate-contracts.py --check
python3 .github/scripts/check-docs.py
git diff --check
```

Linux host with toolchain additionally:

```sh
cargo test --locked
cargo clippy --locked
```

Never run heavy builds (`cargo build/test`, `gradlew`) on Termux;
scope that only CI can cover is reported as CI-pending, never as
verified. A new commit voids the previous verdict.

## Deferred modules

Everything not in `PLAN.md` blocks A–E is deferred on purpose
(`SettingsCatalog`/`AutoProfile`, `aragent-host`, `aragent-daemon`
UDS, `aragent-mcp`, `aragent-ssh`, `aragent-codegraph`, `Hash-Todo`,
PR 4.7b). See the «Отложенные модули» section in `PLAN.md` for the
per-item rationale and what unblocks it. Do not start a deferred
module without an explicit owner decision.
