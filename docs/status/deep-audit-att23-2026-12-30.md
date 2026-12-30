---
title: "ATT-23: закрытие [CHECK]/[H] прошлого аудита и проход по донорам (omp-ts upstream, omp2, codex, goose, opencode)"
kind: status
status: active
date: 2026-12-30
updated: 2026-12-30
domain: cross-platform
---

# ATT-23: доанализ незакрытого + переиспользование доноров

Read-only аудит на HEAD `6f20c446bb` (локальный main; кодовые коммиты
после базы аудита — только docs `b4423ee5`, код не менялся). 6 скаутов:
Трек 1 — `SoleAmphibian` (проверки 1–4), `GoodRoadrunner` (5–8),
`ConfidentialCoyote` (9–12); Трек 2 — `BindingBass` (omp-ts fresh
upstream `0e29f2ba`, +677 коммитов к пину `a5437f9f`), `CentralCardinal`
(omp2/codex/goose), `ShyDragonfly` (opencode UI + targeted). Сырые
выходы целиком без сжатия — `deep-audit-att23-scouts-raw-2026-12-30.md`
(sentinel-diff чист по всем семи телам: 6 скаутов + пасс-2).
Родитель выборочно перепроверил
якоря: `isCrashExit` (`ProcessDiagnostics.kt:319`), вызов
`evict_to_budget` (`blob.rs:101`), `ensure_only_keys` (`args.rs:466`),
`drain.await` (`shell.rs:328`), `ToolLimits`/`prepare`
(`ports.rs:905-908,1213`), `rewind_preview_empty` (`strings.xml:98`).
Жёсткие фильтры брифа соблюдены скаутами (уже сделанное не предложено,
Permanent Rejects не предлагаются, лицензии сверены по LICENSE на SHA).
Тяжёлых сборок не запускалось.

Повторный проход `BindingBass` (секция `BindingBassPass2` в raw)
уточнил картину: TTSR (`StreamRule`, `hooks.rs`) и host-пайплайн
hooks L0–L3 у нас **есть, wired в прод-вызовы** (`turn_loop.rs:424`
`check_stream_rules`, pipeline в `app_host.rs:211`), **но
прод-установщиков правил/хуков нет** (`add_stream_rule`/`set_hooks` —
только тесты; AppHost по умолчанию держит пустой `HookPipeline`) —
отсутствуют и контент слоя, и user-facing слой
(JS-модули/discovery/событийная поверхность);
формулировка Q2 в §6 скорректирована соответственно. Механики
пасса-2 (intent-поле, retry/compaction константы, advisor, secrets-
проекция, blob-слой) внесены строками T2A-18..28 в §2, rejected — в §4,
гейченные — в §5.

## 1. Трек 1 — таблица 12 проверок

