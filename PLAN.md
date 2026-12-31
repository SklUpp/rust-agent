# План развития `~/rust-agent` (актуальный срез, 2026-12-31)

Единый актуальный план работ. Архив завершённых этапов и реестр коммитов:
`docs/status/plan-execution-state.md` и `git log`.

**База: `Plan.txt`** (145 строк, §§0–6 — неизменённый текст владельца; этот файл
§§0–6 = Plan.txt + маркеры superseded из консолидации доков). Отдельно записанные
планы поверх базы, в порядке получения (приоритет при конфликтах — более поздний):
ATT-30 (§«ATT-30» ниже; supersedes §2–§5 при конфликтах) → ATT-32 → ATT-33 →
ATT-34 → ATT-35 → ATT-36 (консолидированный Этап 0 + Фазы 3–5; supersedes
формулировки ATT-30-приложений при конфликтах). Статусы исполнения каждого —
в его разделе; старые планы ATT-19…29 свёрнуты в §1 и актуальны только как реестр.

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
- **Токенный инвариант:** `total_prompt = input_tokens + cache_read_tokens` (`TopBar ctx`/попап, 0 живого `cache_write` (legacy `cache_write_tokens` сворачивается в `input_tokens` только при фолде журнальных записей), 0 `$` в футерах); в футере хода `↑ in` = чистый некэшированный `input_tokens` отдельно от `cache_read_tokens`.
- **Атрибуция:** любой портированный алгоритм/вектор — только MIT/Apache-2.0/BSD/ISC/Unlicense с записью в `THIRD-PARTY-NOTICES.txt` в том же коммите (GPL/MPL/CC BY-SA — запрещены).
- **Принятые решения владельца (не пересматривать без нового поручения):**
  - **Q1 (UI кнопки):** норма — иконки без текста; документированное исключение — текстовые кнопки в `ApprovalCard` и `AskSheet` (`AgentSheets.kt`) ради ясности деструктивных действий. Цветные MIT-иконки файлов — в шапках/списках файлов, контурный лист — в мета-пилюлях. Футер — иконками без `·` и без видимых слов.
  - **Q2 (Hooks/TTSR):** единая система agent + project `hooks.json` с SHA-256 trust реализуется в Фазе 4.
  - **Q3 (Checkpoints):** страхующий `<ref>.lock` + удаление на `session.delete` в Фазе 2; полноценный Shadow Git вне `.git` пользователя — в Фазе 4.
  - **Конфиг (`AppConfig`, 38 ключей на Этап 0; фазы добавляют ключи по своим разделам):** секционный merge в `config.toml` без добавления `toml_edit` в `Cargo.lock`; `[permissions]` при ошибке парсинга fail-closed; проектный `<workspace>/.aragent/config.toml` без обхода родителей (соблюдает `Forbid`/`AddOnly`/`Allow`). Вне `config.toml` остаются `:ui` DataStore (`theme_mode`, `last_session_id`, `verbose_until_epoch_ms`, `DraftStore`, `agent_router_keys`), системные константы (`:router` 128 MiB + `GOGC=75`, Tokio 4/32, `snapshot_cap` 16 MiB, `max_cached_workspaces` 4, артефакты/CAS 256 MiB) и CLI-флаги (`--untrusted`, `--no-memory`, `--no-web`, `--config`).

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
- Добавить `preserve-and-continue` после тихого обрыва стрима **строго от уже зажурналированной границы `tool.result`** (никогда не переисполнять тулы с неизвестным статусом; лимит продолжений на `malformed-function` ≤ 3 на промпт — ATT-30 §3A: кап только при существующей ветке продолжения в `turn_loop.rs`, новую ветку не выдумывать).
- Ключи `AppConfig`: `execution.retry_on_thinking_only`, `execution.preserve_and_continue`.
- Тесты: thinking-only 1-retry cap + сброс незакоммиченного reasoning, overflow bypass, `Retry-After` fail-fast, отмена во время retry wait, `preserve-and-continue` без повторного исполнения тулов.

