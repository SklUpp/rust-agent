---
title: "Sync Brief → Chat 3 (R&D / VFS) at HEAD cf13a46c (2026-12-29)"
kind: archive
status: superseded
date: 2026-12-29
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "stale sync snapshot at cf13a46c; open tails carried into the unified plan"
domain: cross-platform
---

# SYNC BRIEF → Chat 3 (Эксперименты / R&D / VFS / Детерминизм / Sidecar)

HEAD `cf13a46c` (+ локальный compile-fix `0d94938e`), origin `f3858ee2`.
Дельта от `83dc70bc`: 35 коммитов. Срез PR 2.4/2.5 устарел — ниже факт main.
LEGACY = замороженные зоны (`crates/pi-agent`, `crates/aragent*`, `android/app`,
`android/feature/*`, `:core:data`, `:core:native`), не активный стек.

## Реально влито в main (PR 4.0–4.5)

- ArtifactStore: порт `ports.rs:1780`, cap 8 MiB `ports.rs:1732`, Android
  `artifacts.rs:56` (ranged hint `:264-265`, reseed id `:9-18`).
- InternalUrlRouter `internal_url.rs:349`; reserved
  `[artifact,git,http,https,memory,skill]` `:41`; register запрещает reserved
  `:394-399`; mount_builtin только reserved `:410-415`. Маунтинг
  `app_host.rs:946-977`: skill безусловно; artifact/git/http(s) — только если
  bundle-хост не дал свой. Android bundle: `workspace_manager.rs:82-83`.
- Хендлеры: Artifact `:488`, Skill `:516`, Git `:566`, Http `:694`.
  `git://info|status|log|diff|show/<rev>:<path>` `:557-676`; blob через
  `GitPort::read_blob` `ports.rs:1669` → `git.rs:357/229`, cap 4 MiB.
- `memory://` reserved, хендлер НЕ смонтирован (стаб); только resolver
  `memory_store.rs:1497`.
- MemoryStore `memory_store.rs:293`; триггер `memories_fts_au` ЕСТЬ `:125`;
  WAL+FULL `:338-345`. recall() в одной Immediate-транзакции (`:457-459`).
- session_search/session_export: `tools/session_search.rs`, порт `ports.rs:1590`,
  android `store/search.rs:273`, wiring `bridge.rs:1282`.
- read.summarize: `tools/read.rs:265-303` → `pi_ast::summary::summarize_code`
  `summary.rs:163`. web_fetch/find в реестре (`tools/mod.rs:84-85`).
- NOT FOUND активно: AgentRole, SkillStore trait, settings.catalog, displays[]
  как settings-поверхность, TaskTool, history://, agent:// — только LEGACY.

## VFS-швы

Работают: artifact:// (ranges `:743-762`), git:// (все вербы), skill://,
http(s):// (SSRF host-side). `xd://resolve|reject` — НЕ через роутер (прямой
device в write-tool `write.rs:17,467-474`).
Единого `OutputSink → artifact://` в активном стеке НЕТ: ни одного
`artifact_store.put` из тулов; android eval дропнул (`eval_kernel/output.rs:6`);
LEGACY pi-agent OutputSink со spill на пороге есть (`eval/output.rs:159-205`).
Текущий шов — `truncate_head` `args.rs:294`. Конфликт A2 стоит: text cap 1 MiB
(`engine.rs:106`) vs Binder admission 384 KiB (`domain.rs:642`, `bridge.rs:391`).
`(scheme,path,capability)` НЕ готов: `Policy::evaluate(tool,args)` `ports.rs:2260`,
engine игнорит args (`policy.rs:128`, YOLO default `:39-44`); HookPipeline несёт
голый `Value` (`hooks.rs:141-148`). history:// vs session_search: активный стек
выбрал search/export по JSONL; history:// только LEGACY — не минтить второй
хендлер без явного решения.

## Детерминизм / Sidecar

Префикс стабилен: reminder вплетается в копию первого user-сообщения, never
journaled (`context_build.rs:24-41`); удалений system-reminder нет. Модель
актора фиксирована на open (`session_actor.rs:107`); thinking — host/VM-side.
Compaction меняет префикс по дизайну (`compaction.rs:171-174`). KV-риск
перестройки system-блоков каждый ход (`context_build.rs:120`) не митигирован.
`pi-vcs::write_tree` (`git/mutate.rs:477`) через GitPort НЕ проброшен (в порте
read_blob + checkpoints). События: SessionRewound есть (`domain.rs:1697`,
emit `session_actor.rs:536`), ApprovalRequested есть; ApprovalDenied, fork-event
(fork — RPC `app_host.rs:398`), error-streak, sidecar_outbox, quarantine —
NOT FOUND. Provenance MemoryStore: `session_id, origin, actor, source`
(`memory_store.rs:57-71,265-267`); `branch_epoch`/`source_seq` NOT FOUND.

## PR 4.7a / PR 4.4 / Git & CPA

4.7a: ArtifactStore готов; per-actor registry НЕТ (shared синглтон
`tools/mod.rs:93-96`, поле в акторе есть); Semaphore NOT FOUND в engine;
AgentRole/TaskTool NOT FOUND активно. 4.4 Security Gate: защита
`.aragent/hooks` (Ask+diff incl YOLO) NOT FOUND; Allow-ban NOT FOUND
(HookDecision только Continue/Block `hooks.rs:36-40`); `set_hooks` есть
(`app_host.rs:151`) но loader нет; `libaragent_qjs.so` — только CI-артефакт
(`android-apk.yml:460-536`), в дереве jniLibs отсутствует; активный runner
только python (`eval_kernel/runners/runner.py`).
Git: gix 0.91 (`Cargo.toml:270`, lock 0.91.0); 40/64-hex SHA-пин при clone
(`git/cli.rs:573-587`); android пинит BIN через env (`git.rs:28-29,418-426`),
bare `Command::new("git")` только в тестах pi-vcs; `libaragent_git.so`+https+
MbedTLS в CI (`android-apk.yml:540-608`; git 2.98.0, mbedtls 3.6.8).
CPA v8.1.38 (`go.mod:5`, replace `./.cpa-src`), moego indirect (`go.mod:18`),
патчи `0001..0007` все на месте, 0006 — passthrough input_modalities/thinking.

## Координация (нужно Чатам 1/2 сейчас)

1. OutputSink→artifact: пробросить overflow `truncate_head` в
   `ArtifactStore::put` один раз или явно похоронить сплит A2; сначала свести
   1 MiB vs 384 KiB.
2. history:// vs session_search — один канонический шов; второй хендлер не минтить.
3. (scheme,path,capability) требует обогащения Policy/Hook событий — блокер PR 4.4.
4. Sidecar нужны новые события + outbox; сегодня только Rewound/ApprovalRequested.
5. PR 4.7a — greenfield (registry/semaphore/roles); LEGACY pi-agent семантику не переносить вслепую.