| # | Пункт | Факт в коде (file:line) | Вердикт | Минимальный фикс |
|---|---|---|---|---|
| 1 | Краш-фильтр `ApplicationExitInfo` | `ProcessDiagnostics.kt:319-331`: `status != 0` + allowlist {CRASH 4, CRASH_NATIVE 5, ANR 6, LOW_MEMORY 3, EXCESSIVE_RESOURCE_USAGE 9}; тот же предикат — pruning `:333-355`, ingestion `:193`. `exitReasonName :422-442` знает FREEZER(14), нет 17. Тесты пинят исключения (`ProcessDiagnosticsTest.kt:13-38`) | **Риск**: гейт `status!=0` для allowlist-причин безвреден (системные киллы идут сигналом, status=9); реальный вред — дыры allowlist: `REASON_MEMORY_LIMITER`(17) отбрасывается всегда, LMK-fallback `SIGNALED`(2)+SIGKILL не в allowlist. FREEZER/INITIALIZATION_FAILURE — Норма/Уточнено по назначению фильтра | ~8 LOC / 1 файл + тест: снять `status!=0` для allowlist-причин, добавить литерал `17` (API 37.2 при compileSdk 37.1), keep SwipeUpClean |
| 2 | Go-патч памяти `:router` | `0002-android-runtime.patch:27-28` (88 MiB, GC 50), тюнинг `:91-116`. Невалидный непустой env → **no-op** (ни user, ни дефолт не применяются). Тестов патча нет; CI `android-apk.yml:350-357` гоняет `go test ./...` только host-модуля, `android.go` под `//go:build android` исключён. Вызов `ApplyRuntimeTuning()` — `0005:25`, без `sync.Once` | **Риск**: fail-open env; ноль CI-покрытия тюнинга. GC-thrash при live ≳58.7 MiB (inference из GOGC/GOMEMLIMIT, не замер) | ~10 LOC патча: fallthrough на дефолт при невалидном env, `off`→MaxInt64; host-тесты парсера в `.cpa-src` + CI-шаг |
| 3 | Idle-fence `bridge.overflow` | Резерв 64 control-слота (`bridge.rs:38-49`), маркер в голову батча (`:493-565`). Resync закрыт при `running`/approval/ask (`AgentChatViewModel.kt:2697-2707`); stale-probe 30s тишины требует ещё `approval==null` (`:2909-2928`). Движок mid-turn отвечает `running:true` и на гейте (`session_actor.rs:929-934`); `session.status` не отдаёт gate-pending (`app_host.rs:614-660`) | **Баг подтверждён** (потерянный `ApprovalRequested` = вечный hang UI; потерянный `TurnFinished` = Норма, ~30s) | Kotlin ~15 LOC (дедлайн по первому pendingOverflow) **недостаточно одна**: нужен engine re-emit гейта в `SessionStatusResult` (~20 LOC, `protocol.rs`/`app_host.rs:638-660`) |
| 4 | Blob-CAS `evict_to_budget` | **Вызывается в продакшне**: `blob.rs:101` в `put()`, best-effort, только dedupe-miss (`:90-94`) и при успешном `referenced_blob_shas`. Бюджет 256 MiB (`:32`), grace 60s, referenced не эвиктится (`:224-260`). Полный GC — только `delete_sync` (`store.rs:274-286`); оба абортятся при нечитаемом журнале. Окно pre-crash: `put`→journal append (`journal.rs:284→310`) | **Норма** + остаток Риск (dedupe-hit не триггерит eviction; `.gc-*/.evict-*` мусор после краша пропускается навсегда) | Опционально ~10 LOC: evict также на dedupe-hit при переполнении или sweep на `open_writer_sync` |
| 5 | Memory SQLite | **5a Норма**: ровно 1 `Connection` на процесс (`memory_store.rs:293-298,336`), порт host-wide из agent dir (`bridge.rs:1445-1450`), ≤3 WAL-fd (inference). **5b Риск (perf)**: `IMMEDIATE` UPDATE `access_count` в recall (`:463-489`) никто не читает (порядок — bm25+updated_at, FTS-триггер не срабатывает). **5c Риск (low)**: `memory_embeddings` создаётся во всех init-путях (`:737,794,812`), INSERT/SELECT нет | 5a Норма; 5b/5c Риск | 5b: удалить UPDATE, Deferred-txn, −10 LOC. 5c: убрать 3 DDL + 2 DELETE, опц. schema v3 DROP, ~15 LOC / 1 файл |
| 6 | `pi-ast::parse_cache` | Статик `LazyLock<Mutex<Cache>>` (`parse_cache.rs:184-186`), ограничен: 12 записей + 4 MiB source (`:34-50`), LRU-evict (`:117-141`), byte-verify на get. Прод-вызыватели: `syntax_check.rs:17`, hashline `syntax.rs:23`, pi-ast block/map/outline/summary, через `tools/read.rs:316,344,410`. `clear_parse_cache` — 0 прод-вызывателей | **Норма** (bounded); низкий Риск RSS: деревья ≈10× source → worst ≈4 MiB + ~40 MiB (inference) | Не нужен для корректности (ключи content-hash, без workspace). Опционально `clear_parse_cache()` на dispose/low-memory ~3 LOC только по замеру RSS |
| 7 | Эвикция воркспейсов + persistent eval | **7a Риск**: `session.create` резолвит (эвикция + dispose ядер) **до** `close_active()` (`app_host.rs:442-466`) — окно, когда живой старый актор теряет ядра; `session.open` закрывает правильно (`:474-480`). Fallback-Arcs начального бандла пинят его shell навсегда (`bridge.rs:1431ff`). **7b Риск (session-local)**: host env сломать нельзя (`env_clear`, `kernel.rs:187-192`), но внутри persistent-ядра мутации `TMPDIR/HOME/PATH` живут между ячейками (runner чинит только `PI_*`, `runner.py:527-551`). **7c Риск (low)**: `stage_runner` (`languages.rs:62-95`) — файл на версию раннера × воркспейс, GC нет | Риск ×3 | 7a: dispose после close ~20 LOC. 7b: опц. restore env в runner.py ~15 LOC или принять семантику. 7c: prune неактуальных `runner-*.py` ~10 LOC |
| 8 | Редакция секретов Kotlin | **Делегирования нет — два расходящихся списка.** `RouterLogSanitizer` не ссылается на `LogRedactor` (модули не связаны: `router-ui` зависит только от `:core:ui`). Router-only: cookie/session/csrf/management-key, URL-strip, cap 200 симв. LogRedactor-only: token-shapes (sk-/ghp_/JWT/PEM/webhooks), suffix-ключи. Следствие: голый `sk-…` в WebView console проходит мимо RouterLogSanitizer | **Риск** (security divergence) | Union-цепочка: `+implementation(project(":core:diagnostics"))` (1 строка gradle) + `LogRedactor.redact()` внутри RouterLogSanitizer до URL-strip, ~10 LOC Kotlin |
| 9 | `EditMode` до approval | `Tool::prepare(args, max_text_bytes)` (`ports.rs:1213`); `ToolLimits` — только 2 usize (`:905-908`), проброс в prepare их не видит. Доказано: через ToolLimits **нельзя** без смены трейта. Mode живёт в `ToolContext.edit_settings` (`:964`), проверка — execute (`tools/edit.rs:469-476`) | **Риск** (не баг: approval тратится на гарантированно падающий вызов) | Гейт в `prepare_depth0_call` (`engine.rs:394-408`, там есть `config.edit_mode`): `EditHashline && mode != Hashline` → тот же invalid_request до policy. ~8–12 LOC, wire не тронут; nested-путь — опц. те же строки по `ctx.edit_settings` |
| 10 | Salvage H2 + `denial_hint` | **10a Норма**: на cancel/timeout/lost-TurnFinished compaction-токены ребёнка не теряются (accumulator `session_actor.rs:93-99` → summary; sink `app_host.rs:1699`; journal fold `:2055-2061`). **10b Риск узкий**: synthetic-строки теряются только при corrupt/open-fail фолбэке. **10c Риск**: `denial_hint` — 0 прод-override; все Deny обеих политик сегодня bare `"tool denied by policy"` (3 call-site уже зовут хук: `tool_scheduler.rs:208,686`, `turn_loop.rs:1710`) | 10a Норма (cc9c5e0e полна); 10b Риск-минимум; 10c Риск | 10b: оставить (prefix-fold недооценивает — осознанно в комментарии) или prefix-max ~15 LOC. 10c: impl `denial_hint` на ToolPolicy + BashAwarePolicy, ~40–70 LOC / 2 файла, **0 wire-правок** (inventory категорий — в raw) |
| 11 | `RichContent` pill + футер tok/s | **11a Норма**: `appendInlineCodePill` (`RichContent.kt:958-989`) — SpanStyle bg alpha 0.5 + thin spaces, **без drawBehind**; комментарий `:954-957` прямо фиксирует variant B. **11b**: tok/s нет в turn-футере (только per-message `AssistantMessageFooter`, гейты out≥5/dur≥500ms); `formatTokens` ≤6 симв.; turn-row — horizontalScroll (Норма), per-message — модельное имя поглощает дефицит, дальше overflow без скролла | 11a Норма; 11b Норма (turn) / Риск-minor (per-message, [INFERENCE]) | 11b: сначала device-замер @360dp; при подтверждении — horizontalScroll/weight-cap ~10 LOC |
| 12 | Гигиена дерева | **12a Норма**: ровно один `brush-parser 0.4.0` (`Cargo.lock:443-445`). **12b Риск-minor**: `crates/aragent/.graphtrail/` 20.8MB, gitignored локальный артефакт. **12c Риск**: `packages/coding-agent/` — orphan vendored срез omp-ts (>100 файлов, 0 ссылок из кода, MIT); 12d Норма: токены мокапа (`:10-15`) точно совпадают с `AragentTheme.kt:417-427` | 12a Норма; 12b/12c Риск (hygiene); 12d Норма | 12b: локальное удаление владельцем. 12c: решение владельца — удалить или provenance-заметка. Код не затронут |

