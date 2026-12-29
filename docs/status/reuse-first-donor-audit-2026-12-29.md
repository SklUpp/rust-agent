---
title: "Reuse-First donor audit: omp2/blyzer, OMP TS, legacy (2026-12-29)"
kind: status
status: historical
date: 2026-12-29
updated: 2026-12-29
domain: cross-platform
---

# Reuse-First аудит доноров: omp2/blyzer, OMP TS, legacy

Аудит read-only (5 параллельных scout-ов), HEAD `bfbd745d`. Закрытые зоны
пропущены: edit_core/hashline, базовый ArtifactStore, MemoryStore +
`memories_fts_au`, web_fetch/find, session_search, WorkspaceFileIndex.kt,
FileIcons, pi-vcs/gix 0.91.

## 1. Инвентарь доноров и License Gate (D83)

Фактический путь Rust-донора: `~/tmp/omp2-blyzer` (ожидавшийся
`~/tmp/omp-blyzer3` — NOT FOUND; рядом `~/tmp/omp2-src/` — подмножество).
OMP TS: `~/omp-ts-latest`.

| Донор | Путь | SHA/Тег | Лицензия | Запрещённые deps | Вердикт D83 |
|---|---|---|---|---|---|
| omp2/blyzer | `~/tmp/omp2-blyzer` | `c2ebfb06…` / ветка `omp2` | MIT (`LICENSE:1-5`, `Cargo.toml:11`), 72 крейта | Нет aws-lc-rs/openssl-крейта/GPL в lock; есть bzip2/libbz2-rs-sys, openssl-probe (probe only); workspace несёт gix/hyper/rusqlite/russh (ring) | **ALLOW_PORT** для чистых модулей; A-attach дисквалифицирован портативностью, не лицензией. CHECK_NOTICES: bzip2/MPL-пакеты вне rust-agent allowlist (`im/bitmaps/sized-chunks`) — LICENSE_BLOCKED для этого кода |
| omp2 (upstream) | `~/tmp/omp2-src` | `2f92f3b5…` / ветка `omp2`, remote `can1357/oh-my-pi` | MIT (только Stencil Labs 2026), `Cargo.toml:10`, 46 крейтов, version 0.1.0 | Тот же скан: нет aws-lc-rs/openssl/GPL | **ALLOW_PORT**; blyzer — форк этого дерева (v2.0.0/72), src меньше при той же логике ядра |
| OMP TS | `~/omp-ts-latest` | `a5437f9f…` / main | MIT (`LICENSE:1-5`, `package.json:5`) | Нет aws-lc-rs/GPL; TS deny разрешает bzip2-1.0.6 глобально (расходится с rust-agent) | **ALLOW_PORT** на уровне идей/алгоритмов; attach в Rust невозможен |
| Legacy pi-agent/aragent | `crates/pi-agent`, `crates/aragent` | in-repo, заморожены | MIT (`LICENSE:1`) | rmcp 3.9.0 Apache-2.0 (vendored) — разрешён | **ALLOW_PORT** алгоритмов; целые файлы отклонены ранее по размеру/связности |

D83 как написан (`deny.toml:24-47`, `about.toml`): allow 0BSD/Apache-2.0/
Apache-2.0-LLVM/BSD-2/BSD-3/BSL-1.0/CC0/CDLA-Permissive-2.0/ISC/MIT/
Unicode-3.0/Zlib; MPL-2.0 — только package-scoped (`uluru`, `option-ext`);
MIT-0 и bzip2-1.0.6 запрещены по умолчанию. Шире брифа по списку, уже по MPL.

## 2. Сводная матрица Reuse-First