### 3.2 `feat(engine): latched edit.model_overrides, Hashline ±5 refresh & apply_patch hint, Levenshtein/suggestToolNames, cycle & output_sink fixes`
- `edit.model_overrides: BTreeMap<String, EditMode>` (`NextSession` — superseded ATT-30 §3A: `OnModelSwitch` + сброс `hashline_failures`; точные model IDs): защёлкивается в `RosterLatch(model, edit_mode, tools_disabled)` (пересчитывается при смене модели в сессии) и синхронно передаётся во все 4 потребителя (`turn_loop.rs`, `session_actor.rs`, `app_host.rs`, `tool_scheduler.rs`).
- Hashline: в `hashline_success` добавлять окно `±5` строк (ATT-30 §3A: ширина из `edit.hashline_post_context_lines`, дефолт 5; кап ≤ 40 строк/файл) из `PreparedFile.after` рядом с `[path#NEWTAG]`; на промахе хэша расширить контекст до `±5` и возвращать `ToolExecution::failed` с `EditHashlineDetails` (без авто-rescue сдвинутых строк и без обрыва хода); после `N = 3` подряд ошибок (`edit.hashline_fallback_after`) одноразово подсказывать `apply_patch` **только если `apply_patch` не отключён в `tools.disabled`**.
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
- В `apply_history_event` (`ports/history.rs`): подменять замаскированные `tool_result` на `artifact://`-заглушки и атомарно очищать `Message.reasoning` + `ToolCall.thought_signature` на **всех завершённых исторических ходах до текущего** (ATT-30 §3A уточняет границу: `seq <= context_masked.seq`, включая ходы между `masked_until_seq` и событием; ходы после события и текущий ход никогда не трогать — строгий паритет `live == reopen`).
- 1-shot реактивный recovery на `HTTP 400` signature error: матчить строго Gemini `invalid`/`corrupted thought signature` и Anthropic `invalid signature in thinking block` / `bound to a different conversation` (**никогда** `missing thought_signature` / `expected thinking`), однократно очистить `reasoning` + `thought_signature` из исторических ходов (без мутации JSONL и без расхода `stream_retries`) и повторить запрос.
- Ступень 2 (`ContextCompacted`) запускать только если после маскирования контекст ≥ порога или нет безопасного среза (ATT-30 §3A добавляет порог минимальной экономии ≥10%: меньше — сразу `ContextCompacted`); добавить индекс уцелевших `artifact://` в хвост summary, `progress-guard` (`compaction.progress_guard_percent`, дефолт `80`) и `413 headroom-guard` (`compaction.http413_headroom_percent`, дефолт `10`).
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
- **Хост (`aragent-android` / `aragent-cli`):** чтение `.aragent/hooks/hooks.json` через `Workspace` port и снэпшот на старте сессии (правка на лету не ломает текущий пайплайн); **SHA-256 доверие к проекту** (от `hooks.json` + байтов локальных скриптов) в отдельном `local_state` (никогда в `config.toml`), управляется `hooks.trust = "ask" | "all"` (`Forbid` в проекте). **Даже в `Yolo` недоверенный проектный `hooks.json` не выполняет `shell`-действия без доверия.** (ATT-30 §4A усиливает: без доверия блокируется весь файл целиком, включая декларативные `inject`.)
- `shell`-действия строго через `Shell::exec` с таймаутом (5000 мс, кап 30000 мс — ключ `shell_timeout_ms`) и `CancelSignal`; payload с редакцией секретов через stdin или `0600`-файл с удалением (никогда через argv); коды: `0` = allow (+ JSON stdout), `2` = block + `stderr`, прочие = non-blocking warn (если не `on_error = "block"`). Небольшой набор opt-in примеров (отключены по умолчанию).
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

## ATT-30 — уточнённый исполнительный план Фаз 1–5 (записан 2026-12-31, приоритет по поступлению)

> Этот раздел supersedes формулировки §2–§5 при конфликтах; §0 остаётся базовым стоп-листом с поправками ниже.

### 0A. Поправки владельца к §0 (действуют с этого раздела)
- **Стоп-лист (повтор §0; новое — `rewrite_args` в v1 хуков):** `schema_repair` stray-drop, `ReasoningStallGuard`, `yield-to-ask` LLM-judge, `advisor-watchdog`, обратимая обфускация секретов, `SPILL_FLOOR = 8 KiB`, `pack-refs`/`git gc --prune=now`, локальные генеративные LLM в `:server`, `${VAR:-default}` в TOML, polling-вотчер, `rewrite_args` в v1 хуков, домены `disasm`/browser/DAP/LSP.
- **`toml_edit` запрещён в `Cargo.lock`:** остаётся секционный merge ATT-30; комментарии внутри затронутой секции на перерендеренных строках нормализуются.
- **Модель применения настроек — 4 режима:** `Live` (через `Arc<RwLock<AppConfig>>`, без сброса KV-кэша); `OnModelSwitch` (смена модели пользователем и `edit.model_overrides`, сразу при переключении); `AtCompaction` (остальные ломающие префикс правки: ручной `edit.mode`, `tools.disabled`, `context.*`, `discovery.skills` — до ближайшего `ContextCompacted`/`rewind`); `NextSession` (`edit.enforce_seen_lines`, правки `hooks.json`, структурные капы актора — при переоткрытии/новой сессии). `AtCompaction`/`NextSession` в UI — **непостоянная пометка**, вычисляемый diff без хранения на диске.
- **UI-пометки в чате (уточнение владельца, новейшее):** показ только **фиксированным спецблоком в порядке ленты сразу под футером хода** — курсив, отступы сверху и снизу, только в потоке чата, **без floating/overlay**; исчезают **в том же порядке чата** (появлением следующего футера/сжатия/rewind по применимости), не всплывая и не закрепляясь вне ленты.
- **Токенный инвариант:** `total_prompt = input_tokens + cache_read_tokens`; футер хода `↑ in` = чистый некэшированный `input_tokens` отдельно от `cache_read_tokens`; 0 `$` в футерах.

