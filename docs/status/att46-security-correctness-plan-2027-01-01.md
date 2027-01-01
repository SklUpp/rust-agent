---
title: "ATT-46: Комплексное исправление дефектов безопасности, корректности и архитектуры (Engine, MCP, Host, Router, UI, CI)"
kind: status
status: active
date: 2027-01-01
updated: 2027-01-01
domain: cross-platform
---

# ATT-46 — безопасность, корректность и архитектура (Engine, MCP, Host, Router, UI, CI)

- Родительский план: [PLAN.md](../../PLAN.md) (§5.1, §5.2, бэклог).
- Предыдущий план: [ATT-45](att45-phases-6-8-2027-01-01.md) (Фазы 6–8).
- Ранее: [ATT-44](att44-stabilization-plan-2027-01-01.md) ·
  [ATT-44.1](att44-1-regressions-testdebt-plan-2027-01-01.md).
- Источник: промпт владельца ATT-46 (2027-01-01, переписан начисто).
- База: `d2012cb1` (+ docs `dbf0969c`).
- Гейты: на Termux тяжёлые `cargo check/test/clippy` и Gradle не
  запускаются (AGENTS.md); подтверждение — CI `workflow_dispatch`.
  Локально: `rustfmt`, `ktlint`, `detekt`, `gofmt`, `gen-protocol-dto
  --check`, `enumerate-contracts --check`, `check-docs.py`,
  `git diff --check`. Каждый фикс сопровождается регрессионным тестом;
  атомарные коммиты + независимый read-only ревьюер.

Работай строго по этапам. Не вводи искусственных мобильных урезаний
(не сокращай грамматики `pi-ast`, не занижай рабочие лимиты ядра под
Binder/low-RAM — платформенные лимиты выноси в конфиг/профиль хоста).

## Этап 0. Pre-flight верификация (только по непросмотренным файлам)

- [x] Запусти `cargo check --workspace --all-targets` и
      `cargo test --workspace --no-run` (в CI; локально на Termux —
      по логам CI и статическим чтением); зафиксируй точные ошибки
      компиляции (`store/search.rs`, `tests/taint.rs`, `tests/mcp.rs`).
- [x] Проверь в неприложенных файлах:
  - `engine.rs` / `tool_scheduler.rs` (`execute_call`,
    `execute_after_approval`, `make_tool_context`,
    `supervise_subagent`) + `policy.rs`: целевое поведение для
    `mcp__*` вне `PermissionMode::Prompt` (`Deny` vs `Ask` с учётом
    дефолта `yolo` в `AgentPreferences.kt`), проброс `ports.web_fetch`
    в субагентов, кламп `session_max_steps` и live
    `SubagentSemaphore`.
  - `docs/contracts/provider-mcp-contract.md`: целевую политику
    HTTP-редиректов MCP (в `aragent-mcp/src/transport.rs` сейчас
    same-origin 307/308 до 5 хопов с отказом от cross-origin) и
    политику литеральных секретов в `"env": {...}`.
  - `crates/aragent-android/src/{bridge.rs,mcp_adapter.rs,store/search.rs,store/journal.rs,workspace.rs,memory_store.rs}`
    и `AgentFilesScreen.kt` / `SafDocuments.kt` /
    `RouterSessionController.kt` — подтверди точные сигнатуры перед
    правкой.

## Этап 1. Компиляция + P0 Безопасность (Rust + Go Router)

- [x] **Сборка:** почини `store/search.rs` (`read_line_capped` match),
      `tests/taint.rs` (`ContextCompacted`), `tests/mcp.rs`
      (`BTreeMap`).
- [x] **`router-android/router.go` (`stripIsWebUIMiddleware`):** закрой
      обход `is_webui` через регистр (`IS_WEBUI` в JSON и query —
      особенность Go `encoding/json` v1) и через URL-кодирование
      (`is%5Fwebui` в `x-www-form-urlencoded`).