| Подсистема (PR/Track) | Лучший донор (`repo:path:line` + LOC) | Альтернативы | Вариант | Берём | НЕ берём | Совместимость с engine |
|---|---|---|---|---|---|---|
| OutputSink → artifact:// (P1-2/A2) | TS `streaming-output.ts:777-796` 60/25 split + marker `:619-624` (файл 1910 LOC); blyzer `clamp_text dispatch.rs:3729-3749` 512B/line + `utf8_prefix:3773` | legacy `pi-agent/eval/output.rs:159-295` (~136 LOC, head-only) | **B** | settle-time `bound_output`: put в ArtifactStore 1 раз, inline 60% head/25% tail по границам строк, footer `[raw output: artifact://<id>:raw]`, 512B line clamp; ~300–400 LOC diff | blyzer `OutputStream` (~185 LOC, DOM/CAS sync), TS streaming sink (~600 LOC), `artifact://sha256/<hex>` minting | Полная: порт `ArtifactStore ports.rs:1781` уже есть; read-side `artifact://:raw` `read.rs:706` есть |
| Per-actor ToolRegistry (P1-1) | legacy алгоритм `pi-agent/tools/task.rs:3480-3510` (fail-closed subset) | — | **A** алгоритм | `ToolRegistry::subset()` ~25 LOC + проброс `&self.registry` в `engine.rs:295` и `tool_scheduler.rs:~530` (сейчас 2 из 3 путей хардкодят shared) + `tool_definitions_for` | blyzer cfg/con machinery (`driver/subagent/settings.rs:602-645`) | Полная; `shared_registry()` остаётся host/test default |
| TaskTool roles (PR 4.7a) | blyzer prompts `crates/agent/prompts/roles/{scout,reviewer,task}.md` + TS `agents.ts:13-63`, `types.ts:297-310` | — | **B** | статическая таблица ролей explorer/reviewer/worker (~30 LOC), `spawns` списки; `lsp` выкинуть (нет в реестре) | cfg-script wiring (`spawn.rs:1249-1285`), detached-job delivery (4.7b+) | Полная (чистые данные) |
| Semaphore subagents | TS `parallel.ts:140` Semaphore (файл 220 LOC) | blyzer admission-reject `spawn.rs:840-872` | **A** | abort-aware acquire (waiter снимается при cancel) поверх `tokio::sync::Semaphore` raced с `wait_cancelled` | blyzer job-board admission (нет Semaphore типа) | Полная, новых deps не надо |
| Depth guard | TS `canSpawnAtDepth types.ts:291-293`; blyzer `task_withheld settings.rs:545-548` | — | **A** | `MAX_SPAWN_DEPTH=2` отдельно от `MAX_NESTED_DEPTH=8` (`ports.rs:975`); у лимита `task` просто withheld из реестра ребёнка | — | Полная |
| Cancel propagation (subagent) | legacy `task.rs:3094-3118` biased-select finalize (~25 LOC) | blyzer CancellationToken tree `spawn.rs:355` | **A** legacy | biased `select!`: parent-cancel проверяется ДО первого poll; после cancel тот же pinned future дожимается (cleanup не дропается); child watch форвардится от parent (~15 LOC) | `tokio-util` dep + `omp-agent` RunControl (B/C целиком) | Полная (watch уже есть) |
| State isolation (subagent) | blyzer `settings.rs:569-590` (parent picture в inherited слое) | — | **A** паттерн | ребёнок = новый `SessionActor` с клонированными `Arc<dyn>` портами и СВЕЖИМИ snapshot/staging/todo/hashline stores; родительские Arc мутабельного состояния не шарить никогда | blyzer EnvClient worktree + seed-child cfg machinery (`omp-envd`/`omp-proto`) — C | Шов уже есть (`session_actor.rs` new + `make_tool_context`) |
| ToolProgress (subagent) | engine `ToolProgress` buffer `tool_scheduler.rs:32-36` + событие `domain.rs:1593-1594` (уже есть) | blyzer `Update{id,status}` `tools/task.rs:177-184` (status-only, слабее) | **A** reuse | child `ToolUpdate` маппится в parent progress callback с префиксом `[child-id]` через существующий буфер | flume-канал blyzer; новые event-типы не нужны | Полная, ничего нового |
| Возврат результата + ID | blyzer `ChildResult tools/task.rs:228-260` + `Payload::Settled\|Started :288-308`; `normalize_id/allocate_id spawn.rs:1526-1562` (~35 LOC); legacy envelope `task.rs:3120+` usage-first | TS `output-manager.ts:30-143` (179 LOC) | **B** | foreground `Settled` envelope: usage-элемент ДО `<output>` (иначе byte-cap обрежет счётчики); ID: charset-фильтр + cap 32 + `-2/-3` суффиксы поверх `unique_id` | detached-job delivery (4.7b+); TS fs-seeding аллокатора (`node:fs`) | Полная |
| max_steps / budget | blyzer `soft_request_budget=200 settings.rs:454,487` + hard `max_runtime_ms` (`:452`); `max_steps` NOT FOUND | — | **B** (отложить в 4.7b) | `RunControl`-lite: deadline + счётчик запросов на вершине child loop (~30 LOC) | blyzer RunControl целиком | Полная, но в 4.7a не обязательно (depth+concurrency достаточно) |
| Sticky prefix / KV | blyzer `prompt/slots.rs:28-37` (372 LOC) + `roster.rs:1-21` ADR 0024 (278 LOC) | TS `session-tools.ts:486` | **B** | модель слотов (name/class/owner/priority + BandHash) + правило latched roster дословно | привязка к `omp_dom`/`omp_proto`/`omp_scribe` | Engine (pure после отрыва Dom-связки) |
| VFS routing (P1-3) | blyzer `read/selector.rs:476` literal-prefer probe + `ResolverTable::list:919-950` bounds (1574 LOC файл); TS `utils/read-selector.ts:117` portAuthority | legacy reserved list `pi-agent/internal_urls.rs:53-54` | **C+фрагменты** | в текущий роутер: `list` capped + TS portAuthority one-liner + literal `:` probe (закрывает `read.rs:61-68`) | blyzer 20-variant Scheme enum/strum, TS protocol-per-file sprawl; `:outline` в blyzer NOT FOUND | Полная (read-side) |
| Policy `(scheme,path,capability)` (P1-3) | blyzer `policy.proto:118-122` DocEffects write_globs + candidate-judging `tools/read.rs:736-748`; envd capabilities `envd/policy.rs:34-50` | android `BashAwarePolicy policy.rs:73-83` (только bash/eval) | **B-extend** | `CallSubject{scheme,path,capability}` на engine-шве; hard rule `.aragent/hooks/**` write ⇒ Ask всегда (вкл. YOLO); judging по всем `;`-кандидатам | единый `(scheme,path,capability)` struct у доноров NOT FOUND — собирается из фрагментов | Да, через defaulted `evaluate_subject` (не ломая android-обёртку) |
| Hooks gate PR 4.4 | blyzer downgrade `plugin_hooks.rs:1429-1443` (allow→Defer) + pre-approval `:54-57`; contract `contract/hooks.rs:72-110` (2189 LOC) | legacy loader `pi-agent/hooks.rs:160-180`, `aragent/config.rs:4684-4734` | **A-mapping + B-механика** | legacy loader/runner механика (fail_closed, argv-no-shell, cap 1MiB, process-group timeout) + blyzer-таблица понижения; Allow-path удалить | legacy `PermissionDecision::Allow` + bypass `aragent/approve.rs:777` — дословный legacy = GATE FAIL | Да: `HookDecision` без Allow уже (`hooks.rs:39-48`) |
| Runner qjs | legacy `pi-agent/eval/runners/runner_qjs.js` (407 LOC) — единственный JS-донор | blyzer Python-only (`envd/eval/process.rs:75`), qjs NOT FOUND | **B** | `EvalLanguage::Js` + staging как runner.py; `BashAwarePolicy` хард-денай не-py (`policy.rs:46-52`) снять за гейтом | blyzer ничего (нечего брать) | Host (android); секвенировать ПОСЛЕ policy+hooks |
| settings.catalog (PR 4.6) | blyzer `con/spec.rs:90-123` VarSpec + `layers.rs:33-62` Origin scopes + caps `driver/cfg.rs:44-47` (1004 LOC) | legacy contract `aragent-jni/bridge.rs:351-381` `{settings:[…]}` redaction/null-delete; TS live-reload `settings.ts:1653-1678` (5097 LOC) | **B** | engine `settings` модуль: статическая таблица `&[SettingDef]` по форме VarSpec + legacy JSON-контракт; live-reload = host re-fetch (уже есть `AppNavHost.kt:201,356`) | `config_cmd` монолит (~3400 LOC), omp-con (linkme/omp-core), TS registry effect-graph, engine watcher | Полная (чистые данные) |
| SkillStore + импорт | legacy cascade `aragent/skills.rs:12-17` (native→claude→agents→codex; файл 1713 LOC) | blyzer `driver/discovery/skills.rs` 2142 LOC (envd/ext deps) + AGENTS.md/CLAUDE.md walk-up `discovery/rules.rs:200-246` | **B/C** | engine snapshot остаётся; extra roots — host-scanner enum (`aragent-android/skills.rs:3-13` расширить); AGENTS.md cascade — тот же enum (rules roots) | blyzer plugin/marketplace discovery; `.mcp.json`-как-скилл (это MCP host config, `blyzer app/cli.rs:2281-2288` scope Root) | Полная (host-side) |
| memory:// handler | blyzer `envd/tool_url/memory.rs:14-15` bounds 100 rec/1MiB (229 LOC) | legacy `aragent/memory_protocol.rs` (list/search/`<id>`, write guards `:186-237`) | **B** | engine `MemoryUrlHandler` ~100 LOC поверх `MemoryPort ports.rs:2108` (root/bank/record проекция) | legacy protocol+SQLite (rusqlite banned в engine) | Полная |
| Session export zip | legacy `aragent/session_export.rs` (202 LOC: session.json+transcript+blobs) | blyzer HTML `render_cmd.rs:86-108` (896 LOC) | **A/B/C** | MD/JSONL уже сделан (`tools/session_search.rs:144`, `store/search.rs:228`); zip — host/JNI слой | HTML/TUI рендереры в engine | Сделано |
| Rich Display `displays[]` | host `eval_kernel/port.rs:68-137` EvalDisplayOutput + blob CAS `store/blob.rs:19-21` (local) | blyzer `tools/render/misc.rs:476-500` TUI-only | **B** | bounded `details.displays[] {kind,mime,text\|blob_sha}` от host-коллектора; info сейчас флаттенится в текст (`port.rs:154-193`) | blyzer El/TUI renderer | Канал `details: Value` есть; payload новый |
| DeferredRegistry/ToolSearch | blyzer journal-derived activation `session/components/lifecycle.rs:199` + ADR 0004 | TS provider wire types only | **C** (активация B) | activation-from-journal-tree паттерн; searchable catalog — новое | готового реестра нет нигде (NOT FOUND ×3) | Активация — engine journal; каталог — host |
| Sticky prefix | см. выше | TS session-tools byte-stable | **B** | модель слотов + latched roster | Dom/proto связка | Engine pure |
| Circuit breaker (repeat tool+args @ tree_oid) | blyzer `CrossTurnLoopGuard ai/recovery/repetition.rs:333-423` (778 LOC) fingerprint name+args+result | — | **C** (скелет B) | canonical fingerprint + consecutive-repeat limit в engine (pure hashing) | tree_oid-гейт NOT FOUND у доноров — новое; fingerprint включает result, не только args | Engine pure |
| SQLite outbox/sidecar | NOT FOUND везде; есть только `extraction_jobs` pattern `memory/store.rs:578` | — | **C** | новое в host-крейте + `OutboxPort` в engine; enqueue-atomically паттерн | blyzer memory queue переносить не нужно (зона закрыта) | Host только (rusqlite banned) |
| MCP client (Track B) | legacy rmcp 3.9.0 Apache-2.0 (`pi-agent/Cargo.toml:29`, vendored) ~7012 LOC | blyzer hand-rolled `envd/mcp/mod.rs` 1461 + transport 681 (hyper/reqwest) | **A legacy→host** | legacy rmcp в host-крейт как есть; у blyzer взять bounded subscription + fail-closed continuity | blyzer proto/cache closure; rmcp в engine запрещён | Host only; `McpPort` trait в engine |
| Headless server WSS/SSE | blyzer UDS protobuf (`envd/server/session.rs:1554-1629`) + `after_sequence` replay `envd/mcp/mod.rs:519-547` | — | **C** (replay B) | bounded history + after_sequence + fail-closed reopen семантика дословно | WSS/SSE и `client_msg_id` NOT FOUND у доноров — новое | Host only (hyper banned) |
| SSH adapter | blyzer `ssh/lib.rs` 1766 LOC (russh 0.63 ring, pinned host-key `:54-72`, bounded ops) | rust-agent уже russh 0.66 ring (`Cargo.toml:308`) | **B** | HostConfig/pinning/bounded-limits дизайн | russh в engine запрещён (`SshPort` trait — да) | Host only |
| L11b screens (LEGACY) | `ProjectsPaneLayout.kt:3-14`, `ChatSheets.kt:259-266` tree, `SessionsViewModel.kt:197-223` exportZip/SAF, `AgentSettingsSheet.kt:1031` logs | — | **LEGACY B** | tree-flatten/active-path, SAF flow, filter/expansion-key логика — концепции на MD3 | весь Compose-код как есть; HTML export | Android UI слой |