### 2A. Этап 0 — гейт и Device Smoke #1
- CI: подтвердить полный прогон (Android/Kotlin unit, ktlint, detekt, Go `:router`, APK/16KB) без paths-filter skip; названный прогон `52906126594` фактически красный (Kotlin lint + Rust tests (b) на `736c712a`, исправлены позже) — преемник должен быть зелёным целиком.
- Дерево: `packages/coding-agent/` отсутствует; `<ref>.lock` + чистка на `session.delete`; `sleep 60 >&2 &` тест; deny-тесты в обе стороны; 38 ключей без мёртвых и без `[router]`/`worker_threads`; LRU защищает активную сессию и `pin`; stall-кап 2500 мс актуален.
- Дозакрытие: миграция `custom_thinking_level` рядом с `permission_mode`; `--provenance` no-op алиас `config show`; чистка tokenizer-комментариев; Q1 в pr-d, Q2/Q3 + компромисс без `toml_edit` в execution-state; двойное напоминание soft-хуков только в бэклоге (v1 = одноразовый `soft`); локально удалить `crates/aragent/.graphtrail/`.
- Smoke #1: 90–120 Гц, `360dp + fontScale 1.3x`, AMOLED + Light, `SteerMiniBar` (× без черновика), бейджи `[⊘][⚠][»]`, TPS + чистый `↑ in`, `ContextUsedPopup`, PSS ≤ ~500 МБ, `live heap :router` при `128 MiB + GOGC=75`.

