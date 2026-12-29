---
title: "Scout report (verbatim): Reuse Block 5 R&D seams MCP server SSH"
kind: archive
status: superseded
superseded_by: "docs/status/reuse-first-donor-audit-2026-12-29.md"
archived_reason: "verbatim scout evidence; synthesis is the Reuse-First donor audit"
date: 2026-12-29
updated: 2026-12-29
domain: cross-platform
---

# Scout report — Reuse B5 (verbatim, agent ScoutReuseB5)

Source: read-only scout output, 2026-12-29. Distilled:
`docs/status/reuse-first-donor-audit-2026-12-29.md` §2, §4.
Legend used by scout: A = port donor code (behind host/engine seam) ·
B = port pattern, reimplement · C = ideas-only, build new.

## Scope verified

- Blyzer donor: `~/tmp/omp2-blyzer` (not `~/tmp/omp-blyzer3` — NOT FOUND). MIT.
- OMP TS: `~/omp-ts-latest` exists.
- Legacy: `rust-agent/crates/pi-agent/src/mcp/` exists; vendored rmcp at `crates/vendor/rmcp`.
- rust-agent license gate: `deny.toml:33-51` allows MIT/Apache-2.0/BSD/ISC etc.;
  only package-scoped MPL-2.0 exceptions (`deny.toml:56-68`). Blyzer MIT passes D83.
- Engine today: `crates/aragent-engine/Cargo.toml:12-21` — only
  `async-trait, base64, serde(_json), similar, tokio, tracing, uuid, pi-ast, xxhash-rust`.
  **Anything with reqwest/hyper/rusqlite/gix/rmcp/russh/TUI must live in a host
  crate; engine receives only a port trait + plain types.**

## 1. Sticky prompt prefix / KV-cache stability — **B**

- Blyzer `crates/agent/src/prompt/slots.rs:1` deterministic named-slot assembly;
  `SlotDecl{slot,class,owner,priority}` at `slots.rs:28-37`; `BandHash([u8;32])`
  at `slots.rs:17-23`. **372 LOC.**
- Blyzer `crates/agent/src/roster.rs:1-21` — ADR 0024: wire roster latched per
  session, never changes mid-session (tool array in cached prefix). **278 LOC.**
- Observability: `crates/observability/src/firehose.rs:163,203`
  `prefix_stable_bytes`; test `firehose.rs:744,760`.
- TS equivalent: `packages/coding-agent/src/session/session-tools.ts:486,2423,2981,3508`.
- rust-agent engine: sticky/prompt_slot NOT FOUND.

Why B not A: `slots.rs` couples to `omp_dom::Dom`, `omp_proto`,
`omp_scribe::Props`, `omp_contract::slots`. Port the *model*; keep
roster-latching rule verbatim. Placement: **engine** (pure once Dom stripped).

## 2. DeferredRegistry (ToolSearch) — **C** (pattern B)

- `DeferredRegistry` exact: **NOT FOUND** in blyzer, TS, legacy pi-agent.
- Blyzer substitute: journal-derived activation:
  `crates/session/src/components/lifecycle.rs:199 deferred_tools(dom)`;
  `DeferredActivation` component `lifecycle.rs:22-57`; test
  `crates/session/tests/appendix_a.rs:150-157`.
- ADR rationale: `docs/adr/0004-lifecycle-derives-from-the-tree.md:18`.
- Blyzer "ToolSearch" elsewhere = provider wire format only:
  `crates/ai/src/codec/anthropic.rs:333,1685,2971`. TS same:
  `packages/ai/src/providers/anthropic-wire.ts:89-102`.

Verdict: no ready DeferredRegistry anywhere. Take derive-from-journal-tree
activation pattern (B); searchable catalog itself is C/new.

## 3. SQLite outbox / provenance / background memory — **C** (outbox)

- `sidecar_outbox` / SQLite outbox: **NOT FOUND** in blyzer `crates/`.
- Background-memory SQLite queue *does* exist: `crates/memory/src/store.rs:578`
  `extraction_jobs`; `crates/memory/src/retain.rs:59-60,156`. But rust-agent
  MemoryStore zone already closed — do not re-port.
- Provenance hits are tokenizer/quota provenance, not outbox log.

Placement: host crate (rusqlite engine-banned); engine gets `OutboxPort`.
Build new (C) on enqueue-atomically pattern only.

## 4. Circuit breaker — repeat `(tool,args)` at unchanged tree_oid — **C** (skeleton B)

- `CircuitBreaker`: **NOT FOUND** in blyzer, TS, legacy.
- Closest donor: `CrossTurnLoopGuard`, `crates/ai/src/recovery/repetition.rs:333-384` —
  `observe()` fingerprints consecutive committed turns; `fingerprint_turn`
  at `repetition.rs:414-423` hashes exchange **name + canonical args +
  result + is_error**; limit knob `crates/tool-settings/src/lib.rs:302,476,524`
  (default 8). File **778 LOC**.
- `(tool,args)` repeat gated on **unchanged tree_oid**: NOT FOUND.

Verdict: port guard skeleton into engine (B); tree_oid gate + disposition new (C).

## 5. MCP client — **A legacy rmcp (host)**, borrow blyzer authority/replay design