## 3. Детальная проработка ближайших 3 PR

### P1-1: Per-actor ToolRegistry + PR 4.7a core (~200–280 LOC engine)

- Источник: legacy subset-алгоритм `pi-agent/tools/task.rs:3480-3510`; Semaphore
-  TS `parallel.ts:140`; depth TS `types.ts:291-293` + blyzer withheld-tool
  `settings.rs:545-548`; cancel legacy `task.rs:3094-3118`; envelope ordering
  legacy `task.rs:3120+` (usage до `<output>`); роли blyzer prompts.
- Изменения: `ports.rs` — `ToolRegistry::subset()` fail-closed + неизвестный тул
  = ошибка, `tool_definitions_for(&registry)`; `session_actor.rs:223` —
  конструктор принимает `registry: Arc<ToolRegistry>`;   `engine.rs:295` и `tool_scheduler.rs:~530` перестают хардкодить shared (иначе фильтрация молча
  игнорируется на 2 из 3 путей); role table + `MAX_SPAWN_DEPTH=2`;
  runner-скелет: `tokio::Semaphore` reject-over-limit, child watch-forward,
  foreground `Settled` envelope. Detached/hub — 4.7b+. Изоляция: ребёнок —
  новый актор со свежими stores (не клон родительских Arc); прогресс —
  child ToolUpdate в parent callback с `[child-id]` префиксом (новый код не нужен);
  бюджет (`soft_request_budget` blyzer) — в 4.7b.