### 3A. Фаза 3 — усиление движка
- **3.1 Retry:** thinking/whitespace-only не ветируют ретрай; сброс незакоммиченного `reasoning` и `decode_ms` в `begin_attempt`; thinking-only обрыв — макс. 1 ретрай; `isContextOverflow` мимо ретраев в компактизацию; `Retry-After > retry_sleep_cap_secs` — fail-fast; UI-событие ожидания ретрая, отменяемое `Stop` (через генератор DTO); `preserve-and-continue` строго от зажурналированной `tool.result`, кап ≤3 на `malformed-function` только при существующей ветке. Ключи: `execution.retry_on_thinking_only`, `execution.preserve_and_continue`.
- **3.2 ApplyScope + edit:** `OnModelSwitch` для `edit.model_overrides` (пересчёт `RosterLatch` + сброс `hashline_failures`, проброс во все 4 потребителя); `AtCompaction`/`NextSession` по §0A с непостоянными пометками-diff; Hashline `±N` из `edit.hashline_post_context_lines` (дефолт 5, кап ≤40), miss → `ToolExecution::failed` + `EditHashlineDetails`, после `edit.hashline_fallback_after` (дефолт 3) одноразовая подсказка `apply_patch` если не отключён; `ensure_only_keys` Levenshtein≤2/prefix did-you-mean без ослабления `Err`; `suggestToolNames` trailing-segment из `~/omp-ts-latest` (MIT, notices). Цикл: ранний гейт `EditHashline`, tail wrap-up (`execution.wrap_up_enabled`), сброс `empty_stops` на steer, наследование `thinking_level` Reviewer, O(1)-заголовки `output_sink` без Vec/regex. Ключи: `edit.model_overrides`, `edit.hashline_post_context_lines`, `edit.hashline_fallback_after`, `execution.wrap_up_enabled`.
- **3.3 ContextMasked:** пороги инжеста `50 KiB`/`superseded_read_results` не менять; `EventKind::ContextMasked` с `masked_until_seq`, `masked_results[{call_id, artifact_ref, original_bytes}]`, `tokens_before/after`, `model` (0 I/O в фолде только для чистой проекции); на пороге, не per-turn, с `dropped_has_real` и **минимальной экономией ≥10%** (иначе сразу `ContextCompacted`); spill тяжёлых старых `tool_result` с `pin=true`; в фолде — stub `artifact://` и атомарная очистка `reasoning`+`thought_signature` на ходах `seq <= context_masked.seq` (включая между `masked_until_seq` и событием, не трогая текущий и поздние; паритет `live == reopen`); 1-shot recovery на HTTP 400 по строгим фразам Anthropic/Gemini (normalize: убрать `` ` ``, lowercase; никогда `missing thought_signature`/`expected thinking`), без расхода `stream_retries`; ступень 2 при остатке ≥ порога/нет среза; `AtCompaction`-правки применяются на этой границе и на rewind; guards `compaction.progress_guard_percent=80`, `compaction.http413_headroom_percent=10`; ключи `compaction.shake_enabled`, `compaction.shake_min_tool_tokens` + guards.
- **3.4 web_fetch BM25:** `html_to_markdown` сохраняет `<h1>`–`<h6>` в `#`; в движке `render_fetch_body` опциональный `query`, пассажи 200–2000 симв., BM25-lite по документу, без query — `#`-близость + длина − плотность ссылок/бойлерплейта; топ-N в порядке документа с исходными строками через `bound_output`, диапазоны в `WebFetchDetails.notes`; `:raw`/`:N-M`/`:-N` обходят ранкер.

### 4A. Фаза 4
- **4.1 Shadow Git:** `<app_data>/checkpoints/<workspace_hash>/`, приватный `gitdir` без `alternates`, `index.shadow` racy-safe stat-кэш с `(size, mtime_sec, mtime_nsec, mode)` и `file_mtime < index_mtime` + предохранитель; per-dir `.gitignore` + hard-исключения (`.env*` кроме example/sample, `.aragent-tmp/**`, симлинки наружу, `> max_file_mb`, неотслеживаемые бинарники >1 MiB); diff-scoped restore с RAII safety-снимком и автооткатом; `shadow_diff_preview`, `shadow_prune` + pure-Rust mark-and-sweep внутри shadow под `op_lock`; пользовательский `.git` не трогать никогда; `skipped_nested_repos` в Rewind-диалоге. Ключи `[checkpoints]`: `max_file_mb`, `max_turns_per_session`, `excludes` (AddOnly).
- **4.2 Hooks:** `on_pre_compact`/`stop_reason`/`SessionResetter`, `HookPipeline::set_enabled` + RPC `hooks.set_enabled`; порядок agent→project, `run_before_mutators` → `run_gates`; действия v1 без `rewrite_args`; проектный `hooks.json` — **полное блокирование без SHA-256 trust, включая декларативные `inject` даже в Yolo**, без тихого пропуска (видимое предупреждение в UI и stderr CLI); snapshot на старте сессии, live-правка не ломает пайплайн и даёт NextSession-пометку; shell только через `Shell::exec` 5s/кап 30s + CancelSignal, payload через stdin/`0600`-файл, никогда argv; ключи `[hooks]`: `enabled`, `trust` (Forbid в проекте), `soft_mode`, `shell_timeout_ms`.

### 5A. Фаза 5
- **5.1 Гейт 5.6:** E.3 на отдельной ветке после квоты; финальный Smoke (Shadow rewind + `skipped_nested_repos`, `ContextMasked` + 400 recovery, retry UI, непостоянные пометки, `ApplicationExitInfo` 14/17/18/LMK, PSS ≤ ~500 МБ).
- **5.2 EmbeddingPort:** движок `EmbedKind::{Document,Query}`, `EmbeddingInfo`, `EmbeddingPort`, `UnavailableEmbeddingPort`; хост `put_embedding`/`load_visible_embeddings` (кап 1024/8 MiB), RRF k=60 в DEFERRED, query embed async, `retain()` захватывает IDs из `store.add()` + bounded backfill, при Disabled — текущий FTS5 байт-в-байт; клиент `/v1/embeddings` без новых `.so`, `[embeddings]` Forbid в проекте.

### 6A. Бэклог ATT-30 (только по явной команде)
`aragent-mcp`; двойное напоминание soft-хуков (`hooks.soft_double_remind`); `5.4 All files`; C6 in-file find; `memory.allow_from_external_content`; доп. грамматики; UI-троттлинг 1000+ tok/s; `EmbeddingPort` на session_search/URL; `aragent-host`/`aragent-daemon`/`aragent-ssh`/`aragent-codegraph`/`PR 4.7b`.

### UI-правки владельца (новейшие, supersede §2–§5 по внешнему виду)
- **Рамка блока ввода:** у композера нет внешней рамки/outline всего блока и нет внутренней горизонтальной линии между строкой ввода и нижним статус-рядом (только заливка `surfaceContainerLow`); аргумент `border=` и divider в `ComposerPanel` удаляются.
- **Разделитель ходов в чате:** горизонтальной линии между ходами нет; `isTurnStart`-отступ `md` остаётся, `HorizontalDivider` и `TURN_DIVIDER_ALPHA` удаляются.

---

## ATT-32 — полировочный проход UI/UX (записан 2026-12-31, поверх актуального `HEAD`)

> Отдельный план владельца. Действует после ATT-30; при конфликтах с более ранними UI-формулировками побеждает этот раздел.
> Инварианты: re-anchor на `HEAD` перед каждым пунктом; 1 подпункт = 1 атомарный коммит + независимый read-only Reviewer + Termux-гейты (`ktlint`, DTO, contracts, docs, `git diff --check`); тяжёлые Gradle/detekt/APK — на CI без paths-filter skip; 0 новых detekt-подавлений; 0 захардкоженных цветов вне темы в AMOLED и Light; 0 изменений в `aragent-engine`/протоколе; интерактивные зоны ≥48dp; метрики `tnum`/моно; футер без видимых слов.

### Волна 1 — карточки тулов, `↗`, `[Wrap]`, свёрнутые строки, пилюли, `Glob`
- **1.1 Коммит `fix(chat-ui): frameless collapsed tool rows, expanded-only overflow FullView, compact Wrap gating, wider error pill`:**
  - свёрнутый однострочный тул — компактная строка 34–36dp **без внешней рамки/коробки**, вдоль направляющей полосы группы; hairline `outlineVariant` r8 только у раскрытого контейнера `input`/`output`; тот же `item(key = callId)`, одинаковый верхний отступ текста шапки в свёрнутом/раскрытом виде (без прыжка при тапе); свёрнутая ошибка — 2dp красная полоса непосредственно под безрамочной строкой заголовка, без разрыва;
  - `↗` только при `expanded == true` И реальном `inputOverflows || outputOverflows || isTruncated || tabs.size > 1` (не на свёрнутых строках, 1-строчной ошибке, пустом Recall 0, поместившемся `Glob *`);
  - плавающая `[Wrap]` только на текстовых/кодовых/логовых `output` с переносом длинных строк; никогда на 1-строчной ошибке, пустом выводе, `Glob`, multi-file `Read`; компактная 26–28dp визуально, иконка 14dp, ON = `surfaceContainerHighest` 100%, OFF = приглушённый контур 55%; правый/верхний резерв, чтобы не перекрывала текст;
  - error-pill кап ~88–96dp для `NotFound`/`Timeout`/`Denied`/`Invalid`/`exit 128` без обрезки, длиннее — мягкий правый фейд; миллисекунды локализовать (`141 мс` / `141ms`); `Recall` — одна пилюля `[▣ N]` без ложной `[✓]` на 0; парная `[▣ N | ✓]`/`[▣ N | ⊘]` только для `Retain`/`MemoryEdit`;
  - тесты: предикат `↗`, предикат `[Wrap]`, `NotFound` без обрезки, формат `Recall` vs `Retain`.
- **1.2 Коммит `fix(chat-ui): multi-file Read & outline polish, scroll fade on clipped outputs, bounded Glob FlowRow, syntax contrast`:**
  - нижний градиентный фейд ~20dp без перехвата касаний строго при `canScrollForward == true` + затухающая микро-полоса прокрутки на прокручиваемых `output`/`input` (`Find`, multi-file `Read` и др.);
  - multi-file `Read` свёрнуто: `<первый_файл> +<N-1>`; раскрыто: `FileTypeIcons` векторы 16–18dp, строки 44–48dp, диапазоны `10-55` при наличии, приглушённый правый `›`; `Read :outline`: нижние поля input 6–8dp вместо ~20dp, без двойной синтетической нумерации когда строки уже начинаются с `[lines a-b]`;
  - `Glob` на `HEAD`: ограничить композицию (реализовано: первые 60 путей + `+N`, `outputOverflows=true` → `↗`), чтобы 300+ путей не просаживали кадры;
  - монохромная подсветка читаемее: keyword 100% + SemiBold, идентификаторы 88%, строки/числа 72%, комментарии 48%, проверка AMOLED + Light;
  - тесты: `<file> +N`, скрытие gutter для `:outline`, кап `Glob`.

### Волна 2 — попапы контекста и сжатия
- **2.1 Коммит `fix(ui): fix 0% in compact popover, add AMOLED backdrop scrim, redesign ContextUsedPopup treemap & tabbed chart`:**
  - попап сжатия: вместо raw `0%` единый `formatContextPercent` (`<1%` при `used > 0`, совпадение с TopBar);
  - оба попапа: с `Popup` на `Dialog(usePlatformDefaultWidth=false, decorFitsSystemWindows=false)` или root-overlay `Box` + `BackHandler`, кликабельный scrim (`Color.Black` 0.72 AMOLED / `scrim` 0.45 Light), карточка заякорена в `TopEnd` под TopBar;
  - `ContextUsedPopup`: шапка «Использование контекста» + итог провайдера справа (`9.0k · <1%`); тремап приглушёнными тональными контейнерами с тонкой рамкой 1dp и подписями внутри ячеек по площади (никогда пустые глухие квадраты); график — 3 вкладки (`Добавлено|Всего|Кэш`), 1 столбец на ход, кап 24–30 ходов, ось X (`#1 · …`, `пик +…`, `#N · …`); подитоги токенов справа в заголовках секций «Сессия» и «Настройка и правила»;
  - тесты: `formatContextPercent` в попапе сжатия, переключение серий графика, подитоги секций.

### Волна 3 — футер, таблицы, inline-code, FAB, scrims ленты
- **3.1 Коммит `fix(chat-ui): icon-only footer speed & spacing, icon-only table expand with adaptive columns, opaque FAB and feed scrims`:**
  - футер: видимые слова `ток/с` заменить контурной иконкой скорости 12–13dp (`contentDescription`) + число; зазор иконка↔число 2–3dp во всех сегментах справа (`↑ 3.0k`, `↓ 654`, `[кэш] 12.3k`, `[⚡] 194.7`), без слипаний;
  - Markdown-таблицы: текстовую кнопку `expand` заменить компактной контурной `↗` 48dp с `contentDescription`, без пустой 40dp-полосы; ширина колонок адаптивно по содержимому с горизонтальным скроллом при сумме > экрана (даты/числа не рвутся на 2 строки);
  - inline-code: вертикальный паддинг `drawBehind`-пилюль −1dp или `lineHeight` абзацев +1sp (без слипания соседних строк);
  - FAB `[↓]`: непрозрачный фон (`surfaceContainerHigh` + 1dp `outlineVariant` + лёгкая тень); scrims ленты 8–10dp градиентом без перехвата касаний: сверху под TopBar при `canScrollBackward`, снизу над композером при `canScrollForward`.

### Волна 4 — композер, TopBar, сайдбар, доки
- **4.1 Коммит `fix(ui): fix phantom composer cursor on IME dismiss, cohesive bottom status chips, TopBar live title & sidebar polish`:**
  - поле ввода не захватывает фокус автоматически без тапа; edge-triggered сброс фокуса строго на `wasImeVisible && !isImeVisible` по `WindowInsets.ime.getBottom(density) > 0`, открытие по тапу не ломать;
  - модель+thinking — один обособленный блок (`surfaceContainerLow` + тонкий `outlineVariant`, 2 тап-зоны ≥48dp, шеврон `⌄` на обоих, thinking скрыт при `reasoning == false`); `YOLO ⌄` той же минимальной пилюлей; индикатор ближе к контексту; кнопка отправки визуально 36dp при тап-зоне 48dp;
  - TopBar: живое имя сессии вместо `Aragent` во время хода; `ctx <1%` лёгкой кликабельной пилюлей; штрих `ServerStack` выровнять с `≡`;
  - сайдбар: `scrimColor` AMOLED `Color.Black` 0.72; строки недавних сессий — `воркспейс · время` (или превью/модель) для различимости одноимённых; одиночный контурный полумесяц вместо двойного; толщина `+` выровнена;
  - тесты: edge-triggered IME dismiss, обновление заголовка TopBar.
- **4.2 Коммит `docs(status): update pr-d-interface-rules.md and PLAN.md with expanded-only FullView and icon-only footer speed`:**
  - зафиксировать безрамочные свёрнутые строки тулов, `↗` только у раскрытого переполненного блока, иконку скорости в футере без слов, `Recall` без ложной галочки, цветные MIT-иконки файлов в шапках vs контурный лист в пилюлях;
  - после зелёного CI — APK + короткий Device Smoke по Волнам 1–4 в AMOLED и Light на 360dp.

> **Статус реализации (2026-12-31):** волны 1.1–4.1 приземлены
> (`ec94b86f`, `e52759c3`, `3e0a7dfd`, `28f70d80`, `1d33af2e`
> соответственно). Факт для производных доков: свёрнутые строки тулов
> безрамны (рамка только у раскрытого), `↗` — только у раскрытого
> переполненного блока, скорость в футере — контурная иконка болта
> без видимых слов, `Recall` — одна пилюля `[▣ N]` без ложной
> галочки, цветные MIT-иконки файлов остаются в шапках/списках, а в
> мета-пилюлях — монохромный контурный лист. Полный CI и Device
> Smoke — следующие шаги; до зелёного CI волны не считаются
> принятыми.

---

## 6. Отложенные модули и опциональный бэклог (только по явной команде владельца)

| Модуль / фича | Почему отложено | Что разблокирует |
|---|---|---|
| `aragent-mcp` | Клиентский фасад `mcp_search` + `mcp_call`, `env_vars` по белому списку, `Forbid` в проекте; не нужен до стабильных Фаз 3–5 | Явный запрос на внешние MCP-серверы |
| `5.4 All files` sheet / `C6` in-file find | Удобство просмотра файлов/поиска в `FullViewSheet` (макет готов) | Прохождение Device Smoke |
| `aragent-host` / `aragent-daemon` (UDS) | CLI работает поверх `aragent-android` через rlib; второго клиента нет | Второй клиент (TUI/IDE) поверх одного процесса |
| `aragent-ssh` / `aragent-codegraph` / `Hash-Todo` / `PR 4.7b` | Нет подтверждённой боли; `PR 4.7b` (пишущий `Worker`) опасен до стабильного E.3 | Результаты E.3 и конкретный сценарий |
| `memory.allow_from_external_content` / доп. `android-grammars` / UI-троттлинг 1000+ tok/s | Нет taint-трекинга и реальных замеров боли | Замеры на Device Smoke / Фазах 3–4 |

---

## ATT-33 — стабилизационный проход перед Фазой 3 (2026-12-31)

Двойная перепроверка аудита: снято как оверхед — derivedStateOf для
canScrollForward/Backward (Foundation 1.4+ уже хранит их в mutableStateOf),
переименование проекта семантики Total в ContextUsedPopup (кумулятивная
сумма Added — намеренно), миграция на TextFieldState и чистка baseline
god-классов. Подтверждено: App Freezer даёт ложные ANR (elapsedRealtime
скачет после разморозки), DstOut без graphicsLayer Offscreen — чёрная дыра
(дешевле SrcOver Transparent→container), SideEffect-мутация fieldValue —
1-кадровый рассинхрон. toml_edit в Cargo.lock отсутствует — section-merge
остаётся, чиним построчный парсер.

### Блок 0 — проверка на месте до правок
- AndroidAgentRuntime.kt: permissionMode() не должен читать очищённый
  AgentPreferences ("yolo" после clearPermissionMode) и пушиться в движок
  на каждом старте — читать config.get(permissions.mode).
- ChatTimelineComponents.kt: UnifiedBlockCard используется ThinkingBlock —
  удалять только мёртвые ветки (showInputFull, diffGapExpanded).
- ChatStateReducer.kt: reconciledQueueAfterCancel при гонке с 500ms-retry.
- Репозиторий: sleep 60 тест есть (crates/pi-shell/tests/), packages/
  coding-agent/ и crates/aragent/.graphtrail/ отсутствуют, toml_edit нет.

### Блок P0 — блокеры сборки, безопасности, инвариантов
Android: ToolContainer импорты/композаблы (Icons.Outlined.Close,
minimumInteractiveComponentSize, clickable); FileTypeIcons '1' наравне с
'#', геометрия AragentIcons Language/GitBranch/HelpOutline/WrapText;
восстановление гейтов Approval/Ask в setForeground(true) через
probeSessionStatus+reconcileFromStatus; AskCoordinator per-requestId
поколения + reconcileTimedOutApproval; без зомби UiAsk(cancelled=true);
RichContent conflated-пайплайн вместо перезапускаемого LaunchedEffect.
Rust: bound_output pin:false + lease открытых акторов в FsArtifactStore;
policy.rs glob_matches (перебор длины для */?), пустой protected_paths = []
отличать от незаданного, относительные паттерны; config.rs fail-closed
не в Yolo; default_deny_commands fork-bomb (:(){) единым токеном и dd
of=/dev/ в любой позиции; pi-vcs delete_checkpoints skipped_locked без
remove_dir_all под писателем; app_host open_session синхронизация live_turn.

### Блок P1 — AppConfig, CLI, гонки состояния
Rust: config_store merge многострочных массивов, Some(None)-сброс, "" для
context.append_system_prompt, write_atomic через atomic_write_sync;
tools.git_bin в bundle или честный NextSession; live-читаемость
web.search_fallback_ddg/fetch_allow_local/subagents.* либо NextSession;
compaction.max_output_tokens в ModelRequest (не хардкод 4096);
memory.recall_limit и context.memory_index_bytes без хардкодов 20/4096;
memory.enabled=false применять на compaction без сброса KV; policy.set
сохраняет tool_overrides + live_config; удалить preset_patch/ARAGENT_PRESET
с неверной provenance. CLI: clap-подкоманды config init|show без чтения из
--thinking и блокировки при --config; флаги Option поверх config.toml без
дефолтов max_steps=100/mode=yolo; --preset подключить или удалить;
--untrusted и discovery.skills=false перед scan_skills; лимит 4 в
WorkspaceManager. Мелочи: Policy::denial_hint; BoundedText маркер обрезки;
framing финальные фреймы с timings; system_tokens по append_system_prompt.
Android: sessionBusy ownership (счётчик); durable_seq_gap не триггерить на
не-водяных событиях; selectModel сброс customThinkingLevel=null при
встроенном "high"; mergeThinkingMessages суммирует generationMs; staged
файлы удалять только при deleteSession/лимите/ручном удалении.
ProcessDiagnostics: watchdog пауза в фоне + сброс lastMainPongMs на
foreground; pid в имени exit-файла; Json.parseToJsonElement вместо
extractJson*; без target.delete() перед renameTo.

### Блок P2 — Main thread и UX
Perf: TimelineProjector ArrayList вместо entries+...; удалить мёртвый
collapsedOutputOverflow; DigestToolRow без синхронного summarize на Main;
metaPills с кэшем args/details + ключи durationMs/truncated; line caps в
read/write/DiffLinesView; кэш latestTodoItems; loadLabel в remember;
FullView без IntrinsicSize.Min и однопроходный top-3; SyntaxHighlighter
UTF-8 длина без аллокации + strong-проверка в SyntaxTokenCache.
UX: scroll fade перед alpha==0 выходом; ToolMetaPills SrcOver вместо
DstOut, exitCode 0 без "0", glob sentinel не в счёт; AskCard: галочка через
isAskQuestionAnswered, свайп вниз → onDismiss; Rewind: блок при
rewindPreviewFailed и без повторного RPC на Both↔FilesOnly; Sidebar: клик
по текущей сессии только закрывает шторку + verticalScroll; onSend без
updateInput; баннеры matchParentSize; убрать SideEffect-мутацию fieldValue;
единый rememberReduceMotion; RichContent клип ячеек таблицы вне зоны
кнопки; TurnDigest контраст warning + tint параметром; SessionInfo
failedTools ≡ TurnDigest; RouterLogSanitizer Basic + кавычки в scheme.

### Инварианты и Verification Gate
Бюджет схем тулов 13 531/13 600 байт не раздувать; attempt_emitted вето
не обходить; apply_history_event без I/O; AtCompaction-граница не ломать.
Rust: cargo test --workspace + тесты на LRU/pin/lease, glob_matches,
fail-closed TOML, fork-bomb/dd, многострочный массив config_store,
delete_checkpoints с .lock, CLI config/приоритет флагов. Android:
gradlew assistDebug+unit tests всех модулей, detekt без новых baseline,
тесты иконок/гейтов/зомби-ask/ANR-паузы/Rewind-блока.

**ATT-33 implementation status (2026-12-31):** all blocks implemented and per-slice
reviewed (parallel isolated slices + independent reviewer per slice + group phase
review + plan-vs-code reconciliation). Superseded audit items, recorded with
evidence rather than executed literally: `preset_patch` is retained
(engine-original, documented in `config.rs`; provenance fixed via the new
`ConfigProvenance::Preset` label) instead of deleted — the CLI `--preset` flag
was removed, so scripts fail loudly; `showInputFull`/`diffGapExpanded`/
`collapsedOutputOverflow` are live code, not dead — kept; `tools.git_bin` is
honest `NextSession` (startup-seeded bundles, "applies after app restart").
Literal one-token prompt `config` now parses as the config subcommand
(`-- config` remains the escape). Full CI and Device Smoke are the remaining
gates before Phase 3.

---

## ATT-34 — стабилизационный проход перед Фазой 3, вторая запись (2026-12-31)

Тот же текст двойной перепроверки аудита, записан отдельно по указанию владельца.
Дельты к ATT-33: баннеры — `IntrinsicSize.Max` → `matchParentSize()` (как в
`PromptCardShell`); AskCard swipe-down в модальном шите ведёт в `FoldedAskRow`
(не `CollapsedPromptStrip`); не перезаписывать `questionOffsets`, если y не
изменился; `subagents.max_concurrent` поименован в списке live-or-NextSession;
остальное (scope, Блок 0, P0/P1/P2, инварианты, Verification Gate) — как в ATT-33.
Исполнение ATT-34 = верификация пунктов ATT-33 по коду на текущем HEAD и
дозакрытие остатков (см. статус ATT-33 выше и отчёт сверки план↔код).

---

## ATT-35 — полировочный проход UI/UX, вторая запись (2026-12-31)

Текст совпадает с ATT-32 (4 волны: карточки тулов/`↗`/`[Wrap]`/пилюли/`Glob`;
попапы контекста с backdrop scrim и тремапом; футер/таблицы/FAB/scrims; композер/
TopBar/сайдбар/доки-синк), записан отдельно по указанию владельца. Исполнение =
верификация волн по коду на текущем HEAD (волны приземлены в ATT-32) и дозакрытие
остатков (в частности п. 1.1: единый верхний отступ шапки collapsed/expanded).
Перед реализацией — консолидация доков: конфликтующие с новейшими нормами места
в `docs/status/*` и ранних разделах PLAN.md правятся в сторону поздних разделов
(приоритет по поступлению; текущий PLAN.md — верховный источник поверх старых
планов ATT-19…29 и производных доков).

## ATT-36 — консолидированный план Этап 0 + Фазы 3→4→5 (2026-12-31)

Единый исполнительный план: §0 жёсткие правила (процесс 1 подпункт = 1 коммит +
Reviewer + Termux-гейты; перенсимость ядра; токенный инвариант; 4 режима
`ApplyScope` — `Live`/`OnModelSwitch` (без UI-пометки)/`AtCompaction`/
`NextSession` (непостоянные пометки-diff); стоп-лист), Этап 0 (гейт CI без
paths-filter skip, дерево, точечное дозакрытие, Device Smoke #1), Фаза 3
(3.1 retry + Retry UI + preserve-and-continue; 3.2 ApplyScope + `edit.model_overrides`
+ Hashline ±N + подсказки + цикл/`output_sink`; 3.3 `ContextMasked` + 1-shot 400
recovery + guards; 3.4 BM25-lite `web_fetch` + `#`-заголовки), Фаза 4 (4.1 Shadow
Git вне `.git` пользователя + mark-and-sweep внутри shadow; 4.2 unified hooks с
полным SHA-256 trust всего `hooks.json` + видимые предупреждения + одноразовый
soft), Фаза 5 (5.1 гейт 5.6, 5.2 `EmbeddingPort`). Базы `60d334b7` + `736c712a` из
текста ATT-36 superseded текущим HEAD как база исполнения (код — факт).
UI-пометки непостоянные: только фиксированный блок в порядке ленты строго под
футером хода, курсив, отступы сверху/снизу, без floating/overlay; исчезают в том
же порядке чата. Рамка композера удалена полностью; горизонтальный разделитель
между блоками агента и пользователя в чате удалён.
Открытый конфликт текста: стоп-лист ATT-36 (§0) запрещает «пресеты конфига», но
`preset_patch`/`ARAGENT_PRESET`-слой сохранены решением ATT-33 (provenance
починен) — удаление пресета из работающего конфига требует отдельного решения
владельца; до него код следует ATT-33-статусу, текст §0 помечен исключением.
