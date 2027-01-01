---
title: "ATT-46: Комплексное исправление дефектов безопасности, корректности и архитектуры"
kind: status
status: active
date: 2027-01-01
updated: 2027-01-01
domain: cross-platform
---

# ATT-46 — безопасность, корректность и архитектура (Engine, MCP, Host, UI, CI)

- Родительский план: [PLAN.md](../../PLAN.md) (§5.1, §5.2, бэклог).
- Предыдущий план: [ATT-45](att45-phases-6-8-2027-01-01.md)
  (Фазы 6–8; текущая реализация и трекер ATT-45).
- Ранее: [ATT-44](att44-stabilization-plan-2027-01-01.md) ·
  [ATT-44.1](att44-1-regressions-testdebt-plan-2027-01-01.md).
- Источник: промпт владельца ATT-46 (2027-01-01).
- База: `d2012cb1` (CI `53143813667`: `aragent-android` не
  компилируется: `mcp_host.rs:1134` E0502, `store/search.rs:306`
  E0308); незакоммиченные правки предыдущего цикла по MCP/Find/Taint/CLI/UI
  входят в этапы 0–1.
- Ограничения владельца: **не трогать Go-роутер и Go-лимиты**;
  без искусственных мобильных урезаний (грамматики `pi-ast`,
  рабочие лимиты ядра — в конфиг/профиль хоста, не резать под
  Binder/low-RAM); на Termux тяжёлые `cargo check/test/clippy` и
  Gradle не запускаются (AGENTS.md) — подтверждение в CI
  (`workflow_dispatch`), локально лёгкие гейты.
- Процесс: атомарные коммиты, независимый read-only ревьюер на
  каждого исполнителя и на блок; регрессионный тест на каждый фикс;
  re-anchor `file:line` на HEAD перед правкой.

## Этап 0 — Pre-flight верификация (без правок)

- [ ] `cargo check --workspace --all-targets` / `cargo test --workspace --no-run`
      — только CI; зафиксировать точные ошибки `store/search.rs`,
      `tests/taint.rs`, `tests/mcp.rs` (по логам CI и статическим чтением).
- [ ] `session_actor.rs`: семантика `unpin_masked_artifacts(|seq| ...)`;
      `mcp__*` вне `PermissionMode::Prompt` (`Deny` vs `Ask` при
      дефолтном `yolo` в UI); проброс `ports.web_fetch` в субагентов.
- [ ] `docs/contracts/provider-mcp-contract.md` vs
      `aragent-mcp/src/transport.rs`: целевая политика редиректов
      (0 хопов vs same-origin 307/308) и правила `"env"` в
      `aragent-mcp/src/config.rs`.
- [ ] `AgentChatViewModel.kt`: вызывает ли `durableSeqGap` ресинк
      после `ContextMasked` / `TtsrInjection` / `SessionRenamed`.

## Этап 1 — Компиляция + P0 Безопасность (Rust + Engine/Host)

- [ ] **Сборка:** `store/search.rs` (`read_line_capped` match),
      `tests/taint.rs` (`ContextCompacted`), `tests/mcp.rs` (`BTreeMap`);
      `mcp_host.rs` E0502 (`verdict_for` borrow).
- [ ] **`read.rs` + `internal_url.rs` + `session_actor.rs`:**
      не монтировать `HttpUrlHandler` субагентам без `web_fetch`;
      `external_content = true` + санитизация невидимого Unicode для
      `read("http(s)://...")`; синхронизировать
      `default_selectors_for_scheme("http"|"https")` с
      `HttpUrlHandler::selectors()` (`UrlSelectors::Lines`) и
      прокинуть флаг `raw` из `Sel::Raw` / `Sel::Lines { raw: true }`
      в `WebFetchRequest`.