- Камни: `depth-0` путь идёт мимо actor-поля — главная ловушка; cancel-гонка
  (biased select: parent-cancel ДО первого poll, pinned future не дропать);
  `lsp` из blyzer reviewer prompt — тула нет в реестре, subset обязан падать.

### P1-2: OutputSink → artifact:// (~300–400 LOC diff, B)

- Источник: TS `streaming-output.ts:777-796,619-624` (split/marker),
  blyzer `dispatch.rs:3729-3749,3773-3782` (line clamp, utf8_prefix),
  legacy `OutputSink` как shape-proof. Attribution MIT-обоим.
- Изменения: новый settle-time модуль в engine tools layer (~180–260 LOC):
  fast-path если влезает в `max_output_bytes` 256 KiB (`engine.rs:105`);
  иначе один `ArtifactStore::put` (`ports.rs:1783`), inline 60/25 по границам
  строк + `[…NB elided…]` + footer `[raw output: artifact://<id>:raw]`;
  512B/line clamp; замена ~10 call-site `truncate_head/truncate_text`.
  Тесты ~80 LOC.
  - Камни: бюджет inline считать по `parcel_cost` (UTF-16 escaped), не по сырым
   байтам [INFERENCE — сверить с `bridge.rs parcel_cost()`]; проверить, каппит
   ли `FsArtifactStore::put` размер (8 MiB `ports.rs:1733` документирован как
   READ cap); дедуп: blyzer CAS-блобы дедупятся по sha256 бесплатно, rust-agent
   `ArtifactStore` нумерует per-session — dedup НЕ обещать, put на каждый spill
   (файл локальный); `max_text_bytes` 1 MiB (`engine.rs:106`) — arg-side, не трогать.
  Итог снимает конфликт: событие ≤256 KiB + footer гарантированно влезает в
  384 KiB admission (`bridge.rs:391`) без drop+resync.