Blyzer:
- `rmcp`: **NOT FOUND** anywhere in `omp2-blyzer`. Hand-rolled JSON-RPC.
- `crates/envd/src/mcp/mod.rs` — **1461 LOC**; env-scoped authority
  (`mod.rs:1-6`); `McpServerBackend` trait (`mod.rs:77-103`); bounded
  `SUBSCRIBER_CAPACITY=64`, `NOTIFICATION_HISTORY=256` (consts `mod.rs:44-45` approx).
- `crates/envd/src/mcp/transport/client.rs:20-23` — protocol `2025-11-25`,
  downgrade set `2025-06-18/2025-03-26/2024-11-05`; **681 LOC**.
  Deps: hyper+reqwest.

Legacy rust-agent:
- `crates/pi-agent/Cargo.toml:29` — `rmcp = "=3.9.0", default-features=false,
  features=["client","transport-child-process","transport-streamable-http-client-reqwest"]`;
  path-patched at root `Cargo.toml:35`. Vendored `crates/vendor/rmcp/Cargo.toml:15-16`
  version 3.9.0, `:28` license **Apache-2.0** → D83 ✓ (parent-verified).
- `crates/pi-agent/src/mcp/` ~7,012 LOC: `client.rs` 1167, `oauth.rs` 1838,
  `types.rs` 757, `transports/rmcp_adapter.rs` 1440, `sse.rs` 627, `stdio.rs` 764.

Comparison: **Legacy cleaner/currenter for Track B** — official SDK, already
vendored+patched+tested. Blyzer architecturally prettier (env-scoped authority,
definition epochs) but porting means porting omp-proto/cache/ext closure.
Take from blyzer only: bounded subscription + `after_sequence` replay +
fail-closed continuity. Placement: host crate only; engine gets `McpPort`.
Verdict **A** legacy into host; **B** blyzer design elements.

## 6. Headless server (WSS/SSE + after_seq + client_msg_id) — **C**, replay pattern B

- Blyzer headless server is **UDS/in-process framed protobuf, not WSS/SSE**:
  `crates/envd/src/server/session.rs:1554 serve_in_process`, `:1562 serve_io`,
  `:1629 serve_uds`.
- `after_sequence` replay exists (named `after_sequence`): `crates/envd/src/mcp/mod.rs:519-547`
  — replays retained events `> after_sequence`, **fails closed with
  ContinuityLost**; wired at `crates/envd/src/server/dispatch.rs:2599`.
- `client_msg_id` / `client_message_id`: **NOT FOUND** in blyzer (and TS).
- SSE in blyzer is provider-response streaming — not a replayable event server.

Verdict: WSS/SSE server is **C/new** in host crate; reuse bounded-history +
`after_sequence` + fail-closed semantics (B) verbatim; design `client_msg_id`
dedup yourself. Engine: plain seq/subscription port types only.

## 7. SSH adapters (russh ring vs aws-lc-rs) — **B**, host placement mandatory

- Blyzer: `crates/ssh/Cargo.toml:22-23 russh.workspace + russh-sftp.workspace`;
  root `Cargo.toml:229 russh = "0.63", default-features=false, features=["ring","rsa"]`;
  `ring = "0.17"` at `:231`. No aws-lc-rs.
- `crates/ssh/src/lib.rs` — **1766 LOC**: `HostConfig` with pinned SHA256
  host-key fingerprint (`lib.rs:54-72` approx), bounded ops (`lib.rs:46-55`:
  8MiB read/write, 1MiB exec, 120s timeout cap).
- rust-agent already same shape: workspace `Cargo.toml:308 russh = "0.66"`,
  `default-features=false, features=["ring", …]`.

Verdict: crypto choice already correct (**ring, never aws-lc-rs**) in both
trees. Port blyzer HostConfig/pinning/bounded-limits design (B), host crate;
engine sees `SshPort` only. Re-verify russh license in D83 audit before copying.

## Summary table

| Item | Donor best fit | LOC anchor | Verdict | License | Placement |
|---|---|---|---|---|---|
| Sticky prefix | blyzer slots+roster | 372 + 278 | **B** | MIT ✓ | engine (pure) |
| DeferredRegistry | blyzer journal-derived activation only; registry NOT FOUND | `lifecycle.rs:199` | **C** (activation B) | MIT ✓ | engine activation + host catalog |
| SQLite outbox | NOT FOUND (memory `extraction_jobs` pattern only) | `memory/store.rs:578` | **C** | MIT ✓ | host |
| Circuit breaker | blyzer `CrossTurnLoopGuard`; tree_oid gate NOT FOUND | `repetition.rs:333-423` (778) | **C** (skeleton B) | MIT ✓ | engine |
| MCP | legacy rmcp 3.9.0 vs blyzer hand-rolled | legacy ~7,012; blyzer 1461+681+transports | **A legacy→host**, B blyzer design | Apache-2.0 ✓ / MIT ✓ | host only; `McpPort` in engine |
| Server WSS/SSE+after_seq+client_msg_id | blyzer UDS + `after_sequence` replay; WSS/SSE & `client_msg_id` NOT FOUND | `envd/mcp/mod.rs:519-547` | **C** (replay B) | MIT ✓ | host only |
| SSH | blyzer `omp-ssh` (russh 0.63/ring); rust-agent already russh 0.66/ring | `crates/ssh/src/lib.rs` 1766 | **B** | MIT ✓ donor; russh re-audit | host only |