- [ ] **Единый SSRF-классификатор** (`web_fetch.rs` +
      `aragent-mcp/src/url_validation.rs`): дополнить RFC 6890
      (`100::/64`, `2001:db8::/32`, `2001:2::/48`, `2001:10::/28`,
      `2001:20::/28`, `fec0::/10`, `::0.0.x.y`); в `web_fetch.rs`
      не блокировать `localhost` при `allow_local == true` (кроме
      `blocked_loopback_port`), добавить `::127.0.0.1` в
      `ip_is_loopback`.
- [ ] **MCP Policy + `deny_commands` + `aragent-mcp/config.rs`:**
      `PermissionMode::Prompt` для `mcp__*` до ветвления по
      `PolicyAction`, убрать `AllowAlways` для MCP; сделать
      `deny_command_matches` / `simple_commands` quote-aware с
      POSIX-субшеллами `(...)`, `$(...)`, `` `...` ``, `{ ...; }`
      и отдельной проверкой fork-bomb `:(){`; в
      `aragent-mcp/src/config.rs` проверять секреты рекурсивно по
      всему документу и в `"env"`; зарегистрировать `[mcp]` /
      `[mcp_servers]` в `CONFIG_META`.
- [ ] **Секреты и логи** (`secrets.rs`, `router-android/log.go`,
      `loader_android.go`): JSON-ключи с `\uXXXX`; префиксы `hf_`,
      `gsk_`, `xai-`, `pplx-`, `r8_`, `ya29.`, `sbp_`, `pypi-`;
      редактирование `x-api-key`, `x-goog-api-key`, `AIza...`,
      `key=...` в log.go; SHA-256 проверка кэшированного бинаря в
      `ensureAndroidShimBinary`. **Go-роутер (router-android/router.go)
      и Go-лимиты не трогать** (решение владельца).
- [ ] **`router-android/router.go`** — исключено владельцем
      (не выполнять: `stripIsWebUIMiddleware`, Go-лимиты).

## Этап 2 — P1 Корректность, конкурентность и данные

- [ ] **Engine core:**
  - `turn_loop`: при `exact_fired && collector.emitted()` завершать
    ход терминальной ошибкой повторения, не `AttemptOutcome::Cancelled`;
  - `ast_edit.rs`: при отмене в середине `xd://resolve` коммитить
    записанные файлы через `finish_resolve`;
  - `compaction.rs` / `session_actor.rs`: исправить преждевременный
    `unpin` артефактов резюме, пропорциональный расчёт экономии
    токенов (без UTF-8 `bytes / 4`), очистку `pending` в
    `superseded_read_results`, `effective_model`, live
    `SubagentSemaphore` и `session_max_steps`;
  - `edit_core/mod.rs`: включить CAS `check_expected()` (убрать
    безусловный `with_assume_fresh()` или сделать настраиваемым);
  - `edit_core/hashline/apply.rs`: `CancelSignal` в
    `repair_boundary_variants`, без повторных `lines.join("\n")` в
    `node_chain`; `replace.rs`: `exact_starts` на `str::find`;
    `clipboard.rs`: убрать дубли `MAX_CLIPBOARD_PASTED_LINES`.