### P1-3: Policy/HookPipeline `(scheme,path,capability)` + PR 4.4 Gate

- Источник: blyzer `plugin_hooks.rs:1429-1443` downgrade allow→Defer/Continue +
  `:54-57` pre-approval; legacy loader `pi-agent/hooks.rs:160-180` +
  `aragent/config.rs:4684-4734` (механика без Allow); qjs
  `pi-agent/eval/runners/runner_qjs.js` (407 LOC) — только после гейта.
- Изменения: `CallSubject{scheme,path,capability}` выводится из tool+args на
  engine-шве (read/write/edit уже парсят path), `Policy::evaluate` получает
  subject через defaulted `evaluate_subject` (android `BashAwarePolicy`
  1579 LOC не ломается); hard rule: write/edit под `.aragent/hooks/**` ⇒ Ask
  всегда, включая YOLO; candidate-judging для `;`-батчей (`read.rs:736-748`
   blyzer). Capability-словарь blyzer (`envd/policy.rs:34-55`:
  `env.exec/env.fs.read|write/env.doc.read|write/env.search/env.net` +
  CONTROL `policy.write/approvals.decide` operator-only) — как vocabulary для
  CallSubject.capability; fail-closed subscription masks контракта
  (`contract/hooks.rs:1214,2019`) — как семантика подписки. Hooks:
  subprocess-адаптер на `HookPipeline` (legacy механика:
  fail_closed, argv-no-shell, output cap 1 MiB, timeout process-group);
  таблица понижения: allow→Continue, ask→policy re-check, deny→Block.
  Явно УДАЛИТЬ `PermissionDecision::Allow` семантику (`pi-agent/hooks.rs:456`,
  `aragent/approve.rs:777` bypass).
