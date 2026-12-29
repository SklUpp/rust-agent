---
title: "QA/eval architecture audit: donor test mechanisms -> 4-level test contour for rust-agent"
kind: status
status: historical
date: 2026-12-29
updated: 2026-12-29
domain: cross-platform
---

# QA / Verification / Eval Architecture Audit (2026-12-29)

Read-only audit (3 scouts: Block 1 evalgate/verification/roster-probe/security,
Block 2 deterministic harnesses/chaos, Block 3 TS live-eval/RPC/trajectory;
verbatim reports `docs/archive/scout-qa-block1.md`, `docs/archive/scout-qa-block2.md`,
`docs/archive/scout-qa-block3.md`). Donors: `~/tmp/omp2-blyzer` (BZ), `~/tmp/omp2-src`
(SRC), `~/omp-ts-latest` (TS), docking target `~/rust-agent` (RA).

Headline: donors have **no** named Chaos/FakeSSE harness, **no** VCR cassettes,
**no** pass@k/pass^k, **no** fuzz targets, **no** fd-leak test, **no** gated
live-chat probe. Deterministic chaos = scripted gateway + CassetteTransport
terminals + MockModel delay/throw. Blyzer-unique: evalgate, WireRoster latch,
delegated suite, stream coalescing. `verification`/`security` crates in blyzer
are stubs (vacuous-true finalize; orphaned modules).

## 1. Инвентарь тестовых подсистем и крейтов доноров