- [x] **`read.rs` + `internal_url.rs` + `session_actor.rs`:**
  - Не монтируй `HttpUrlHandler` для субагентов без `web_fetch`.
  - Проставляй `external_content = true` и санитизацию невидимого
    Unicode для `read("http(s)://...")`.
  - В `session_actor.rs` (`append_tool_result`) помечай
    `external_content` для
    `is_external_content_tool_name(&call.name)` и при
    `!execution.ok` (когда возвращается контент/ошибка внешнего
    сервера).
  - Синхронизируй `default_selectors_for_scheme("http"|"https")` с
    `HttpUrlHandler::selectors()` (`UrlSelectors::Lines`) и
    прокидывай флаг `raw` из `Sel::Raw` / `Sel::Lines { raw: true }`
    в `WebFetchRequest`.
- [x] **Единый SSRF-классификатор (`web_fetch.rs` +
      `aragent-mcp/src/url_validation.rs`):**
  - В `aragent-mcp/src/url_validation.rs` закрой 3 пропуска IPv6:
    `::0.0.x.y` / `::0.1.x.y` (убрать
    `segments[6] != 0 && segments[6] != 1` в
    `embedded_ipv4_class`), `fec0::/10` и SIIT
    `::ffff:0:a.b.c.d` (`segments[..6] == [0, 0, 0, 0, 0xffff, 0]`);
    прокидывай порт локального роутера в
    `url_policy.blocked_ports` из хоста.
  - В `web_fetch.rs` не блокируй `localhost` при
    `allow_local == true` (кроме `blocked_loopback_port`), добавь
    `::127.0.0.1` в `ip_is_loopback` и добавь `100::/64`,
    `2001:db8::/32`, `2001:2::/48`, `2001:10::/28`, `2001:20::/28`.
  - По возможности вынеси классификатор IP в единый общий модуль,
    чтобы `web_fetch` и `aragent-mcp` не расходились.
- [x] **MCP Policy + `deny_commands` + `aragent-mcp/src/config.rs`:**
  - Проверяй `PermissionMode::Prompt` для `mcp__*` до
    `PolicyAction::Allow` **в обоих путях**: в `execute_call` И в
    параллельной ветке `Shared` в `turn_loop.rs` (`run_tool_batch`);
    убери `AllowAlways` для MCP.
  - Сделай `deny_command_matches` / `simple_commands` quote-aware с
    разбиением POSIX-субшеллов `(...)`, `$(...)`, `` `...` ``,
    `{ ...; }` и отдельной проверкой форк-бомбы `:(){`.
  - В `aragent-mcp/src/config.rs`:
    - **Осторожно с `config.toml`:** НЕ прогоняй текущий
      `is_forbidden_key` по не-MCP секциям `config.toml` (подстрока
      `"token"` в `SECRET_NEEDLES` ложно забанит
      `max_output_tokens`, `reserve_tokens`, `keep_recent_tokens`).
      Отдели счётчики `*_tokens` от секретных ключей, сканируй
      верхнеуровневые секреты в standalone `.mcp.json` и в MCP-секциях
      TOML.
    - Раздели политику для `"env": [...]` (inherit — разрешены любые
      валидные имена переменных) и `"env": {...}` (literal — отклонять
      секретные ключи, обновив тест
      `env_names_are_identifiers_and_legit_keys_pass`).
    - Почини `looks_like_secret_value` (проверять `sk-` и JWT по
      отдельным токенам, не по всей строке) и добавь варианты с
      подчёркиванием в `SECRET_FLAG_NAMES` (`--api_key`,
      `--access_token`, `--client_secret`, `--auth_token`,
      `--bearer_token`, `--secret_key`).
    - В `parse_mcp_toml_full` не вызывай unwrap `"mcpServers"` поверх
      уже извлечённого `mcp_servers` и корректно обрабатывай bare
      `[mcp]` (через `looks_like_server_entry` &&
      `!looks_like_global_mcp`); в `parse_mcp_json` проверяй
      `!looks_like_server_entry` перед unwrap `"mcpServers"`.
    - Зарегистрируй `[mcp]` / `[mcp_servers]` в `CONFIG_META` и
      пробрось `workspace_root` при загрузке MCP на хосте.