- Камни: дословный legacy = GATE FAIL (bypass); дословный blyzer contract =
  непереносим (deps), переносится только семантика; qjs включать только после
  policy+hooks (иначе JS-хуки откроют bypass); `BashAwarePolicy` eval-token
  scan распространить на JS-клетки.

## 4. Находки для PR 4.6 и R&D / Треков B–D

- **settings.catalog (B):** форма VarSpec (`con/spec.rs:90-123`: name/desc/ty/
  default/min/max/flags/hint/validate/meta с ui.tab/group/label + legacy.path)
  + Origin-слои (`layers.rs:33-62`: engagement>session>class>inherited>
  project>archive>default) + caps файлов (`cfg.rs:44-47` 256 KiB/4 MiB).
  Live-reload в blyzer NOT FOUND (re-run exec_configs); TS watcher
  `settings.ts:1653-1678` — донор механики, не портируется (host re-fetch уже есть).
- **SkillStore:** каскад legacy `aragent/skills.rs:12-17` как host-scanner enum;
  blyzer discovery 2142 LOC — C по deps. `.mcp.json` импорт — MCP host scope
  (`blyzer app/cli.rs:2281`), не SkillStore. AGENTS.md/CLAUDE.md walk-up —
  blyzer `discovery/rules.rs:200-246`, те же roots что skills cascade.
- **memory://:** blyzer bounds-проекция (`envd/tool_url/memory.rs:14-15`) как
  форма; engine handler ~100 LOC поверх MemoryPort.
- **Rich Display:** локальный host-коллектор уже есть — проброс в
  `details.displays[]`, не порт TUI.
- **Sticky prefix (B):** slots+roster модель — единственный чистый донор
  KV-стабильности; rules дословно, типы переписать.
- **DeferredRegistry:** готового нет нигде; брать только journal-derived
  activation (`lifecycle.rs:199`) + ADR 0004 rationale.
- **Circuit breaker:** скелет `CrossTurnLoopGuard` (`repetition.rs:333-423`);
  tree_oid-гейт — новое.
- **MCP (Track B):** legacy rmcp 3.9.0 (Apache-2.0, уже vendored) чище и злее
  blyzer hand-rolled JSON-RPC (1461+681 LOC + transports); у blyzer брать
  env-scoped authority + bounded subscription 64/256.
- **Server:** `after_sequence` replay + fail-closed ContinuityLost
  (`envd/mcp/mod.rs:519-547`) — дословная семантика; WSS/SSE/`client_msg_id` — новое.
- **SSH:** russh+ring уже в обоих деревьях (`blyzer Cargo.toml:229` 0.63,
  rust-agent 0.66) — брать HostConfig pinning/bounds дизайн, код host-side.
- **L11b (LEGACY):** tree-flatten (`ChatSheets.kt:259-266`), SAF export flow
  (`SessionsViewModel.kt:197-223`), log filter/expansion keys
  (`AgentSettingsSheet.kt:1043-1083`) — концепции на MD3; Compose-код мёртв.

## 5. Решения и развилки перед переносом

