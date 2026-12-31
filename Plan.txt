# План развития `~/rust-agent` (актуальный срез, 2026-12-31)

Единый актуальный план работ. Архив завершённых этапов и реестр коммитов:
`docs/status/plan-execution-state.md` и `git log`.

---

## 0. Жёсткие инварианты, приоритет и стоп-лист

### Приоритет источников (при расхождениях)
1. Инструкции владельца в текущей сессии.
2. Разделы этого `PLAN.md` (поздние правки выше ранних).
3. Производные статус-доки (`docs/status/*`) — синхронизируются по плану.
4. Код и тесты на `HEAD` — факт, не норма.

### Архитектурные инварианты
- **Процесс:** 1 логический подпункт = 1 атомарный коммит (Conventional Commits, автор `SklUpp <243209465+SklUpp@users.noreply.github.com>`). После каждого коммита — независимый read-only `Reviewer` (ship / fix-first) + лёгкие Termux-гейты (`rustfmt --edition 2024 --check`, `ktlint --editorconfig .editorconfig`, `python3 scripts/gen-protocol-dto.py --check`, `python3 scripts/enumerate-contracts.py --check`, `python3 .github/scripts/check-docs.py`, `git diff --check`). Тяжёлые сборки (`cargo test --locked`, `clippy --all-targets`, Gradle/detekt/ktlint/Go/APK) — на CI после каждой фазы. Пропуски через `paths-filter` за прогон НЕ засчитывать.
- **Переносимость ядра:** `crates/aragent-engine/src/` (prod) — 0 `std::fs`, 0 Android/JNI/HTTP/SQLite/`gix`/`rmcp`/`russh`/`omp-*`.
- **Android / криптография:** `rustls-no-provider` + `ring`; `panic = "unwind"`, `opt-level = 3`, `strip`, 16 KB ELF alignment (0 `sqlite-vec` и 0 нативных `LiteRT-LM` `.so` внутри `libaragent.so`).
- **Протокол и качество:** `ProtocolDtos.kt` менять только через `python3 scripts/gen-protocol-dto.py`; в `.github/detekt-baseline.xml` новых подавлений не добавлять; рабочий JSONL-журнал на записи не мутировать; таблицу `memory_embeddings` в `memory_store.rs` сохранять.
- **Токенный инвариант:** `total_prompt = input_tokens + cache_read_tokens` (`TopBar ctx`/попап, 0 живого `cache_write`, 0 `$` в футерах); в футере хода `↑ in` = чистый некэшированный `input_tokens` отдельно от `cache_read_tokens`.
- **Атрибуция:** любой портированный алгоритм/вектор — только MIT/Apache-2.0/BSD/ISC/Unlicense с записью в `THIRD-PARTY-NOTICES.txt` в том же коммите (GPL/MPL/CC BY-SA — запрещены).
- **Принятые решения владельца (не пересматривать без нового поручения):**
  - **Q1 (UI кнопки):** норма — иконки без текста; документированное исключение — текстовые кнопки в `ApprovalCard` и `AskSheet` (`AgentSheets.kt`) ради ясности деструктивных действий. Цветные MIT-иконки файлов — в шапках/списках файлов, контурный лист — в мета-пилюлях. Футер — иконками без `·` и без видимых слов.
  - **Q2 (Hooks/TTSR):** единая система agent + project `hooks.json` с SHA-256 trust реализуется в Фазе 4.
  - **Q3 (Checkpoints):** страхующий `<ref>.lock` + удаление на `session.delete` в Фазе 2; полноценный Shadow Git вне `.git` пользователя — в Фазе 4.
  - **Конфиг (`AppConfig`, 38 ключей):** секционный merge в `config.toml` без добавления `toml_edit` в `Cargo.lock`; `[permissions]` при ошибке парсинга fail-closed; проектный `<workspace>/.aragent/config.toml` без обхода родителей (соблюдает `Forbid`/`AddOnly`/`Allow`). Вне `config.toml` остаются `:ui` DataStore (`theme_mode`, `last_session_id`, `verbose_until_epoch_ms`, `DraftStore`, `agent_router_keys`), системные константы (`:router` 128 MiB + `GOGC=75`, Tokio 4/32, `snapshot_cap` 16 MiB, `max_cached_workspaces` 4, артефакты/CAS 256 MiB) и CLI-флаги (`--untrusted`, `--no-memory`, `--no-web`, `--config`).