- [x] **Секреты и логи (`secrets.rs`, `router-android/log.go`,
      `loader_android.go`):**
  - В `secrets.rs` обрабатывай JSON-ключи с `\uXXXX` и добавь
    префиксы `hf_`, `gsk_`, `xai-`, `pplx-`, `r8_`, `ya29.`, `sbp_`,
    `pypi-`.
  - В `router-android/log.go` добавь редактирование `x-api-key`,
    `x-goog-api-key`, `AIza...`, `key=...`.
  - В `loader_android.go` (`ensureAndroidShimBinary`) проверяй SHA-256
    кэшированного бинаря, а не только размер и `+x`.

## Этап 2. P1 Корректность, конкурентность и данные (Engine, Host, Router)

- [x] **Engine core (`turn_loop.rs`, `session_actor.rs`,
      `compaction.rs`, `ast_edit.rs`, `edit_core/`):**
  - `turn_loop.rs` (`consume_attempt`): при
    `error.code == ErrorCode::Cancelled && !is_cancelled(cancel)` и
    `collector.exact_cycle_signal().is_some()`: если
    `collector.emitted()` или исчерпан
    `MAX_EXACT_CYCLE_INJECTIONS` — возвращай
    `AttemptOutcome::Terminal { error: ApiError::new(ErrorCode::Protocol, ...), emitted }`,
    никогда не проваливайся в `AttemptOutcome::Cancelled`. Добавь
    многодельтовый тест.
  - `session_actor.rs` (`after_append` + `compaction.rs`): не снимай
    pin с артефактов, на которые ссылается свежесозданное резюме
    Stage 2 (`ContextCompacted`); замени UTF-8 `bytes / 4` против
    провайдерских токенов на пропорциональный расчёт экономии; почисти
    `pending` в `superseded_read_results`.
  - `session_actor.rs`: в `TurnAccumulator::record_event` не
    перезаписывай `self.model` моделью из `ContextCompacted`
    (синхронизировать с `ports/folds.rs`); в `run_turn` передавай
    `&effective_model` (или явно синхронизируй
    `roster_latch`/`turn_context_blocks`); проверь live
    `SubagentSemaphore` и `ctx.session_max_steps`.
  - `ast_edit.rs`: при отмене в середине `xd://resolve` коммить уже
    записанные файлы через `finish_resolve`.
  - `edit_core/mod.rs`: включи CAS `check_expected()` (убери
    безусловный `with_assume_fresh()` или сделай настраиваемым).
  - `edit_core/hashline/apply.rs`: прокинь `CancelSignal` в
    `repair_boundary_variants`, избегай повторных `lines.join("\n")` в
    `node_chain`; в `replace.rs` переведи `exact_starts` на
    `str::find`; в `clipboard.rs` убери дубли
    `MAX_CLIPBOARD_PASTED_LINES`.