- [ ] **Host / MCP / Storage / Web:**
  - `McpClient` + `McpHost`: один `Mutex` на
    `(pins, last_tools, rug_pull_latch)`, перепроверка `denied` после
    `ensure_connected`, `persist_state()?` до мутации памяти, снятие
    глобального `Mutex<McpHost>` на время I/O + `tokio::select!` на
    `cancel`;
  - `hooks.rs`: `clear_trust` внутрь `trust_lock`; engine `hooks.rs`:
    `check_buffer` и `local_script_paths`;
  - `file_search.rs`: фильтр `entry.is_file()` в
    `ast_candidates_sync`; early-break в `grep_text_sync` при
    `is_skipping_file` и после `budget + 1`;
  - `web_search.rs`: HTTP 202 / `anomaly-modal__box` /
    `#challenge-form` DuckDuckGo как явная anti-bot ошибка, обновить
    User-Agent;
  - `embeddings.rs`: опциональный API-ключ (`Authorization: Bearer`)
    для `openai_compat`, task-префиксы (`search_query:` /
    `search_document:` для `nomic-embed-*` / конфигурируемые), принимать
    `/v1` в loopback URL;
  - `store/search.rs`, `store/journal.rs`, `store/blob.rs`,
    `workspace.rs`, `memory_store.rs`: fast-skip `(size, mtime)`, фикс
    смещения >8 MiB, единое SQLite-соединение, пропуск
    `s-sub-*.jsonl`, отказ от 300+ сериализаций в `journal.rs`,
    `AtomicU64` трекер размера в `BlobStore`, `0o700` в
    `workspace.rs`, проброс `limit` в `MemoryPort::recall` и фикс
    backfill;
  - `router/tls.rs`: `rustls-platform-verifier` (или системный CA
    store) с фолбэком на `webpki-roots`;
  - **Go Router / JNI / патчи**: кроме `log.go`/`loader_android.go`
    безопасности — `router.go` таймауты/повторный `enforceConfig`,
    `jni_android.c`, `0001-android-pluginhost.patch` — Go-роутер и
    Go-лимиты не трогать; JNI/патчи выполняются отдельно, если не
    противоречат ограничению.

## Этап 3 — UI, ViewModel, телеметрия и мелкие баги

- [ ] `ProtocolEventDecoder.kt`: ложные `durableSeqGap` на
      `ContextMasked`, `TtsrInjection`, `SessionRenamed`.
- [ ] `ToolPresentationTest.kt`: `@Test` на
      `astGrepHeaderStaysOneTokenEvenWithDetailsCounts()`.
- [ ] `ToolPresentation.kt`: `"shell"` рядом с `"bash"` в `inputText`.
- [ ] `ChatComposerCore.kt`: `onDraftChange("")` до `onSlashCommand`.
- [ ] `AskCoordinator.kt`: синхронизация `RespondAttemptTracker` /
      `askGeneration`; `AgentService.kt`: `file.lastModified() > 0L`.
- [ ] UI-гонки/телеметрия: `ProgressDialog` (`AgentFilesScreen.kt`),
      MCP refresh race (`AgentChatViewModel.kt`), `TopBarContextMeter`
      (`lastRequestCacheReadTokens`), `tok/s` (`timed_output_tokens`),
      `SafDocuments.kt`, `pi-ast` `.bzl` (`Starlark` выше `Python`).

## Этап 4 — Зависимости, документация и CI

- [ ] Поднять `rusqlite` до `0.41` (`libsqlite3-sys >= 0.39.1`,
      `RUSTSEC-2026-0459`), завести задачу миграции с `chrono`
      (`RUSTSEC-2026-0543`) на `jiff`/`time`.
- [ ] Синхронизировать политику редиректов MCP и ссылки в `docs/`,
      добавить `scripts/enumerate-contracts.py --check` и тестовые
      гейты в CI, отвязать `license-audit` от отсутствующего
      локального `crates/vendor/rmcp/LICENSE`.

## Критерии приёмки

- `cargo check --workspace --all-targets`, `cargo test --workspace`,
  `cargo clippy --workspace --all-targets -- -D warnings` — 0
  ошибок/предупреждений (CI).
- `go test ./...` в `router-android/` — зелено (кроме
  `stripIsWebUIMiddleware` изменения, не выполняемого по решению
  владельца).
- `./gradlew testDebugUnitTest` — зелено, включая
  `astGrepHeaderStaysOneTokenEvenWithDetailsCounts`.
- `python3 scripts/enumerate-contracts.py --check` — зелено.

## Статус исполнения

- [ ] Этап 0 — pre-flight
- [ ] Этап 1 — компиляция + P0 безопасность
- [ ] Этап 2 — P1 корректность/конкурентность/данные
- [ ] Этап 3 — UI/ViewModel/телеметрия
- [ ] Этап 4 — зависимости/доки/CI