### Стоп-лист (не реализовывать)
`evalgate`, `StopGate`, `VerificationRecord`, `DiscoveryProbe`, `displays[]`, `ZIP`, `Sidecar`, `SlotAssembler`, Idle Compaction, per-turn mid-history pruning, `snapcompact` PNG, `schema_repair` stray-drop, `ReasoningStallGuard`, `yield-to-ask` LLM-judge, `advisor-watchdog`, обратимая обфускация секретов перед провайдером, `SPILL_FLOOR = 8 KiB` на инжесте `output_sink.rs`, `sqlite-vec`, `pack-refs`/`git gc --prune=now` на `.git` пользователя, локальные генеративные LLM в `:server`, пресеты конфига, `[router]`/`worker_threads` в `config.toml`, `${VAR:-default}` в TOML, polling-вотчер на Android, TUI-крейты (`ratatui`/`crossterm`), встроенные домены `disasm`/browser/DAP/LSP, GPL/MPL/CC BY-SA код.

---

## 1. Закрытая база (краткий реестр)

| Этап | Что приземлено | Статус |
|---|---|---|
| Блоки A–E + Этапы 1–5 | Токены без `cache_write`, `step_index`, `TurnSummary`, `SkillReader`, `BandAssembler`, `RosterLatch`, `syntax_check`, `:outline`, `LoopGuard`, субагенты `PR 4.7a`, `aragent-cli` | **done** (E.3 ждёт квоту) |
| ATT-19..22 (Доп. 2–5) | `brush-parser 0.4` + AST policy, `ContextOverflow`, `ModelInfo.input_limit`, `EmptyCompletion`, `exact_cycle`, unified `secrets.rs` + export redact, warn-only omission, `AllowAlways`/`DenyWithFeedback`, drill-in субагентов, manual `/compact`, 3-way rewind + 64 KiB preview, `ContextBreakdown`, `FollowScrollMachine` | **done** (5.4 мокап; 5.6 Smoke/E.3 открыт) |
| ATT-24..26 (Доп. 6–8) | Единый `ToolContainer` (`input`/`output` + nested scroll), иконочные пилюли, `FullViewSheet` с вкладками, сжатый футер на каждый ход, семантические группы `+K`, верхний `MessageActionBar` + модальное выделение, 2-рядный `ComposerPanel`, `ContextUsedPopup`, `SyntaxHighlighter`, MIT `FileTypeIcons` | **done** (CI `52782231176`, ждёт Device Smoke) |
| ATT-27..30 (Фазы 1–2) | Кэширование замеров UI + фиксы курсора/Compose, `ApprovalSheet (X)` collapse, FIFO `Ask`, disconnect settle, `SteerMiniBar`, бейджи `[⊘][⚠][»]`, `pending_gates` + 15с fence, `ApplicationExitInfo` 14/17/18/LMK, `RouterLogSanitizer`, `AppConfig` (38 ключей, без `HostRamProfile`, честный YOLO + `deny_commands`, удалён eval-токенизатор), Go `:router` 128 MiB + `GOGC=75` + host-тесты, LRU/orphan артефактов, memory `DEFERRED` recall, `<ref>.lock` + delete, `ModelUsage.generation_ms` | **done** (дозакрыть Этап 0) |

---

## 2. ЭТАП 0 — Переходный гейт Фаз 1–2 и короткий Device Smoke (0–2 коммита)

Перед каждой правкой перепроверить актуальный `file:line` на текущем `HEAD`.

1. **Верификация CI и остатков Фазы 2:**
   - убедиться, что в CI `52906126594` реально выполнились (не пропущены `paths-filter`) Android/Kotlin unit-тесты, `ktlint`, `detekt`, Go host-тесты `:router` и сборка APK / 16 KB ELF;
   - подтвердить по дереву (или дозакрыть): удаление `packages/coding-agent/` (`rg` = 0); `<ref>.lock` в `pi-vcs/src/git/mutate.rs` + удаление `refs/aragent/checkpoints/<sid>/*` при `session.delete`; регрессионный тест `sleep 60 >&2 &` в `pi-shell`; обратные тесты `deny_commands` (`mkfs.ext4 /dev/sda`, `/sbin/mkfs.btrfs`, `rm -fr /`, `rm -rf /*`, `sudo rm -rf /`) рядом с `mkfs.rs`/`/home/user`; отсутствие мёртвых ключей будущих фаз и `[router]`/`worker_threads` в 38 ключах `AppConfig`; защита активной сессии и `pin` в LRU `FsArtifactStore`; актуальность 2500 ms stall-капа в `generation_ms`.