- [x] **Host / MCP / Storage / Web:**
  - `aragent-mcp/src/client.rs` + `mcp_adapter.rs`: объедини `pins`,
    `last_tools`, `rug_pull_latch` под один `Mutex<PinState>` в
    `McpClient`; в `McpHost` перепроверяй `denied` после
    `ensure_connected`, делай `persist_state()?` до мутации памяти,
    сними глобальный `Mutex<McpHost>` на время I/O и оберни в
    `tokio::select!` на `cancel`.
  - `aragent-android/src/hooks.rs`: перенеси `clear_trust` внутрь
    `trust_lock`; в engine `hooks.rs` исправь `check_buffer` и
    `local_script_paths`.
  - `file_search.rs`: фильтруй `entry.is_file()` в
    `ast_candidates_sync`; добавь early-break в `grep_text_sync` при
    `is_skipping_file` и после `budget + 1`.
  - `web_search.rs`: распознавай HTTP 202 / `anomaly-modal__box` /
    `#challenge-form` от DuckDuckGo как явную ошибку anti-bot, обнови
    User-Agent.
  - `embeddings.rs`: добавь опциональный API-ключ
    (`Authorization: Bearer`) для `openai_compat`, поддержку
    task-префиксов (`search_query:` / `search_document:`) и принятие
    `/v1` в loopback URL.
  - `store/search.rs`, `store/journal.rs`, `store/blob.rs`,
    `workspace.rs`, `memory_store.rs`, `bridge.rs`: fast-skip по
    `(size, mtime)`, фикс смещения >8 MiB, единое SQLite-соединение,
    пропуск `s-sub-*.jsonl`, отказ от 300+ сериализаций в
    `journal.rs`, `AtomicU64` трекер размера в `BlobStore`, `0o700` в
    `workspace.rs`, проброс `limit` в `MemoryPort::recall` и фикс
    backfill, запись `ctx.breakdown` до `elide_to_parcel_budget`,
    согласование `bridge.overflow` позиции.
  - `router/tls.rs`: поддержи `rustls-platform-verifier` (или
    системный CA store) с фолбэком на `webpki-roots`.
- [x] **Router (Go + C):**
  - `router.go`: обрабатывай таймаут `stopRouterPayload()` при
    рестарте по `openCodeKeyFp`, не выставляй `committed = true` до
    остановки, не запускай `enforceConfig` дважды и до
    `prepareStateDir`.
  - `jni_android.c`: замени потерю 4-байтового UTF-8 (`'?'`) на
    UTF-16 `(*env)->NewString` (или 6-байтовый MUTF-8).
  - `0001-android-pluginhost.patch`: переведи `calls_wait_idle` на
    `CLOCK_MONOTONIC`, добавь лимит конкурентных воркеров в
    `plugin_shim_android.c`, объединяй `errOpen` + `errOpenFallback` в
    `loader_android.go`.

## Этап 3. UI, ViewModel, телеметрия и мелкие баги

- [x] `AgentChatViewModel.kt`:
  - `rewindFromMessage`: при `!rewound` и `_state.value.running` НЕ
    вызывай `openSessionInternal` (иначе убиваешь живой стрим и
    противоречишь комментарию); при idle-отказе или через
    `session.status` probe ресинкай безопасно.
  - `refreshMcp` / `setMcpEnabled` / `trustMcp`: выдели
    `suspend fun refreshMcpInternal(expectedSessionId)` с
    `mcpRequestGeneration`, жди его до `clearMcpBusy(id)`; в `start()`
    сбрасывай `mcpUiState`, `retryWait`, `rateLimit*`, `drillStack` и
    вызывай `clearPendingOverflow()`.
  - Убери downcast `runtime as? AndroidAgentRuntime` в
    `setHooksEnabled` и `applyHookTrust` (вынеси методы в
    `AgentRuntime`).
  - Добавь `lastRequestCacheReadTokens` для `TopBarContextMeter` (вместо
    суммарного `TurnSummary.cacheReadTokens`); объедини множественные
    `_state.update` внутри `AgentEvent.AssistantMessage`.
  - В `acceptDurableEvent` понизь лог-шум `durable_seq_gap` (либо не
    логируй warning для ожидаемых прыжков через
    `ContextMasked`/`TtsrInjection`/`SessionRenamed`).
- [x] `ToolPresentationTest.kt`: добавь потерянную аннотацию `@Test`
      на `astGrepHeaderStaysOneTokenEvenWithDetailsCounts()`.