## 2. Трек 2 — сводная матрица

Доноры сверены по LICENSE на SHA: omp-ts upstream `0e29f2ba` MIT;
omp2-src `2f92f3b5` MIT; omp2-blyzer `c2ebfb06` MIT; codex `cfbdbdcc`
Apache-2.0; goose `250d77de` Apache-2.0; opencode `418c99bd` MIT;
gemini-cli `d27a9316` Apache-2.0 (cline/aider/continue — только
targeted, находок нет).

| ID | Слой | Донор (SHA + file:line + лицензия) | Что переиспользовать | Чем лучше текущего (file:line) | Оценка | Вердикт |
|---|---|---|---|---|---|---|
| T2A-01 | Ядро | omp-ts @0e29f2ba `yield-to-ask.ts:39-69,233,1846` MIT | Yield-to-ask: текстовый финал → judge → структурированный ask (max 3/turn) | `turn_loop.rs:1428` завершает ход прозой-вопросом; AskTool только по воле модели | Боль: dead-end «shall I…?» · KV: нейтрально (oneshot не журналится) · Риск: ложные ask, billed judge | **After Smoke** |
| T2A-02 | Инструменты | omp-ts @0e29f2ba `window.ts:274,697,729`, `shape.ts:587,690` MIT | Сохранять section-labels (заголовки файлов/`===`/`commit`) удержанных строк при эвизии | `output_sink.rs:155-195` plain 60/25 — хвост теряет заголовок, называющий строки | Боль: анонимные фрагменты · KV: тот же бюджет · Риск: низкий | **Take Now** |
| T2A-03 | Инструменты | omp-ts @0e29f2ba `passages.ts:1-46` MIT | Rank passages сниппета по запросу (лейксикал fallback) вместо головы | `web_search.rs:117` truncate_head — ответ может быть за срезом | Боль: лишние re-fetch · KV: тот же бюджет · Риск: качество ранкера | **After Smoke** |
| T2A-04 | Ресурсы | omp-ts @0e29f2ba `snapcompact-recovery.ts`, `snapcompact-archive.ts` MIT | Индекс «компактнутый вывод → artifact ref» в хвосте summary; recovery существующим read `artifact://` | spill есть (`output_sink.rs:475`), discoverability после компакции нет | Боль: потерянная деталь · KV: безопасно (on-demand) · Риск: stale refs | **After Smoke** |
| T2A-05 | UI | omp-ts @0e29f2ba `thinking-display.ts:344-356` MIT | Headline-only thinking одним абзацем | `ChatTimelineComponents.kt:748` — раскрытый боди показывает N bold-строк | Боль: вертикаль @360dp · Риск: тривиален | Pattern-Only |
| T2A-06 | UI | omp-ts @0e29f2ba `turn-filter.ts:14-43` MIT | Word-фильтр + прыжки по ходам в rewind/copy пикерах | copy per-message, rewind без фильтра (`AgentChatScreen.kt:166-231`) | Боль: навигация длинных сессий · Риск: низкий | Pattern-Only |
| T2A-07 | UI | omp-ts @0e29f2ba `input-controller.ts` MIT | Длинная вставка → «прикрепить файлом» | `ChatComposerCore.kt:324` — неограниченная inline-вставка | KV: файл безопаснее · Риск: IME paste detection | Pattern-Only |
| T2A-08 | CLI | omp-ts @0e29f2ba `cli-commands.ts` (`--untrusted-project`) MIT | Untrusted-режим: пропуск project-local discovery (skills/settings) | `aragent-cli/main.rs:170` всегда `scan_skills` | Боль: инъекция из клонированного репо · Риск: низкий | Pattern-Only |
| T2A-15 | UI | omp-ts @0e29f2ba `f0889f24c` raised asks MIT | Ask-поверхность вне/выше композера | Android ask — modal sheets (паритет не сверен) | — | Pattern-Only |
| T2A-16 | UI | omp-ts @0e29f2ba `live-frames.ts:10-18` (d4393b727) MIT | Throttle live-frame redraws длинных bash-циклов (1s cap) | throttle в streaming-пути не верифицирован | RAM/perf длинных циклов | Pattern-Only |
| B1 | Ядро | omp2-src MIT `recovery/tools.rs:639,650,91,108` | Bounded validate + charitable repair: дроп stray-ключей при `additionalProperties:false` (кроме union-веток) | `args.rs:466` hard-reject любого лишнего ключа; тест пинит reject | Боль: каждый stray-arg = упавший вызов · KV: нет · Риск: средний (coercions opt-in) | **Take Now** (stray-drop; coercions After Smoke) |
| B2 | Ядро | omp2-src MIT `recovery/reasoning.rs:67,125` | Reasoning-stall guard: триграммы + low-novelty по параграфам | `repetition.rs:1-10` — string-unit only, перефразированные петли невидимы | Боль: молчаливый burn thinking · Риск: FP на длинном reasoning | **After Smoke** |
| B3 | Ядро | omp2-src MIT `agent/cancel.rs:106-133` | Двутокеновый cancel: commit-токен (session) vs interrupt-токен (turn) | один `watch<bool>` (`ports.rs:57`); cancel гоняет с мутацией (`tools/edit.rs:1034` тест) | Боль: partial-mutation-отчёт · Риск: семантика тестов edit/write | **After Smoke** |
| B4 | Инструменты | omp2-src MIT `edit/notebook.rs:54` | `.ipynb` codec: ячейки ↔ `# %% cell:N`, byte-identical round-trip | ipynb сегодня — сырой JSON (0 hits в engine) | Боль: правки ломают JSON · Риск: fidelity | **After Smoke** |
| B5 | Инструменты | codex @cfbdbdcc Apache-2.0 `exec.rs:91,1096-1118` | Bounded drain после kill/timeout (2s): внук, унаследовавший fd, не вешает ход [INFERENCE: pi-shell fd-lifecycle не трассирован] | `shell.rs:328` `drain.await` без дедлайна | Боль: зависший ход · .so: только android · Риск: низкий | **Take Now** |
| B6 | Инструменты | codex @cfbdbdcc Apache-2.0 `head-tail-buffer/lib.rs:11,41` | Streaming head+tail с точным `omitted_bytes` вместо tail-only | `shell.rs:402` tail-only; эвизия на settle видит уже обезглавленный хвост | Боль: потеряны головы логов · Риск: низкий (issue #63275 — keep ceil_char_boundary) | **After Smoke** |
| B7 | Ядро | omp2-src MIT `file_mentions.rs:8,10-47` | Typed bounded `@path` materialization на сборке промпта | `@` только в Kotlin composer; в движок файлы не доезжают | Боль: @files не доходят до модели · KV: pre-turn only · Риск: контракт host/engine | **After Smoke** |
| B8 | Ядро | omp2-src MIT `steering.rs:288` | Durable steering-очередь с момента accept | `queue.rs:40` in-memory; потеря при смерти процесса (не верифицировано до конца) | Боль: потерянные followup · Риск: journal-contract | **After Smoke** |
| B9 | Ядро | omp2-src MIT `ai/error.rs:121,155-210` | Source-chain классификация overflow-vs-payload (20 фраз бьют 413) | `ContextOverflow` есть (`domain.rs:35`), сайт маппинга статус→код grep'ом не найден | Боль: overflow-луп вместо компакции · Риск: низкий | **After Smoke** (сначала локализовать сайт) |
| B10 | Ядро | omp2-blyzer MIT `stream_coalesce.rs:22,27` | Coalescing journal-append (16ms/32KiB окно) | engine уже coalesce-ит `tool.update`; append хостовый | — | Pattern-Only |
| B11 | Инструменты | omp2-src MIT `diff_string.rs:689,786` | Collapse длинных added-runs в превью | превью рендерит Kotlin | — | Pattern-Only |
| B12 | UI | goose @250d77de Apache-2.0 `ops_subagent.rs:155-162,93` | Подавление промежуточных subagent-выводов при живых соседях; живая карточка = tail-2 | salvage уже есть 1-в-1 (`tools/task.rs:394-402`) | — | Pattern-Only [UX-IDEA-ONLY] |
| C1 | UI | opencode @418c99bd MIT `permission/reply.rs:4,9,26,63,67` | 15s reply timeout + attempt-fence машина | `AskCoordinator.kt:202,278` — без таймаута; блокирующий Binder (`AndroidAgentRuntime.kt:407`) вешает `approvalSubmitting` | Боль: wedge кнопок · KV: нейтрально · Риск: двойной тап лечит NotFound-as-resolved | **Take Now** |
| C2 | UI | opencode @418c99bd MIT `toast/machine.ts:3,78-93` | Toast coalescing по ключу + cap описания 2000 | 4 сырых `showSnackbar` (`AgentChatScreen.kt:261,266,273,409`) — очередь без дедупа | Боль: pile-up · RAM: O(1) · Риск: M3 pulse=dismiss+reshow | **Take Now** |
| C3 | UI | gemini-cli @d27a9316 Apache-2.0 `RewindConfirmation.tsx:85,99-115` | Stats-шапка (`N files, +a/−r`), disable file-режимов при пустом диффе | `AgentChatScreen.kt:364-390` («No file changes», `strings.xml:98`) + активные Both/FilesOnly + confirm | Боль: no-op destructive confirm · KV: нейтрально · Риск: truncated ⇒ «≈» | **Take Now** |
| C4 | UI | opencode @418c99bd MIT `diff/ui_view.rs:37` unified-only | Цветное unified-превью вместо сырого mono Text | `Text(preview.diff)` (`:380-390`) — без цветов/скролла; `DiffLinesView` уже есть в тул-картах | Боль: нечитаемо · Риск: формат engine-diff не сверен (G2) | **After Smoke** |
| C5 | UI | opencode @418c99bd MIT `tree.rs:3-4` | Tree-машина: folders-first, фильтр→flat, tap=toggle/select | `WorkspaceFileIndex.kt:35-58` flat-only; 5.4 мокап готов | Метрики донора (28dp) — **Reject**, править мокапом (42dp) | Pattern-Only |
| C6 | UI | opencode @418c99bd MIT `find_bar.rs:18-19,28` | In-file find (count/step/close) по уже порезанным строкам | `FullTextDialog` (`ChatToolCards.kt:808`) без find | RAM: только матчи · Риск: IME @360dp | **After Smoke** [UX-IDEA-ONLY] |
| C7 | UI | opencode @418c99bd MIT `resync.rs:1-8` | Post-reconnect baseline-паттерн | только ручной `reconnect()`; нет backoff-состояния | Нужен локальный дизайн, не порт | Pattern-Only |
| C8 | UI (local) | — (локально) | `TodoFloatingBar` 30dp → 48dp touch-target | `AgentChatScreen.kt:2412` `height(30.dp)` | Боль: мистапы · Риск: ноль | **Take Now (local)** |
| T2A-18 | Ядро | omp-ts @0e29f2ba `agent-loop.ts:1138-1195` MIT | Intent-поле `i` первым в схеме каждого тула (latched на старте сессии) | intent-инъекции нет (grep по engine — пусто) | KV: стабильна после latch · Риск: union-root правило | Pattern-Only |
| T2A-19 | Ядро | omp-ts @0e29f2ba `agent-loop.ts:3342-3385` MIT | `suggestToolNames`: кандидаты по хвосту после последнего `_`/`__` | `unknown tool: {name}` голый (`engine.rs:401`, `ports.rs:2632`) | Боль: typo-recovery · Риск: ноль | **Take Now** (микро) |
| T2A-20 | Ядро | omp-ts @0e29f2ba `types.ts:152-205` MIT | SoftToolRequirement: remind-then-escalate до hard ToolChoice | hard-формы нет; host-driven workflow'ов нет | — | Pattern-Only |
| T2A-21 | Ядро | omp-ts @0e29f2ba `agent-loop.ts:3438-3499` MIT | Run-scoped реестр tool-call id + минт пустых id | санитайзер на сборке запроса; run-scope нет | Parity live/replay · сначала verify blank-id путь | **After Smoke** |
| T2A-22 | Ядро | omp-ts @0e29f2ba preserve-and-continue (пасс-2 §2) MIT | После смерти стрима с сохранёнными tool-парами — продолжить без реплея эффектов | stall-таймера чанков нет; terminal error сразу | Боль: тихий обрыв SSE · Риск: дубли эффектов при ошибке | **After Smoke** |
| T2A-23 | Ресурсы | omp-ts @0e29f2ba compaction progress-guard MIT | Пост-пасс контекст ≤80% порога, иначе rescue-лесенка | guard'а нет (`compaction.rs` — halving ретраи суммаризатора) | Боль: ложная «ужалась» при росте · Риск: низкий | **After Smoke** |
| T2A-24 | Ресурсы | omp-ts @0e29f2ba incomplete-output trigger MIT | `stopReason=length` ×3 без текста/тулов → компакция | триггера нет | — | **After Smoke** |
| T2A-25 | Ресурсы | omp-ts @0e29f2ba payload-guard MIT | HTTP 413 при запасе окна ≥10% — не overflow; continuation блокируется с ворнингом | overflow-реактивный путь (`compaction.rs:374,437`) без 413-различения | Паритет с B9 · Риск: низкий | **Take Now** |
| T2A-26 | Ядро | omp-ts @0e29f2ba `docs/secrets.md` MIT | Обратимая obfuscation-проекция на request-build (не в журнал), restore плейсхолдеров в tool-args | провайдер получает verbatim (`secrets.rs` — только показ/экспорт/логи) | Боль: утечка в провайдер · Риск: инвазивность проекции | **After Smoke** (нужен дизайн) |
| T2A-27 | Ресурсы | omp-ts @0e29f2ba `docs/blob-artifact-architecture.md` MIT | Image-блоты в глобальный CAS от 1024 b64-символов | `Attachment.data_base64` едет в журнале (`compaction.rs:511-519`) | RAM/журнал · Риск: средний | **After Smoke** |
| T2A-28 | UI | omp-ts @0e29f2ba `panels/context-viewer.tsx` (853 строки) MIT | Context-viewer UI поверх данных breakdown | данные есть (`domain.rs:1652`), вьюера нет | — | Pattern-Only |

## 3. Карточки топ-кандидатов

### Take Now

**B1 — stray-drop при валидации схем (omp2, MIT).** Проблема:
`args.rs:466` реджектит весь вызов из-за одного лишнего ключа.
Механика донора: `validate_schema` с бюджетами узлов/глубины,
`repair_schema_arguments` дропает нарушения `additionalProperties`
кроме union-веток (guard в коде — известный режим порчи), ≤16
repair'ов. Адаптация: новый `schema_repair.rs` (~120 LOC с тестами),
вызов в `prepare_call` до per-tool `validate`, каноничные repaired-args
в `PreparedCall` (журнал видит исполненное). Coercions — отдельной
фазой After Smoke. Атрибуция: `can1357/oh-my-pi (omp2)
crates/ai/src/recovery/tools.rs @2f92f3b5 — MIT ©2026 Stencil Labs`.

**B5 — bounded exec drain (codex, Apache-2.0).** Проблема:
`shell.rs:328` ждёт collector без дедлайна; внук с унаследованным fd
может вешать ход [INFERENCE]. Донор: `IO_DRAIN_TIMEOUT_MS=2000`, timeout вокруг drain,
fallback с partial output. Адаптация: `Arc<Mutex<BoundedText>>` +
`tokio::time::timeout(2s, drain)`, по истечении — снапшот, truncated,
abort. Открытый донорский issue #63275 (UTF-8 split) обходится
сохранением `ceil_char_boundary`. Атрибуция: `openai/codex
codex-rs/core/src/exec.rs @cfbdbdcc — Apache-2.0`.

**T2A-02 — section labels при эвизии (omp-ts, MIT).** Проблема:
`output_sink.rs:155-195` сохраняет хвост без заголовка, который его
называет. Донор: `labelsOf` + принудительное включение label-строк
удержанных линий (`window.ts:274,697,729`). Адаптация только в
`bound_output_text`: обратный проход к label (`^#{1,2} `, `^===+`,
`^commit`, `^@@`), вытесняя дешёвейшую удержанную строку, ~100 LOC +
тесты. KV-нейтрально. Атрибуция: `can1357/oh-my-pi @0e29f2ba735 (MIT),
packages/coding-agent/src/spotlight/shape/window.ts:274ff`.

**C1 — approval/ask reply timeout + attempt fence (opencode, MIT).**
Проблема: `respondApproval/respondAsk` без таймаута поверх
блокирующего Binder; зависший движок = мёртвые кнопки. Донор:
15с → Abort+ToastFailed, stale-attempt события игнорятся.
Адаптация: чистая Kotlin-машина в `AskCoordinator` (attempt counter
по requestId), `withTimeoutOrNull(15_000)`; корректность даёт fence,
не отмена (Binder-поток не прервётся). Донорский баг очереди
#63838/#64010 не импортируется (наша FIFO-ячеистая очередь лучше).
Атрибуция: `opencode (anomalyco/opencode) MIT —
packages/desktop/features/timeline-extras/src/permission/reply.rs
@418c99bd`.

**C2 — snackbar coalescing (opencode, MIT).** Проблема: 4 сырых
`showSnackbar` без дедупа, текст не ограничен. Донор: coalescing по
ключу + cap 2000 (родился из data-URL в ключе). Адаптация: helper
`showCoalesced` у `snackbarHostState` — тот же ключ ⇒ dismiss+reshow
(pulse-заменитель, flicker — smoke), truncate 2000. Атрибуция:
`opencode MIT — packages/ui/src/feedback/toast/machine.ts,
description.ts @418c99bd`.

**C3 — rewind stats + disable no-op режимов (gemini-cli, Apache-2.0).**
Проблема: пустой дифф («No file changes») при активных Both/FilesOnly
и confirm — no-op destructive confirm. Донор: hide/disable при
`!stats` + stats-шапка. Адаптация: pure fn подсчёта `+/−` по preview
(исключая `+++`/`---`; формат engine-diff сверить — G2), при нуле —
grey-disable с форсом ChatOnly, шапка через существующий
`DiffStatsText`; truncated ⇒ «≈». Атрибуция: `gemini-cli Apache-2.0 —
RewindConfirmation.tsx, rewindFileOps.ts @d27a9316`.

**C8 — TodoFloatingBar 48dp (локально).** `height(30.dp)` →
`heightIn(min=touchTarget)`. Одна строка по токену из того же файла.

**T2A-19/T2A-25 — suggestToolNames + 413-guard (микро, пасс-2).**
Unknown-tool ошибка сегодня голая (`ports.rs:2632`): кандидаты по
суффиксу после последнего `_`/`__` (~30 LOC, без wire). 413-guard:
при запасе окна ≥10% ошибка 413 — не overflow-compaction, а блок
continuation с ворнингом; стыкуется с B9-классификацией overflow.
Атрибуция: `can1357/oh-my-pi @0e29f2ba MIT — agent-loop.ts:3342-3385`
и compaction payload-guard (пасс-2 §3).

### After Smoke (механика + гейт; детали в raw)

- **T2A-01 yield-to-ask**: judge+extract oneshot'ы без журналирования
  (KV-safe), гейт — replay ~50 реальных text-only финишей, замер FP.
- **T2A-03 passages**: лексикал v1 без модели; smoke — 20 реальных
  поисков, содержит ли выбранный отрывок ответные термины чаще головы.
- **T2A-04 snapcompact recovery**: сначала проверить, что spill
  переживает компакцию в host store; индекс ≤20 записей в хвосте
  summary, setting-gated.
- **B2 reasoning stall**: калибровка на длинных легитимных reasoning
  (донор: лимит 8 при максимуме 7 на 536k блоков).
- **B3 cancel split**: второй watch в `ToolContext`; регрессия по
  существующим cancel-тестам осознанная.
- **B4 notebook codec**: подтвердить имена `decode/encode` в `notebook.rs`
  перед оценкой LOC.
- **B6 head+tail buffer**: keep `ceil_char_boundary` (issue #63275).
- **B7 @-materialization**: typed notices вместо тихих дропов;
  контракт host/engine.
- **B8 durable steering**: сначала трейс reopen-пути (живут ли
  followup после смерти процесса уже сегодня).
- **B9 overflow classify**: сначала локализовать сайт статус→код
  (вероятно Kotlin-хост).
- **C4 colored preview**: сначала сверить формат `session.rewind_preview`
  (G2); рендерер — свой `DiffLinesView`, unified only.
- **C6 in-file find**: [UX-IDEA-ONLY, NO CODE]; матчи-диапазоны без копий
  строк; smoke IME/perf @360dp.
- **T2A-21 run-scoped ids**: гейт — verify blank-id путь санитайзера
  до внедрения.
- **T2A-22 preserve-and-continue**: гейт — дубли эффектов при ошибке стрима.
- **T2A-23 progress-guard / T2A-24 incomplete-trigger**: гейт —
  false-trigger на легитимных коротких ходах.
- **T2A-26 secrets-проекция**: гейт — дизайн request-build проекции
  (рабочий журнал не трогаем).
- **T2A-27 image-blob CAS**: гейт — формат Attachment в журнале/host-стор.
- **T2A-25 413-guard (TakeNow-микро)**: site-first — сначала B9
  (локализовать статус→ErrorCode).

## 4. Осознанно отвергнутое

- T2A-09 env persistence / T2A-10 stdout-stderr / T2A-11 compaction
  cooldown — уже сделано (pi-shell, `compaction.rs:403-410`).
- T2A-12 find cascade — нет Spotlight/Jev инфраструктуры.
- T2A-13 context breakdown RPC — уже есть (`domain.rs:1652`).
- T2A-17 max_steps wrap-up как донор — Reject-as-donor: upstream-эквивалента
  не найдено; локальный follow-up — в §5 волна 2, не порт.
- Speculative execution (пасс-2 §1) — Reject: старт эффектов (субагенты)
  по стримящимся префиксам аргументов ломает инвариант «policy по
  финальным аргументам до эффекта».
- SettingsCatalog-масштаб (742/44/6 слоёв) — Reject-as-deferred по
  политике; зафиксирован только факт масштаба.
- Advisor/watchdog, browser/computer/disasm/DAP-прелюдии, collab,
  journal-tree навигация (18 типов vs наших 7) — deferred/absent-surface,
  триггера нет (пасс-2 §§4,5,13,14).
- T2A-14 generate_media; browser page-cache caps — нет поверхности.
- B13 JsonRepair (slopjson-зависимость; Pattern-Only в raw), B14
  leaked-thinking (нет wire-каталога; Pattern-Only в raw), B15
  dialect/harmony (нет каталога провайдеров),
  B16 staging/gate/receipt (крипто-обвязка), B17 difficulty
  (AutoProfile-класс, нет триггера), B18 route_evidence/chores
  (single-route), B19 ContextPatch (KV-reset класс), B20 loop/fuzzy/store
  (уже эквивалентно), B21 backoff (уже лучше), B22 retained-window
  surgery (конфликт с моделью компакции), B23 guardian approval
  (новая policy-поверхность), B24 safe_truncate (тривиально уже есть),
  B25 goose salvage повторно (уже shipped; issue #13227 closed).
- Opencode: permission single-slot pin (наша очередь лучше; донорские
  #63838/#64010), question dock/keyboard (у нас AskSheet богаче),
  ErrorDetails (наш ErrorBannerCard лучше), split-diff default
  (392dp), serve double-header/tabs (запрещено планом), prompt history
  recall (keyboard-only), resync multi-server machine (нет поверхности),
  context_window paging (уже закрыто).
- Cline auto-approve toggles (шире scoped-модели), cline checkpoint
  confirm (2-режимный, семантика не та), gemini RewindViewer keyboard
  list, aider udiff (не UI-слой), continue FileTreeContextProvider
  (@-подсказки уже есть).

## 5. Единая очередь действий

**Волна 0 — P1-баги (немедленно):**
1. #3 bridge fence целиком: Kotlin-дедлайн + engine re-emit гейта
   (одно без другого — полумера, см. §1#3).
2. C1 approval/ask reply timeout + attempt fence (15с).
3. B5 bounded exec drain (2с).
4. ATT22-B1 disconnect settle running-тулов (live=reopen);
   ATT22-B2 approval-X больше не DENY (collapse свайпом уже есть);
   ATT22-B3 ask-очередь по образцу approval; ATT22-B4 Cancelled в
   таксономии статусов — carried из deep-audit ATT-22 §6.1–4.

**Волна 1 — Take Now / дешёвые риски:**
5. T2A-02 section labels; B1 stray-drop фаза 1; C2 snackbar
   coalescing; C3 rewind stats+disable; C8 TodoFloatingBar 48dp;
   T2A-19 suggestToolNames (микро); T2A-25 413-guard (site-first:
   сначала B9 — волна 3, item 9).
6. #1 crash allowlist (+17); #2 Go env fallthrough + CI-тесты
   парсера; #8 redact union; #9 EditMode-гейт в `prepare_depth0_call`;
   #10c `denial_hint` (0 wire); #5b/#5c memory (UPDATE удалить,
   мёртвая таблица — опц. schema v3).

**Волна 2 — carried P1/P2 аудита ATT-22 + остаточные риски Трека 1:**
7. D2 eval literal-prompt (Fix Now из ATT-22); D1 max_steps wrap-up
   родителя (локальные ~5 строк по образцу субагентов, T2A-17);
   ATT22-C1 checkpoint GC (политика — вопрос владельцу §6);
   ATT22-C3 artifact evict-not-reject + sweep сирот, включая
   отложенный artifacts scan из 5.5 (нужен delete-метод порта).
8. #7a dispose-before-close; #7c stage_runner prune; #4 blob
   dedupe-hit sweep (опц.); #6 clear_parse_cache только по замеру.
   Осознанно не в очереди: D4 outline (уже done, `e9cfed9e`), H3
   empty-stop reset (решение владельца Take-or-Skip), #7b env-restore
   (опционально; принять persistent-семантику допустимо).

**Волна 3 — After Smoke (гейты замеров перед включением):**
9. T2A-01 yield replay; B2 stall calibration; T2A-03 passages×20;
   T2A-04 spill-persistence verify; B3 cancel-split тесты; B4
   notebook API confirm; B6 head-tail; B7 @-контракт; B8 reopen-trace;
   B9 сайт маппинга; C4 diff-format verify (G2); C6 find smoke;
   T2A-21 run-scoped ids (verify blank-id); T2A-22 preserve-and-continue;
   T2A-23/T2A-24 compaction guards; T2A-26 secrets-проекция (дизайн);
   T2A-27 image-blob CAS.

**Гигиена (вне кода):** удалить локальный `.graphtrail/` (12b);
решение по `packages/coding-agent/` (12c).

## 6. Пробелы и вопросы владельцу

Не проверено (дыры закрыты не будут без следующих шагов): device-замеры
(футер @360dp, WAL-fd, RSS parse_cache, GC-thrash роутера, ANR/LM
status на устройстве); omp-ts compare API капы (250/300 из 677 —
добор по `since` pagination, не исчерпывающе); переживание spill
компакцию (T2A-04); сайт статус→`ErrorCode` (B9); reopen-путь очереди
(B8); имена API notebook (B4); opencode `crate::review::mobile::view`
отсутствует в дереве `418c99bd` (G1); формат `session.rewind_preview`
(G2); engine-idempotency двойного respond (G3); snackbar flicker (G4);
мобильный reconnect/backoff — донора нет на пинах, нужен локальный
дизайн (G5/C7); smoke bounded drain (`sleep 60 >&2 &`-стиль против
Android shell) — механизм внука из B5 не трассирован; supervise-тест
corrupt-ветки salvage отсутствует;
tracked-статус `.graphtrail`/`packages/coding-agent` скаутом без git
не верифицирован (родитель: `.graphtrail` в `.gitignore:11`).
Непроверенные зоны пасса-2 (не «отсутствуют», а не читались):
line-by-line diff pi-shell/pi-vcs/pi-ast, metaharness, omptype,
Tern frame rendering, browser tab-protocol, computer natives.

Вопросы владельцу:

1. **Icon-only исключение**: текстовые кнопки ApprovalCard/AskSheet
   (6 сайтов) — зафиксировать документированным исключением
   (деструктивная ясность) или переделывать в иконки с
   contentDescription? (carried, deep-audit ATT-22 §7.1)
2. **Hooks/TTSR**: machinery wired (host-трейты, прод-вызовы есть),
   но прод-установщиков правил/хуков нет (поправка пасса-2 + сверка
   ревьюера) — варианты: оставить host-only каркас; дать user-facing
   слой (JS-модули, discovery из `.aragent/hooks/**`, событийная
   поверхность — 15 событий omp); или удалить мёртвый контент.
   (уточнённый carried §7.2)
3. **Checkpoint GC**: хранить все чекпоинты (rewind в любую точку)
   vs капить по числу/возрасту с потерей глубокого rewind?
   (carried, §7.3; блокирует дизайн ATT22-C1 из волны 2)