2. **Точечное дозакрытие (1 коммит):**
   - однократная миграция `custom_thinking_level` из `:ui` `AgentPreferences.kt` рядом с `permission_mode`;
   - `--provenance` как совместимый no-op алиас `config show` (provenance выводится по умолчанию);
   - вычистить устаревшие комментарии от удалённого Python eval-токенизатора в `aragent-android/src/policy.rs`;
   - добить Q1 в `docs/status/pr-d-interface-rules.md` и Q2/Q3 + компромисс без `toml_edit` в `docs/status/plan-execution-state.md`;
   - локально удалить нетрекаемый `crates/aragent/.graphtrail/`.
3. **Короткий Device Smoke #1 (рекомендуемый гейт перед Фазой 3):** собрать APK и проверить на живом телефоне 90–120 Гц скролл, `360dp + fontScale 1.3x`, AMOLED + Light, `SteerMiniBar`, бейджи `[⊘][⚠][»]`, `generation_ms` TPS + чистый `↑ in`, `ContextUsedPopup`, реальный PSS 3 процессов (цель ≤ ~500 МБ) и live heap `:router` (`128 MiB + GOGC=75`).

---

## 3. ФАЗА 3 — Усиление движка (4 атомарных коммита)

### 3.1 `feat(engine): OMP-grade retry policy, thinking-only retry cap, Retry events & preserve-and-continue`
- Не накладывать вето ретрая на thinking-only и whitespace-only дельтах; при ретрае очищать незакоммиченный `reasoning` неудачной попытки и ограничивать повторный thinking-only обрыв **1 ретраем**.
- Направлять `isContextOverflow` строго в ветку компактизации, минуя цикл ретраев; при `Retry-After > retry_sleep_cap_secs` завершать попытку сразу (fail-fast).
- Пробросить UI-событие ожидания ретрая (отменяемое кнопкой `Stop`).
- Добавить `preserve-and-continue` после тихого обрыва стрима **строго от уже зажурналированной границы `tool.result`** (никогда не переисполнять тулы с неизвестным статусом; лимит продолжений на `malformed-function` ≤ 3 на промпт).
- Ключи `AppConfig`: `execution.retry_on_thinking_only`, `execution.preserve_and_continue`.
- Тесты: thinking-only 1-retry cap + сброс незакоммиченного reasoning, overflow bypass, `Retry-After` fail-fast, отмена во время retry wait, `preserve-and-continue` без повторного исполнения тулов.

### 3.2 `feat(engine): latched edit.model_overrides, Hashline ±5 refresh & apply_patch hint, Levenshtein/suggestToolNames, cycle & output_sink fixes`
- `edit.model_overrides: BTreeMap<String, EditMode>` (`NextSession`, точные model IDs): защёлкивается в `RosterLatch(model, edit_mode, tools_disabled)` (пересчитывается при смене модели в сессии) и синхронно передаётся во все 4 потребителя (`turn_loop.rs`, `session_actor.rs`, `app_host.rs`, `tool_scheduler.rs`).
- Hashline: в `hashline_success` добавлять окно `±5` строк (кап ≤ 40 строк/файл) из `PreparedFile.after` рядом с `[path#NEWTAG]`; на промахе хэша расширить контекст до `±5` и возвращать `ToolExecution::failed` с `EditHashlineDetails` (без авто-rescue сдвинутых строк и без обрыва хода); после `N = 3` подряд ошибок (`edit.hashline_fallback_after`) одноразово подсказывать `apply_patch` **только если `apply_patch` не отключён в `tools.disabled`**.
- Подсказки без stray-drop: в `ensure_only_keys` (`args.rs`) добавить `" (did you mean \`{nearest}\`?)"` (Levenshtein ≤ 2 / prefix) с сохранением строгого `Err`; в `prepare_call_with`/`prepare_depth0_call`/`ensure_known_tool` перенести trailing-segment логику `suggestToolNames` (из `oh-my-pi`, MIT + атрибуция в `THIRD-PARTY-NOTICES.txt`), сохраняя префикс `unknown tool: {name}`.
- Проверить на `HEAD` и дозакрыть: ранний гейт `EditHashline` в `prepare_depth0_call`; KV-безопасный tail wrap-up родителя на `max_steps` (ephemeral `Message::user` в хвосте, `execution.wrap_up_enabled`); сброс `empty_stops` на `steer`; наследование `thinking_level` для `Reviewer` при совпадении модели; потоковые O(1)-заголовки секций в `output_sink.rs` (без `Vec<&str>` и без `regex`).
- Ключи `AppConfig`: `edit.model_overrides`, `edit.hashline_post_context_lines`, `edit.hashline_fallback_after`, `execution.wrap_up_enabled`.
- Тесты на все подпункты (включая смену модели с `model_overrides` и подавление подсказки при отключённом `apply_patch`).