| Подсистема / Крейт | Репо:путь | LOC | Что тестирует | Зависимости / портативность | Вердикт для rust-agent |
|---|---|---:|---|---|---|
| evalgate (pure core) | BZ `crates/evalgate/src/{gate:990,rows:247,digest:204,split:133,stats:135,prng:27,lib:33}`, tests 683 + golden | ~1769+683 | Ratchet-гейт: Goal{target,guardrails}, split train/test 0.4 frozen, paired t-stats, Keep/Revert/Rerun, host-priced cost_usd, digest-frozen inputs/grader/plan | `omp-core, serde, serde_json, thiserror` только; pure (no I/O/clock/rand) | **Перенести паттерн** (Фаза 4): core чистый, host-слой (store/ask) адаптировать под engine ports |
| evalgate host/store | BZ `crates/driver/src/evalgate_host.rs`, `evalgate_store.rs` | 1925+799 | Approval через user Ask journal, snapshots rounds вне дерева проекта, repricing rows | driver/ask-coupled | Адаптировать (approvals уже есть в RA policy/approval machinery) |
| verification | BZ `crates/verification/src/lib.rs:13-68` (+ orphan ir.rs) | ~140 | `VerificationIR{id,context,checks→verified}`; finalize vacuously true | anyhow/serde/tokio-full | **Пропустить код**; DTO-shape переиспользовать, привязку к tree/diff/digest строить свою (Фаза 4.1/4.2) |
| roster-probe | BZ `crates/roster-probe/` + tests/presence 59 | 94+59 | Presence-proof: hidden no-op tool в registry, отсутствие в production identities | omp-envd/tools/tool/con/ext (тяжёлые) | Паттерн адаптировать (тест на ToolRegistry RA `ports.rs:1292`); крейт не тащить |
| DiscoveryProbe (live probe) | BZ `crates/ai/src/discovery/probe.rs` + characterization 465 | 1634 | Capability evidence с живого провода, injected DiscoveryHttpClient, deadline, redacted secrets; Recorded fake-transport | ai-слой | Адаптировать форму (injected transport + deadline) под `ModelInfo domain.rs:1350`; сначала Recorded-fake |
| security (AcpGate) | BZ `crates/security/src/lib.rs:13-60` (+ orphan gate.rs) | 97+43 | Exact-match command+args allowlist | anyhow/serde/tokio | Пропустить (у RA есть Policy/HookPipeline сильнее) |
| ci / ci-delegated | BZ `crates/ci/` ~1660, `crates/ci-delegated/` ~378 | ~2038 | Контракт CI-операций: mutates() в типе, capabilities ceiling → approval gate, host registry | pure contract | Паттерн адаптировать при появлении внешних CI-тулов (Фаза 5+); сейчас пропустить |
| observability metrics | SRC=BZ `crates/observability/src/metrics.rs` | 365 | 9 OTel-инструментов: tokens (вкл. reasoning_output), cost, runs/steps/tool calls/errors, positive-only buckets | telemetry-only | Перенести набор в RA diagnostics при Фазах 2/4 (prefix_stable_bytes + band hashes) |
| ScriptedInference + failure doubles | SRC `crates/agent/tests/{support/mod:385,failure:396,turn:1228,compaction:697}` (BZ больше) | ~2900 | Детерминир. multi-turn: delta-скрипты, Handshake/MidStream/Harmony failures, steering, subagent settle, compaction | test-only | **Перенести** (Фаза 4.3): апгрейд RA `ScriptedModel engine/tests.rs:484` до delta-scripts + terminal outcomes |
| CassetteTransport (fake SSE) | SRC `crates/ai/src/transport/cassette.rs` + tests 1494 | 1270 | Attempt{status,headers,frames,terminal: Complete\|Disconnect\|Stall\|Error}; replay из capture | ai transport | Паттерн: на шве ModelGateway коллапсить в outcome kinds (Фаза 4.3); на проводе — только если появится host-gateway |
| Retry committed-gate | SRC `crates/ai/src/layer/retry.rs` | 756 | Replay только если `!committed`; 429/5xx/H2/stall классификация; jitter+retry_after floor | ai layer | Перенести таблицей тестов под RA retry (Фаза 4.2 рядом с guards) |
| Repetition guards | SRC `crates/ai/src/recovery/repetition.rs` | 778 | AttemptRepetitionGuard, CrossTurnLoopGuard (intent-exclusion, semantic JSON) | ai layer | **Перенести** (уже план Фазы 4.2; донор тот же) |
| Conformance + Appendix A | SRC `crates/ai/tests/conformance.rs` 1278, `crates/session/tests/{appendix_a:206,rewind:244,replay_law:670}` | ~2400 | Replay-law, rewind/fork invariants, cassette replay, quota/auth single-flight | test-only | Паттерны в Фазу 4.3 (RA аналоги: fold_open vs apply_history_event) |
| P5 prefix stability | SRC `crates/e2e/tests/p5_prefix_stability.rs` | 93 | Double-render: volatile change сохраняет Frozen/Stable/Dynamic BandHash | e2e | **Перенести паттерн в Фазу 2.1** (тесты BandAssembler) |
| WireRoster latch тесты | BZ `crates/agent/tests/{runtime_flags:419,roster_restrictions:409}` + `roster.rs:103-179` | ~1100 | Roster защёлкнут на 1-м запросе сессии, withholding latched | agent runtime | Паттерн в **Фазу 2.2** (RosterLatch) |
| Delegated/subagent suite | BZ `crates/agent/tests/delegated.rs` | 1310 | Hung-process kill, cancel-kills-ignoring-cli, drop-kills-session | executor fake | Паттерн в **Фазу 5** (salvage/cancel тесты) |
| Journal proptest + locks | SRC `crates/journal/tests/journal.rs` + `src/lib.rs:164-185` | 208+ | Torn-tail на каждом byte offset, second-writer refused, lock lifts on drop | proptest 1.11 | Перенести паттерн на RA session writer (Фаза 4.3) |
| Crash-resume e2e + process harness | SRC `crates/e2e/tests/p6_crash_resume.rs` 415, `support/process.rs` 174 | ~590 | Real process killpg SIGKILL, committed prefix survives; kill_on_drop+process_group(0) | std process | Паттерн для host-тестов RA (Фаза 4.3); setsid только prod-spawn |
| Stream coalescing | BZ `crates/agent/tests/stream_coalescing.rs` | 249 | Burst deltas = один append, silent-window commit | agent | Паттерн: RA уже коалесцирует в декодере; тест на проектор (Фаза 4.3) |
| tiny_artifact_live | BZ `crates/ai/tests/tiny_artifact_live.rs` | 122 | #[ignore] gated live fetch 229MB + SHA256 | network | Не перенимать (не chat); свой RosterProbe-гейт делать иначе |
| Fake OpenAI SSE server | TS `packages/coding-agent/test/rpc-wire/fake-openai-server.ts` | 158 | Loopback scripted replies по last message, READY banner, models.yml injection | TS server, потребляется Rust/Go SDK | **Перенести контракт** (loopback stub в RA test support, Фаза 4.3) |
| MockModel | TS `packages/ai/src/providers/mock.ts` | 541 | Handler queue+fallback, abortable delayMs, throw→error, stopReason, recorded calls | TS-only | Паттерн = ScriptedInference (см. выше); abort-during-delay тест обязателен |
| RPC queued-message suite | TS `test/rpc-queued-message.test.ts` 593 + `agent-session-queued-steer-delivery.test.ts` | ~800 | steer/followUp/removeQueued/clear_context-while-busy инварианты на живом RPC | TS | Инварианты → тесты шва queue/turn_loop (Фаза 4.3); код не портировать |
| RPC extension-ui harness | TS `test/rpc-extension-ui.test.ts` | 1085 | Ask/form/select/input roundtrips, offline fetch guard, id-correlation | TS | Паттерн для будущих host-тестов approval/ask |
| Wire conformance (TS) | TS `test/rpc-wire/{generated,conformance.types}.test.ts` | ~400 | Byte-equal gen artifacts + type-level Outbound/Inbound проверки | TS-locked | Заменить golden-схемами serde + DTO compile-check (у RA уже gen-protocol-dto) |
| streaming-output.test | TS `test/streaming-output.test.ts` | 841 | OutputSink/TailBuffer truncation, spill read-back, UTF-8 boundaries | pure TS | Паттерн уже закрыт RA output_sink тестами; добить UTF-8 кейсы (`a😀b`@4B) |
| task-guards/failed-child | TS `test/task/{task-guards:299,failed-child-artifact:165}` + `executor.ts:3666` | ~450 | Salvage-on-cancel `[cancelled after N req, M tok — …]`, merge-fail salvage с artifact | TS executor 6809 | **Паттерн в Фазу 5** (salvage-конверт уже в плане дословно) |
| Semaphore (parallel.ts) | TS `packages/coding-agent/src/task/parallel.ts:140-230` | ~90 | Abortable acquire без утечки слота, in-place resize | TS | Алгоритм в **Фазу 5** (tokio Semaphore resize не умеет — своя реализация) |
| TTSR repeat-mode | TS `test/ttsr-repeat-mode.test.ts` + coordinator | 147 | Patterns 1111/1000/1001, self-interrupt never re-interrupted | TS session | Инварианты уже в RA L3 (per-session once/after-gap); тест-паттерн при рефакторинге |
| Approval per-segment | TS `test/tools/approval.test.ts:712-830` + `bash.ts` segmentRule | ~120+120 | &&-сегменты, env allowlist (LD_PRELOAD deny), deny>prompt | TS bash parser | Фикстуры → тесты BashAwarePolicy при Фазе 2.4/4; парсер свой |
| Settings keep-last-good | TS `packages/coding-agent/src/config/settings.ts:1876-2010` + tests | ~130 | Per-layer settle, per-key last-good, quarantine malformed | TS config | Паттерн для RA settings reload (Фаза 2.4 рядом) |
| KV-cache stability | TS `session-tools.ts:141-183,278` + `agent-session-tool-rebuild-skip.test.ts` | ~200 | No rebuild prompt on byte-identical catalog; head-fold gating | TS/Anthropic breakpoints | Инвариант → тест RosterLatch (Фаза 2.2) |
| ci-test-ts runner | TS `scripts/ci-test-ts.ts` | ~900 | Env scrub, chunking, watchdog, crash-retry, junit timing | Bun-specific | Концепции: nextest уже есть; scrub-список перенять в harness |