- [x] `ToolPresentation.kt`: добавь `"shell"` рядом с `"bash"` при
      вычислении `inputText`.
- [x] `ChatComposerCore.kt`: вызывай `onDraftChange("")` до
      `onSlashCommand`.
- [x] `AskCoordinator.kt`: синхронизируй `RespondAttemptTracker` /
      `askGeneration`; в `AgentService.kt` проверь
      `file.lastModified() > 0L`.
- [x] Телеметрия `tok/s`: не подмешивай `output_tokens` без
      `generation_ms` (в том числе из `pending_usage` пустых попыток в
      `turn_loop.rs`) в числитель скорости (`timed_output_tokens`).
- [x] Остальные подтверждённые пункты UI/ядра: `ProgressDialog`
      (`AgentFilesScreen.kt`), `RouterSessionController.kt`,
      `SafDocuments.kt`, `pi-ast` `.bzl` (`Starlark` выше `Python`).

## Этап 4. Зависимости, документация и CI

- [x] Подними `rusqlite` до `0.41` (`libsqlite3-sys >= 0.39.1`,
      закрывает `RUSTSEC-2026-0459`) и заведи задачу миграции с
      `chrono` (`RUSTSEC-2026-0543`) на `jiff`/`time` (зафиксирована в
      «Отложенных задачах» ниже).
- [x] Синхронизируй политику редиректов MCP в
      `docs/contracts/provider-mcp-contract.md` с
      `aragent-mcp/src/transport.rs`, обнови ссылки в `docs/`, добавь
      `scripts/enumerate-contracts.py --check` и тестовые гейты в CI,
      отвяжи `license-audit` от отсутствующего локального
      `crates/vendor/rmcp/LICENSE`.

## Критерии приёмки

- `cargo check --workspace --all-targets`, `cargo test --workspace`,
  `cargo clippy --workspace --all-targets -- -D warnings` — 0
  ошибок/предупреждений.
- `go test ./...` в `router-android/` — зелено.
- `./gradlew testDebugUnitTest` (включая активированный
  `astGrepHeaderStaysOneTokenEvenWithDetailsCounts`) — зелено.
- `python3 scripts/enumerate-contracts.py --check` — зелено.

## Статус исполнения

- [x] Этап 0 — pre-flight
- [x] Этап 1 — компиляция + P0 безопасность
- [x] Этап 2 — P1 корректность/конкурентность/данные
- [x] Этап 3 — UI/ViewModel/телеметрия
- [x] Этап 4 — зависимости/доки/CI

## Отложенные задачи

- [ ] Миграция с `chrono` (`RUSTSEC-2026-0543`) на `jiff`/`time` (заведена Этапом 4; вне минимального фикса ATT-46).
- [ ] CI-подтверждение ATT-46 через `workflow_dispatch`: `cargo check --workspace --all-targets`, `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `go test ./...` в `router-android/`, Gradle unit-тесты (`astGrepHeaderStaysOneTokenEvenWithDetailsCounts` активен), `enumerate-contracts.py --check`.

## Верификация (локально, Termux)

- Независимые read-only ревьюеры: Go/C-слайс, EngineCore, EngineRead/Session/Compaction, MCP/Security, Host/Storage, Android UI — **SHIP** после исправлений.
- Локальные лёгкие гейты после последней правки: `rustfmt --edition 2024 --check` по всем изменённым `.rs` (кроме файла `pi-ast`, где форматирование вне изменённого хунка было pre-existing), `ktlint --editorconfig .editorconfig` (15 файлов) — 0, detekt jar с baseline — 0 новых, `gofmt` — 0, `gen-protocol-dto.py --check` — OK, `enumerate-contracts.py --check` — OK, `check-docs.py` — OK, `git diff --check` — OK.
- Тяжёлые проверки (`cargo check/test/clippy`, Gradle/APK, `go test` без `.cpa-src`) — **CI-pending**, запускаются через `workflow_dispatch`.