### 3.3 `feat(compaction): ContextMasked (spill + atomic reasoning/signature clear) -> ContextCompacted, 1-shot 400 signature recovery, guards`
- Порог инжеста `50 KiB` в `output_sink.rs` и `superseded_read_results` (`compaction.rs`) не менять.
- Добавить `EventKind::ContextMasked` (`"session.context_masked"`) с `{ masked_until_seq, masked_results: Vec<MaskedToolRef { call_id, artifact_ref, original_bytes }>, tokens_before, tokens_after, model }` (без I/O в чистом фолде).
- В `compact_history` (строго на пороге, не per-turn; с анти-петлевым `dropped_has_real`):
  1. сохранить тяжёлые старые `tool_result` (`seq <= masked_until_seq`, > `compaction.shake_min_tool_tokens`, кроме `skill://`/`ask`/`todo` и уже замаскированных) в `ArtifactStore` с `pin = true`;
  2. записать `EventKind::ContextMasked`.
- В `apply_history_event` (`ports/history.rs`): подменять замаскированные `tool_result` на `artifact://`-заглушки и атомарно очищать `Message.reasoning` + `ToolCall.thought_signature` на **всех завершённых исторических ходах до текущего** (чтобы не ломать префикс-проверку Anthropic у нетронутых ходов между `masked_until_seq` и текущим ходом; текущий ход никогда не трогать).
- 1-shot реактивный recovery на `HTTP 400` signature error: матчить строго Gemini `invalid`/`corrupted thought signature` и Anthropic `invalid signature in thinking block` / `bound to a different conversation` (**никогда** `missing thought_signature` / `expected thinking`), однократно очистить `reasoning` + `thought_signature` из исторических ходов (без мутации JSONL и без расхода `stream_retries`) и повторить запрос.
- Ступень 2 (`ContextCompacted`) запускать только если после маскирования контекст ≥ порога или нет безопасного среза; добавить индекс уцелевших `artifact://` в хвост summary, `progress-guard` (`compaction.progress_guard_percent`, дефолт `80`) и `413 headroom-guard` (`compaction.http413_headroom_percent`, дефолт `10`).
- Ключи `AppConfig`: `compaction.shake_enabled`, `compaction.shake_min_tool_tokens`, `compaction.progress_guard_percent`, `compaction.http413_headroom_percent`.
- Тесты: паритет `fold_open_session == apply_history_event`, rewind за `ContextMasked`, защита `pin`-артефактов в LRU, очистка подписей на ходах между `masked_until_seq` и текущим, 1-shot recovery на Gemini/Anthropic 400 (и пропуск `missing`), `progress-guard`, `413 headroom-guard`.

### 3.4 `feat(tools): lexical BM25-lite passages ranker for one-shot web_fetch`
- В `tools/web_fetch.rs` (`render_fetch_body`, ветка без `:raw`, `:N-M`, `:-N`; `WebFetchPort`/`internal_url.rs` не трогать): опциональный `query`, ~20-строчный чистый токенизатор в движке, разбиение на пассажи (200–2000 симв.), BM25-lite с IDF по документу, fallback без `query` (заголовки `#` + длина − плотность ссылок), вывод топ-N **в порядке документа** с номерами строк через `output_sink::bound_output` и записью диапазонов в `WebFetchDetails.notes`.

**Гейт Фазы 3:** полный зелёный CI (Rust + clippy + Kotlin/APK).

---