## 2. Архитектура 4-уровневого тестового контура для rust-agent

- **Уровень 1: Детерминированный TestHarness в `aragent-engine`** (Фазы 2/4.3):
  апгрейд `ScriptedModel` до ScriptedInference-семантики — очередь delta-скриптов
  (`VecDeque<Vec<Delta>>` + helpers text/tool/empty), запись каждого `ModelRequest`,
  terminal outcomes: `Ok(response) | Err(pre-commit) | Err(post-delta) | StallThenOk(cancel-aware)`.
  Ключ committed-gate: `committed = first on_delta fired` (таблица retry.rs:592/617/735).
  Failure doubles: Handshake (err до стрима), MidStream (Started+delta+Err),
  TruncatedTool (EOF на полутуле). Conformance-матрица: rewind (fold==apply),
  fork, steer mid-batch (Abort::Skipped), parallel batch+cancel settle order,
  policy CallSubject векторы 1-fix, BandHash double-render (Фаза 2.1),
  RosterLatch withholding (Фаза 2.2). Все без сети и без LLM.
- **Уровень 2: Интеграционный/Chaos-контур в `aragent-android`** (host-тесты уже
  есть; Фаза 4.3): loopback Fake-SSE stub по контракту TS fake-openai-server
  (scripted by last message, READY banner, usage фиксирован) под тестами
  router/sse; chaos-инъекции = cassette-терминалы (Disconnect/Stall/Error)
  на уровне `ModelGateway`-адаптера. Eval kernel: oversized-frame/gzip-tail
  тесты (уже есть часть). Git: index.lock retry + write_tree OID (Фаза 4.2).
  Artifacts/MemoryStore (когда появятся): proptest torn-offset + second-writer
  lock по образцу journal тестов; BlobStore evict уже покрыт.