| Узел | Вариант A | Вариант B | Рекомендация |
|---|---|---|---|
| Semaphore admission | Queue (TS `parallel.ts`) | Reject-over-limit (blyzer `spawn.rs:840-872`) | **B** — `task`-тулу быстрее ошибка, чем очередь на 4 ГБ |
| Inline-бюджет OutputSink | Сырые байты ≤256 KiB | `parcel_cost` UTF-16-escaped ≤384 KiB | **B** — сверить с `bridge.rs parcel_cost()` до фиксации числа |
| Policy сигнатура | Ломающее расширение trait | defaulted `evaluate_subject` + legacy fallback | **B** — android обёртка 1579 LOC не ломается |
| settings live-reload | Engine stat-watcher (TS 5k класс) | Host re-fetch catalog (уже есть) | **B** |
| MCP стек | legacy rmcp 3.9.0 → host | blyzer hand-rolled envd | **A-legacy** — уже vendored+tested; blyzer только дизайн subscription |
| history:// vs session_search | Новый history:// хендлер поверх журналов | Остаться на session_search/export | **B** — шипнуто и работает; history:// только при явном решении Чаты 3 |
| ArtifactStore put cap | Ограничить put 8 MiB | Разрешить ranged beyond (read cap задокументирован) | Проверить `FsArtifactStore::put` до P1-2; рекомендация — cap put с явной ошибкой |
| qjs в eval | Сразу с Js-вариантом | После P1-3 policy+hooks | **B** — иначе bypass до гейта |

Все доноры MIT/Apache-2.0 — LICENSE_BLOCKED элементов нет, кроме точечных
bzip2/MPL-пакетов вне rust-agent allowlist. Дисквалификатор везде один —
портативность (omp-* граф, hyper/reqwest/rusqlite в engine), не лицензия.

### Запись: полнота и перепроверка (2026-12-29, parent)

- TS-якоря перепроверены лично по дереву `~/omp-ts-latest`: streaming-output
  1910 LOC, caps `:13/:16/:19`, `truncateMiddle :634`, `enforceInlineByteCap :777`;
  Semaphore класс `parallel.ts:140` (файл 220); `canSpawnAtDepth types.ts:291`;
  portAuthority `utils/read-selector.ts:117`; settings.ts 5097 LOC,
  `startWatching :1666`; `hooks.json` в TS — 0 файлов (grep по packages).
- Legacy-якоря перепроверены лично: `task.rs` 6499 LOC, `READ_ONLY_TOOL_NAMES:3480`,
  `is_read_only_agent:3508`, `await_finalize:3094`, `task_result_envelope:3126`,
  `usage_element:3160`; `pi-agent/hooks.rs` Allow `:456`, bypass-комментарий `:315-317`;
  `aragent/approve.rs:777`; `aragent/config.rs` discover `:1654`, script_hooks `:4684`;
  `skills.rs` каскад `:12-17` (1713 LOC); `session_export.rs` 202 LOC;
  `aragent-jni/bridge.rs:351`; `runner_qjs.js` 407 LOC; `eval/output.rs`
  ARTIFACT_MAX_BYTES `:23`, OutputSink `:159`, finish_text `:262`;
  vendored rmcp 3.9.0 Apache-2.0 (`crates/vendor/rmcp/Cargo.toml:16,28`).
- Пробелы записи, закрытые этой правкой: строки cancel/isolation/progress/
  result-ID/max_steps для P1-1; capability-словарь + fail-closed masks для P1-3;
  AGENTS.md cascade для SkillStore; dedup-оговорка для P1-2.
- Открытый остаток записи: отдельный репо `omp2` (`~/tmp/omp2-src`) — повторный
  проход по нему добавлен после завершения (раздел 1 дополнится строкой донора
  и дельтой к blyzer-FOUND/NOT FOUND замаппингов).

### Двойной репо omp2-src vs omp2-blyzer (revived scout, 2026-12-29)

Отношение: blyzer — форк `can1357/oh-my-pi` ветки `omp2`, позже и больше
(src: 46 крейтов v0.1.0; blyzer: 72 крейта v2.0.0, superset + contract-экстракция,
`adw://`, Claude plugin hooks, TLS transport, roster latch, serve gateway auth).
[INFERENCE по remotes/superset/version; shallow clones не доказывают ancestry.]