## 4. ФАЗА 4 — Shadow Git чекпоинты и Единая система хуков + TTSR (2 коммита)

### 4.1 `feat(vcs): Shadow Git checkpoints outside user .git with diff-scoped restore, shadow_diff_preview & skipped_nested_repos`
- `crates/pi-vcs/src/git/shadow.rs` (на текущей `gix` в `Cargo.toml` и примитивах `mutate.rs`, не трогая `.git` пользователя):
  - хранилище `<app_data>/checkpoints/<workspace_hash>/` (`gitdir/` без `alternates`, `extensions.objectFormat=sha1`, `index.shadow`, `meta.json` с проверкой канонического пути — при коллизии отложить в `.stale-<ts>` и переинициализировать);
  - изолировать `GIT_*`; не переименовывать `.git`; проверять `symlink_metadata` на каталогах, пропускать `.git/` и вложенные `.git/` (возвращать `skipped_nested_repos: Vec<String>`);
  - стек per-dir `.gitignore` + hard-исключения поверх `!`: `.git`, `.env`/`.env.*` (кроме `.example`/`.sample`), `.aragent-tmp/**`, внешние симлинки, файлы `> max_file_mb` (4 MiB), неотслеживаемые бинарники > 1 MiB;
  - **diff-scoped restore:** восстанавливать `changed - hard_excluded - too_large`; не трогать `.env*` и untracked-файлы, существовавшие до целевого чекпоинта, но корректно откатывать (удалять/переносить в safety-снимок) файлы, созданные агентом в откатываемых ходах; RAII safety-снимок (`rollback-<seq>-<ts>`) для автоотката при сбое; атомарный `<ref>.lock`;
  - `shadow_diff_preview` (unified diff, UTF-8 граница до 65536 Б + `truncated`) и `shadow_prune(keep_per_session)` + **очистка недостижимых объектов внутри приватного shadow `gitdir`** (под `op_lock`, чтобы `<app_data>/checkpoints/` не росло бесконечно; пользовательский `.git` не трогать никогда!).
- Интеграция в `GitPort`, `session_actor.rs`, `app_host.rs` (`session.rewind_preview` + предупреждение `skipped_nested_repos` в UI), `AndroidGitPort::with_shadow_dir` (`filesDir` из `jni.rs`, `op_lock`), удаление refs при `session.delete`; ошибки чекпоинтов нефатальны.
- Ключи `AppConfig` (`[checkpoints]`): `max_file_mb`, `max_turns_per_session`, `excludes` (`AddOnly` в проекте).
- Тесты на tempdir: без `.git`, реальное репо (`.git` нетронут), вложенный `.git` + симлинк на него, `.env` сохранён, до-чекпоинтовый untracked сохранён, созданный агентом файл откачен, `> max_file_mb`, `shadow_diff_preview`, `shadow_prune` + очистка объектов, RAII rollback.

### 4.2 `feat(hooks): unified agent + project hooks.json with SHA-256 trust, soft mode, PreCompact & kill-switch`
- **Движок (`hooks.rs`, 0 `std::fs`):** `ObserverHook::on_pre_compact` (в `compaction.rs` внутри `CompactionGuard`, до `find_compaction_cut`), `stop_reason` в `on_turn_end`, `SessionResetter` fan-out в `reset_session`, `HookPipeline::set_enabled(bool)` (`AtomicBool`) + RPC `hooks.set_enabled { session_id, enabled }`; простой одноразовый `soft`-режим (подсказка в хвост `tool_result`/сообщения, никогда `messages[0]`, без сложной кросс-шаговой state-machine); порядок: `agent` до `project` (`add_stream_rule` replace-by-name), `run_before_mutators` до `run_gates`.
- **Хост (`aragent-android` / `aragent-cli`):** чтение `.aragent/hooks/hooks.json` через `Workspace` port и снэпшот на старте сессии (правка на лету не ломает текущий пайплайн); **SHA-256 доверие к проекту** (от `hooks.json` + байтов локальных скриптов) в отдельном `local_state` (никогда в `config.toml`), управляется `hooks.trust = "ask" | "all"` (`Forbid` в проекте). **Даже в `Yolo` недоверенный проектный `hooks.json` не выполняет `shell`-действия без доверия.**
- `shell`-действия строго через `Shell::exec` с таймаутом (5s, кап 30s) и `CancelSignal`; payload с редакцией секретов через stdin или `0600`-файл с удалением (никогда через argv); коды: `0` = allow (+ JSON stdout), `2` = block + `stderr`, прочие = non-blocking warn (если не `on_error = "block"`). Небольшой набор opt-in примеров (отключены по умолчанию).
- Ключи `AppConfig` (`[hooks]`): `enabled`, `trust` (`Forbid` в проекте), `soft_mode`, `shell_timeout_ms`.
- Тесты: декларативные события, `exit 2` vs `exit 1`, SHA-256 сброс доверия, запрет `shell` в `Yolo` без доверия, `hooks.set_enabled = false`, `soft`-хвост без мутации `messages[0]`, re-arm на `compact`/rewind, payload не в argv.