- **Уровень 3: Live EvalGate + RosterProbe по CLI** (Фаза 4.3, после гейта):
  чистый evalgate core (split frozen 0.4, paired stats, Keep/Revert/Rerun,
  guardrail<2 cases = error, host repricing cost_usd — runner-цена игнорируется).
  Задачи: JSONL rows {prompt_id, rep, grade/metrics}; вердикты Keep≈Pass,
  Revert≈Fail, Rerun≈Unverified (буквальных Pass/Fail/Unverified у донора НЕТ).
  RosterProbe: injected DiscoveryHttpClient-трейт + deadline + redacted Debug;
  Recorded fake-transport characterization ДО живого прогона (как
  `characterization.rs:465` у донора). Контроль: prefix_stable_bytes/band hashes,
  cache_read_tokens, cost-per-success — метрики по observability набору
  (включая reasoning_output bucket, которого нет в RA ModelUsage).
- **Уровень 4: Стыковка с Android APK** (device-pending, как сейчас):
  `adb reverse` + локальный loopback dummy-провайдер вместо живого ключа;
  NDJSON smoke через Binder (drainEvents/overflow/TTL — уже есть unit-покрытие);
  замеры PSS/90Hz остаются ручными device-прогонами. Никакого авто-live в CI.

## 3. Топ-10 конкретных тест-паттернов из OMP, которых у нас ещё нет