- **Streaming (1): SAME ядро, src меньше.** `DispatchPolicy` дефолты идентичны
  (src `agent/src/dispatch.rs:82-170` vs blyzer `:80-127`); `clamp_text`
  src `:3290` vs blyzer `:3729`; `utf8_prefix` src `:3339` vs blyzer `:3773`;
  `SpilledOutput` идентичен; `truncate_middle` на той же строке
  `directors/advisor.rs:1119` в обоих. dispatch.rs 3593 vs 4527 LOC.
  **Лучший донор элемента (1) — omp2-src.**
- **Subagents (2): SAME; NOT FOUND подтверждены в обоих.** `Semaphore` как
  subagent-гейт — NOT FOUND в обоих (tokio Semaphore только в envd);
  `max_steps` — NOT FOUND в обоих (есть `soft_request_budget=200`,
  `max_concurrency=32`, `max_recursion_depth=2` в `TaskSettings` обоих деревьев).
  Role enum: НЕ отсутствует — переехал в `omp-contract` (blyzer
  `registry.rs:9` import `SessionRole`; src локальный `registry.rs:121`).
  Промпты ролей идентичны. `TaskTool` имя типа NOT FOUND в обоих (контракт —
  `SpawnRequest` + `JobKind::Subagent`).
- **VFS (3): DIFF только `adw://`.** Enum схем: src 20 вариантов
  (`resolver.rs:188-232`, canonical) vs blyzer 21 (+Adw, `:181-228`).
  `Resolve::list` SAME. `:outline` NOT FOUND в обоих. Dedicated
  MemoryResolver/HistoryResolver нет ни в одном дереве (minting схем SAME).
  **Лучший донор (3) — omp2-src**, если не нужен `adw://`.
- **Policy/Hooks (4): ядро SAME, hooks.json ONLY-IN-BLYZER.** `HookDecision`/
  `is_legal_in` дословно (src `agent/src/hooks.rs:87-118` vs blyzer
  `contract/src/hooks.rs:87-118` — разница только extraction в `omp-contract`).
  Claude `hooks.json` loader — только blyzer (`ext/src/claude_hooks.rs:1`,
  plugin events downgraded `:610-613`); термина `plugin_hooks` нет в обоих.
  qjs/JS runner NOT FOUND в обоих — framing «blyzer Python-only» не подтверждён;
  fork-дельта именно в ext/Claude-плагинах, не в раннере.
- **Settings/skills (5): con SAME, skills DIFF.** `VarSpec` src
  `con/src/spec.rs:81` vs blyzer `:95`. `SkillStore` имя типа NOT FOUND в обоих
  (типы `SkillLevel/SkillSource/Skill`). Blyzer-only: Agent Plugins +
  marketplace источники (`discovery/skills.rs:3-10`).
- **Composite (6):** термин «sticky» NOT FOUND в обоих (эквивалент — prompt
  slots SAME); roster latch ONLY-IN-BLYZER (`agent/src/roster.rs:1-63`);
  `DeferredRegistry`/SQLite outbox/WSS-SSE — NOT FOUND в обоих;
  circuit breakers SAME (`envd worker.rs ControlRestartBreaker`);
  MCP `rmcp` NOT FOUND в обоих (hand-rolled везде);
  транспорты: база UDS+TCP SAME, blyzer-only TLS-TCP (`rpc/src/tls.rs` 19.7 KB
  vs stub 1.6 KB) + serve gateway auth; SSH russh 0.63 ring+rsa SAME
  (src `Cargo.toml:204-205` = blyzer `:229-230`).

Изменения к прежним маппингам аудита: (a) элемент (1) лучше брать из omp2-src
(идентичная логика, меньше LOC); (b) role enum — relocation, не отсутствие;
(c) hooks.json loader — blyzer-only дельта (важно для P1-3: механика та же,
single donor); (d) все NOT FOUND по Semaphore/max_steps/:outline/Deferred/
outbox/WSS — tree-invariant, форк их не закрывает.

## Координация с текущими работами

- P1-1/P1-2/P1-3 — следующие 3 PR по приоритету; P1-3 гейтит qjs (PR 4.4 остаётся стоп до него).
- CI на `bfbd745d` — фон (`proc://sh-7`); docs-коммит локальный до зелёного.
- PR 4.6 разблокируется B-дизайном settings без `config_cmd`.