**Гейт Фазы 4:** полный зелёный CI (Rust + clippy + Kotlin/APK).

---

## 5. ФАЗА 5 — Финальный релизный гейт `5.6` и `EmbeddingPort`

### 5.1 Релизный гейт `5.6`
1. E.3 Self-Hosting CLI на отдельной ветке (после восстановления квоты провайдера).
2. Финальный Device Smoke APK (включая Shadow Git rewind, `ContextMasked`, retry UI, `ApplicationExitInfo` 14/17/18/LMK, суммарный PSS 3 процессов ≤ ~500 МБ).

### 5.2 `feat(memory,embeddings): EmbeddingPort + pure-Rust BLOB cosine/RRF + /v1/embeddings`
- **Без нативных `.so` `LiteRT-LM` в APK** (до закрытия upstream 16 KB `GNU_RELRO` и префиксов `EmbeddingGemma 2`; если когда-либо подключать — только отдельным out-of-process сервисом, без `float16`).
- В `aragent-engine/src/ports.rs`: `EmbedKind::{Document, Query}`, `EmbeddingInfo`, `EmbeddingPort`, `UnavailableEmbeddingPort` (0 новых зависимостей).
- В `aragent-android/src/memory_store.rs` (на готовой таблице `memory_embeddings`, 0 DDL, 0 `sqlite-vec`): `put_embedding` (finite check + L2-нормализация + `f32::to_le_bytes`), `load_visible_embeddings` (кап 1024 строк / 8 MiB BLOB, сверх — откат к FTS5), RRF `k=60` поверх FTS5 в `DEFERRED`-транзакции; query embed async до `run_blocking`; `retain()` эмбеддит best-effort после коммита + bounded lazy backfill; при `Disabled` — побайтово текущий FTS5.
- В `aragent-android/src/embeddings.rs`: клиент `POST /v1/embeddings` (переиспользовать `validate_base_url`, `join_endpoint`, `router/tls.rs`, `read_bounded_body`, `wait_cancelled`), `Disabled` по умолчанию; облачный `openai_compat` требует `allow_remote = true`; `Loopback` без ключа покрывает локальные серверы (`Ollama`/`llama-server`/локальный OpenAI-compat). Вся секция `[embeddings]` — `Forbid` в проектном конфиге.

---

## 6. Отложенные модули и опциональный бэклог (только по явной команде владельца)

| Модуль / фича | Почему отложено | Что разблокирует |
|---|---|---|
| `aragent-mcp` | Клиентский фасад `mcp_search` + `mcp_call`, `env_vars` по белому списку, `Forbid` в проекте; не нужен до стабильных Фаз 3–5 | Явный запрос на внешние MCP-серверы |
| `5.4 All files` sheet / `C6` in-file find | Удобство просмотра файлов/поиска в `FullViewSheet` (макет готов) | Прохождение Device Smoke |
| `aragent-host` / `aragent-daemon` (UDS) | CLI работает поверх `aragent-android` через rlib; второго клиента нет | Второй клиент (TUI/IDE) поверх одного процесса |
| `aragent-ssh` / `aragent-codegraph` / `Hash-Todo` / `PR 4.7b` | Нет подтверждённой боли; `PR 4.7b` (пишущий `Worker`) опасен до стабильного E.3 | Результаты E.3 и конкретный сценарий |
| `memory.allow_from_external_content` / доп. `android-grammars` / UI-троттлинг 1000+ tok/s | Нет taint-трекинга и реальных замеров боли | Замеры на Device Smoke / Фазах 3–4 |