| Кейс / Паттерн | Донор (repo:path:line) | Какой класс багов ловит | Куда встроить |
|---|---|---|---|
| Scripted delta-gateway + failure doubles (Handshake/MidStream/TruncatedTool) | SRC `agent/tests/support/mod.rs:309`, `failure.rs:41,66` | Retries/duplication после committed delta; потерянные tool calls | Фаза 4.3 (engine tests) |
| Committed-gate retry table (429/5xx/H2/stall × before/after delta) | SRC `ai/src/layer/retry.rs:592,617,735` | Дублирование стрима при replay; повтор committed | Фаза 4.2/4.3 |
| Journal torn-tail proptest (каждый byte offset) + second-writer lock | SRC `journal/tests/journal.rs:38-72,169` | Коррупция сессии при краше/гонке писателей | Фаза 4.3 (session writer) |
| Crash-resume killpg e2e (committed prefix survives) | SRC `e2e/tests/p6_crash_resume.rs:344` | Потеря/выдумка completion после SIGKILL | Фаза 4.3 (host) |
| P5 double-render BandHash determinism | SRC `e2e/tests/p5_prefix_stability.rs:54,79` | Сброс KV-кэша от volatile-изменений | Фаза 2.1 |
| WireRoster latch + withholding tests | BZ `agent/tests/runtime_flags.rs:419`, `roster_restrictions.rs:409` | Mid-session rebuild ростера, prompt-cache invalidation | Фаза 2.2 |
| Evalgate golden ratchet (split/paired/digest frozen) | BZ `crates/evalgate/tests/evalgate.rs:248,263,664` | Overfit к train, тихие регрессии метрик, подмена grader | Фаза 4.3 |
| Recorded fake-transport characterization для probe | BZ `ai/src/discovery/probe/characterization.rs:23-42,100` | Ложные capability-выводы о живых моделях | Уровень 3 (Фаза 4.3) |
| Salvage-on-cancel + merge-fail artifact | TS `task/task-guards.test.ts:11`, `executor.ts:3666-3715`, `failed-child-artifact:68` | "(no output)" у отменённых детей; потеря артефакта при merge-fail | Фаза 5 |
| Abortable semaphore без утечки слота + resize | TS `task/parallel.ts:140-215` | Зависшие waiter'ы, утечка пермитов при cancel | Фаза 5 |

Бонус-паттерны: RPC queued-message инварианты (TS `rpc-queued-message.test.ts:98-119`)
→ тесты шва queue; settings keep-last-good (TS `settings.ts:1876-2010`);
approval per-segment фикстуры (TS `approval.test.ts:712-830`) → BashAwarePolicy;
stream coalescing burst=writes 1 append (BZ `stream_coalescing.rs:54`);
Appendix A replay-law (SRC `appendix_a.rs:189` live==restored).

## 4. Что НЕ перенимать из тестов OMP и почему

- **`verification`/`security` крейты blyzer как код** — стабы: vacuous-true
  finalize (lib.rs:34-36), orphaned `ir.rs`/`gate.rs` без `mod`. Брать только DTO-идеи.
- **pass@k/pass^k как термины** — у доноров отсутствуют; выдумывать свою семантику
  поверх reps+paired-stats не нужно, evalgate уже даёт noise-aware вердикты.
- **Fuzz-таргеты** — NOT FOUND у всех доноров; proptest дешевле и уже в экосистеме SRC.
- **fd-leak /proc/self/fd тест** — NOT FOUND; процессную дисциплину закрывают
  kill_on_drop/process_group паттерны, fd-тест писать только если появятся симптомы.
- **TS type-level wire conformance + Bun runner machinery** (`conformance.types.ts`,
  `ci-test-ts.ts` Bun-специфика) — заменяется serde-golden + gen-protocol-dto + nextest.
- **tiny_artifact_live (229MB fetch)** — не chat-проба; живой RosterProbe делать
  через Recorded-fake + ручной gated прогон, не в CI.
- **omp-dom / TUI visual snapshot тесты** — вне скоупа (правило задания + мобильный MD3).
- **In-process TS benchmark client** — бенч только через настоящий NDJSON/Binder шов.
- **VCR-кассеты** — механизма нет ни у кого; cassette-терминалы на gateway-шве дешевле.
