# План — индекс ссылок

База: [Plan.txt](Plan.txt). Индекс ссылок ниже; план ATT-42 вписан целиком
по указанию владельца (первая строка ATT-42: «Сначала синхронизируй PLAN.md
с уточнениями ниже»). Прогресс исполнения сюда не пишется. Приоритет при
конфликтах — более поздний по получению план.

- База: [Plan.txt](Plan.txt)
- [ATT-30](plans/att-30.md)
- [ATT-37](plans/att-37.md)
- [ATT-38](plans/att-38.md)
- [ATT-39](plans/att-39.md)
- [ATT-40](plans/att-40.md)
- [ATT-41](plans/att-41.md)
- [ATT-42](plans/att-42.md)
- [Self-Hosting / ExecutionBackend](plans/selfhost-execbackend.md)
- Статус: [docs/status/plan-execution-state.md](docs/status/plan-execution-state.md)
- Нормы UI: [docs/status/pr-d-interface-rules.md](docs/status/pr-d-interface-rules.md)

---

## ATT-42 — Этап 0 + Фазы 3 → 4 → 5 (консолидированный план)

Сначала синхронизируй `PLAN.md` с уточнениями ниже (один docs-коммит или внутри Этапа 0), затем последовательно выполни Этап 0 и Фазы 3 → 4 → 5 поверх актуального `HEAD` (`60d334b7` + ATT-30 `736c712a`).

> Синхронизация (этот коммит): базы `60d334b7`/`736c712a` superseded текущим HEAD как база исполнения (код — факт, приоритет по поступлению).

## 0. Жёсткие правила, инварианты и стоп-лист
1. **Процесс:** 1 логический подпункт = 1 атомарный коммит (Conventional Commits, автор `SklUpp <243209465+SklUpp@users.noreply.github.com>`). После каждого коммита — независимый read-only `Reviewer` (ship / fix-first) + лёгкие Termux-гейты:
   - `rustfmt --edition 2024 --check <touched .rs>`
   - `ktlint --editorconfig .editorconfig <touched .kt>`
   - `python3 scripts/gen-protocol-dto.py --check`
   - `python3 scripts/enumerate-contracts.py --check`
   - `python3 .github/scripts/check-docs.py`
   - `git diff --check`
   Тяжёлые сборки (`cargo test --locked`, `clippy --all-targets`, Gradle/detekt/ktlint/Go/APK) — на CI после каждой фазы. Пропуски через `paths-filter` за прогон НЕ засчитывать.
2. **Архитектурные границы:**
   - `crates/aragent-engine/src/` (prod): 0 `std::fs`, 0 Android/JNI/HTTP/SQLite/`gix`/`rmcp`/`russh`/`omp-*`.
   - Криптография и Android: `rustls-no-provider` + `ring`, `panic = "unwind"`, `opt-level = 3`, `strip`, 16 KB ELF alignment (0 `sqlite-vec` и 0 нативных `.so` `LiteRT-LM` внутри `libaragent.so`).
   - `ProtocolDtos.kt` менять только через `python3 scripts/gen-protocol-dto.py`; в `.github/detekt-baseline.xml` новых подавлений не добавлять; рабочий JSONL-журнал на записи не редактировать; таблицу `memory_embeddings` в `memory_store.rs` сохранять.
   - Атрибуция переносимых алгоритмов (MIT/Apache-2.0/BSD/ISC/Unlicense) — в `THIRD-PARTY-NOTICES.txt` в том же коммите.
3. **Токенный инвариант:** `total_prompt = input_tokens + cache_read_tokens` (`TopBar ctx`/попап, 0 живого `cache_write`, 0 `$` в футерах); в футере хода `↑ in` = чистый некэшированный `input_tokens` отдельно от `cache_read_tokens`.
4. **Модель применения настроек (4 режима):**
   - `Live` — сразу через `Arc<RwLock<AppConfig>>` без сброса KV-кэша.
   - `OnModelSwitch` — смена модели и `edit.model_overrides`: применяются сразу при переключении модели пользователем (без UI-пометки, это осознанное действие пользователя).
   - `AtCompaction` — остальные ломающие префикс правки (`edit.mode` вручную без смены модели, `tools.disabled`, `context.*`, `discovery.skills`): откладываются до ближайшего `ContextCompacted` или `rewind` (в UI — **непостоянная** пометка «Применится после сжатия», исчезающая автоматически при сжатии/rewind/переоткрытии).
   - `NextSession` — параметры, не действующие без перезапуска сессии (`edit.enforce_seen_lines`, правки `.aragent/hooks/hooks.json`, структурные капы актора): применяются при переоткрытии/новой сессии (в UI — **непостоянная** пометка «Применится после перезапуска сессии», вычисляемая в рантайме как diff без хранения на диске).
5. **Re-anchor обязателен:** перед каждой правкой перечитай актуальные `file:line` на текущем `HEAD` (ссылки прошлых скаутов могли сместиться).
6. **Стоп-лист (не реализовывать):** Idle Compaction, per-turn mid-history pruning, `snapcompact` PNG, `schema_repair` stray-drop, `ReasoningStallGuard`, `yield-to-ask` LLM-judge, `advisor-watchdog`, обратимая обфускация секретов перед провайдером, `SPILL_FLOOR = 8 KiB` на инжесте `output_sink.rs`, `sqlite-vec`, `pack-refs`/`git gc --prune=now` на `.git` пользователя, локальные генеративные LLM в `:server`, пресеты конфига, `[router]`/`worker_threads` в `config.toml`, `${VAR:-default}` в TOML, polling-вотчер на Android, `toml_edit` в `Cargo.lock` (остаётся секционный merge ATT-30), `rewrite_args` в v1 хуков, встроенные домены `disasm`/browser/DAP/LSP, GPL/MPL/CC BY-SA код.

---

## ЭТАП 0 — Переходный гейт Фаз 1–2 и короткий Device Smoke #1 (0–2 коммита)
1. **Проверка CI и остатков Фазы 2:**
   - убедись, что CI `52906126594` (или последний прогон на `main`) реально выполнил Android/Kotlin unit-тесты, `ktlint`, `detekt`, Go host-тесты `:router` и сборку APK / 16 KB ELF (не `paths-filter` skip);
   - подтверди по дереву (или дозакрои): удаление `packages/coding-agent/` (`rg` = 0); `<ref>.lock` в `pi-vcs/src/git/mutate.rs` + удаление `refs/aragent/checkpoints/<sid>/*` при `session.delete`; регрессионный тест `sleep 60 >&2 &` в `pi-shell`; обратные тесты `deny_commands` (`mkfs.ext4 /dev/sda`, `/sbin/mkfs.btrfs`, `rm -fr /`, `rm -rf /*`, `sudo rm -rf /`) рядом с `mkfs.rs`/`/home/user`; отсутствие мёртвых ключей будущих фаз и `[router]`/`worker_threads` в 38 ключах `AppConfig`; защита активной сессии и `pin` в LRU `FsArtifactStore`; актуальность 2500 ms stall-капа в `ModelUsage.generation_ms`.
2. **Точечное дозакрытие (1 коммит):**
   - однократная миграция `custom_thinking_level` из `:ui` `AgentPreferences.kt` рядом с `permission_mode` (только при непустом значении и не перезаписывая уже заданный ключ в `config.toml`);
   - `--provenance` как совместимый no-op алиас `config show` (provenance печатается по умолчанию);
   - вычистить устаревшие комментарии от удалённого Python eval-токенизатора в `aragent-android/src/policy.rs`;
   - закрыть Q1 в `docs/status/pr-d-interface-rules.md`, Q2/Q3 + компромисс без `toml_edit` в `docs/status/plan-execution-state.md`, и зафиксировать двойное напоминание для `soft`-хуков в доках/бэклоге (v1 = одноразовый `soft`);
   - локально удалить нетрекаемый `crates/aragent/.graphtrail/`.
3. **Короткий Device Smoke #1 (после сборки APK и «го» владельца):** проверить 90–120 Гц скролл, `360dp + fontScale 1.3x`, AMOLED + Light, `SteerMiniBar` (`×` без возврата в черновик), бейджи `[⊘][⚠][»]`, `generation_ms` TPS + чистый `↑ in`, `ContextUsedPopup`, реальный PSS 3 процессов (≤ ~500 МБ) и `live heap` `:router` (`128 MiB + GOGC=75`).

---

## ФАЗА 3 — Усиление движка (4 атомарных коммита)

### 3.1 `feat(engine,ui): OMP-grade retry policy, thinking-only retry cap, Retry UI event & preserve-and-continue`
- Не накладывать вето ретрая на thinking-only и whitespace-only дельтах; при ретрае сбрасывать незакоммиченный `reasoning` неудачной попытки и состояние `decode_ms` в `DeltaCollector::begin_attempt`; ограничивать повторный thinking-only обрыв **1 ретраем**.
- Направлять `isContextOverflow` строго в ветку компактизации, минуя цикл ретраев; при `Retry-After > retry_sleep_cap_secs` завершать попытку сразу (fail-fast).
- Пробросить UI-событие ожидания ретрая (отменяемое кнопкой `Stop`): `AgentEvent` → `python3 scripts/gen-protocol-dto.py` → `ProtocolDtos.kt` → отображение статуса ретрая в Android UI.
- Добавить `preserve-and-continue` после тихого обрыва стрима **строго от уже зажурналированной границы `tool.result`** (никогда не переисполнять тулы с неизвестным статусом; кап ≤ 3 на `malformed-function` добавлять **только** если такая ветка продолжения уже существует в `turn_loop.rs`, не выдумывая новую ветку).
- Ключи `AppConfig`: `execution.retry_on_thinking_only`, `execution.preserve_and_continue`.
- Тесты: thinking-only 1-retry cap + сброс reasoning/`decode_ms`, overflow bypass, `Retry-After` fail-fast, отмена во время retry wait, `preserve-and-continue` без повторного исполнения тулов.

### 3.2 `feat(engine,ui): ApplyScope (OnModelSwitch/AtCompaction/NextSession) with transient badges, edit.model_overrides, Hashline ±N refresh & apply_patch hint, Levenshtein/suggestToolNames, cycle & output_sink fixes`
- **4 режима `ApplyScope` и непостоянные UI-пометки:**
  - `OnModelSwitch`: `edit.model_overrides: BTreeMap<String, EditMode>` (точные model IDs) пересчитывается в `RosterLatch` сразу при смене модели пользователем и синхронно передаётся во все 4 потребителя (`turn_loop.rs`, `session_actor.rs`, `app_host.rs`, `tool_scheduler.rs`); при смене модели сбрасывать счётчик `hashline_failures` (переход `Replace → Hashline` остаётся fail-closed с подсказкой перечитать файл без тега);
  - `AtCompaction`: ручное изменение `edit.mode` (без смены модели), `tools.disabled`, `context.*`, `discovery.skills` откладываются до ближайшего `ContextCompacted` или `rewind` (пересборка `LatchedBands` + `RosterLatch` из актуального `AppConfig`);
  - `NextSession`: `edit.enforce_seen_lines` (и структурные капы актора) применяются только в новой/переоткрытой сессии;
  - в `ConfigReloadReport` / UI отдавать вычисляемый на лету diff pending-ключей для `AtCompaction` и `NextSession` — рендерить в Android UI **непостоянной** пометкой (исчезает автоматически после сжатия, rewind или переоткрытия сессии).
- **Hashline:**
  - в `hashline_success` и `mismatch_message` брать ширину окна из `edit.hashline_post_context_lines` (дефолт `5`, кап ≤ 40 строк/файл) из `PreparedFile.after` рядом с `[path#NEWTAG]`;
  - на промахе хэша возвращать `ToolExecution::failed` с `EditHashlineDetails` (без авто-rescue сдвинутых строк и без обрыва хода);
  - после `N = 3` подряд ошибок (`edit.hashline_fallback_after`) одноразово на серию подсказывать `apply_patch` **только если `apply_patch` не отключён в `tools.disabled`**.
- **Подсказки без stray-drop:**
  - в `ensure_only_keys` (`args.rs`) добавить `" (did you mean \`{nearest}\`?)"` (Levenshtein ≤ 2 / prefix), сохраняя строгий `Err`;
  - в `prepare_call_with` / `prepare_depth0_call` / `ensure_known_tool` перенести trailing-segment логику `suggestToolNames` (из `~/omp-ts-latest`, MIT + запись в `THIRD-PARTY-NOTICES.txt`), сохраняя префикс `unknown tool: {name}`.
- **Цикл хода и `output_sink.rs`:** проверить на `HEAD` и дозакрыть: ранний гейт `EditHashline` в `prepare_depth0_call`; KV-безопасный tail wrap-up родителя на `max_steps` (ephemeral `Message::user` в хвосте, `execution.wrap_up_enabled`); сброс `empty_stops` на `steer`; наследование `thinking_level` для `Reviewer` при совпадении модели; потоковые O(1)-заголовки секций в `output_sink.rs` (без `Vec<&str>` и без `regex`).
- Ключи `AppConfig`: `edit.model_overrides`, `edit.hashline_post_context_lines`, `edit.hashline_fallback_after`, `execution.wrap_up_enabled`.
- Тесты: `OnModelSwitch` vs `AtCompaction` vs `NextSession`, сброс непостоянных пометок на сжатии/rewind, `±N` из конфига + кап, `ToolExecution::failed` на miss, подавление подсказки при `apply_patch` в `tools.disabled`, `ensure_only_keys` + `suggestToolNames`, tail wrap-up, `steer` сбрасывает `empty_stops`.

### 3.3 `feat(compaction): ContextMasked (spill + atomic reasoning/signature clear) -> ContextCompacted, 1-shot 400 signature recovery, guards`
- Inline-порог инжеста `50 KiB` в `output_sink.rs` и проектный `superseded_read_results` (`compaction.rs`) не менять.
- Добавить `EventKind::ContextMasked` (`"session.context_masked"`) с `{ masked_until_seq, masked_results: Vec<MaskedToolRef { call_id, artifact_ref, original_bytes }>, tokens_before, tokens_after, model }` (0 I/O в чистом фолде).
- В `compact_history` (строго на пороге, не per-turn; с анти-петлевым `dropped_has_real` и **порогом минимальной экономии**: если маскирование не опускает контекст ниже порога и экономит `< 10%`, не писать `ContextMasked` и сразу идти в `ContextCompacted`, чтобы не ломать KV-кэш дважды):
  1. асинхронно сохранить тяжёлые старые `tool_result` (`seq <= masked_until_seq`, > `compaction.shake_min_tool_tokens`, кроме `skill://`/`ask`/`todo` и уже замаскированных) в `ArtifactStore` с `pin = true`;
  2. записать `EventKind::ContextMasked`.
- В общем чистом фолде `apply_history_event` (`ports/history.rs`): подменять замаскированные `tool_result` на `artifact://`-заглушки и атомарно очищать `Message.reasoning` + `ToolCall.thought_signature` на **всех завершённых ходах ассистента в свёртке с `seq <= context_masked.seq`** (включая ходы между `masked_until_seq` и `context_masked.seq`, никогда не трогая текущий ход и ходы после события — строгий паритет `live == reopen`).
- **1-shot реактивный recovery на `HTTP 400` signature error** (страхует и `ContextMasked`, и смену модели `OnModelSwitch`): нормализовать сообщение ошибки (удалить обратные кавычки `` ` `` и привести к lowercase) и матчить строго Anthropic `invalid signature in thinking block` / `bound to a different conversation` и Gemini `invalid thought signature` / `corrupted thought signature` (**никогда** `missing thought_signature` / `expected thinking`); однократно очистить `reasoning` + `thought_signature` из всех исторических ходов (не текущего, без мутации JSONL и без расхода `stream_retries`) и повторить запрос.
- Ступень 2 (`ContextCompacted`) запускать, если контекст остался ≥ порога или нет безопасного среза; применить на этой границе (и на `rewind`) накопленные `AtCompaction`-правки конфига; добавить индекс уцелевших `artifact://` в хвост summary, `progress-guard` (`compaction.progress_guard_percent`, дефолт `80`) и `413 headroom-guard` (`compaction.http413_headroom_percent`, дефолт `10`).
- Ключи `AppConfig`: `compaction.shake_enabled`, `compaction.shake_min_tool_tokens`, `compaction.progress_guard_percent`, `compaction.http413_headroom_percent`.
- Тесты: паритет `fold_open_session == apply_history_event`, rewind за `ContextMasked`, защита `pin`-артефактов в LRU, порог минимальной экономии `10%`, очистка подписей на ходах между `masked_until_seq` и `context_masked.seq`, 1-shot recovery с обратными кавычками Anthropic + Gemini (и пропуск `missing`), `progress-guard`, `413 headroom-guard`, применение `AtCompaction` на сжатии.

### 3.4 `feat(tools): lexical BM25-lite passages ranker for one-shot web_fetch & preserve HTML headings`
- В `crates/aragent-android/src/eval_kernel/output.rs` (`html_to_markdown`): сохранять `<h1>`–`<h6>` как `# `..`###### ` (чтобы `#`-эвристика работала на реальных HTML-страницах).
- В `crates/aragent-engine/src/tools/web_fetch.rs` (`render_fetch_body`, ветка без `:raw`, `:N-M`, `:-N`; `WebFetchPort`/`internal_url.rs` не трогать): опциональный `query`, ~20-строчный чистый токенизатор в движке (не импортировать `aragent-android`), разбиение на пассажи (200–2000 симв.), BM25-lite с IDF по документу, fallback без `query` (близость `#`-заголовков + длина − плотность ссылок/бойлерплейта), вывод топ-N **в порядке документа** с исходными номерами строк (`render_numbered_ranges`) через `output_sink::bound_output` и записью выбранных диапазонов в `WebFetchDetails.notes`.
- Тесты: `html_to_markdown` сохраняет `#`-заголовки, `:N-M`/`:raw` обходят ранкер, порядок документа сохранён, query-less fallback отсеивает навбар/ссылки.

**Гейт Фазы 3:** полный зелёный CI (Rust + clippy + Kotlin/APK).

---

## ФАЗА 4 — Shadow Git чекпоинты и Единая система хуков + TTSR (2 коммита)

### 4.1 `feat(vcs): Shadow Git checkpoints outside user .git with racy-safe index cache, diff-scoped restore, mark-and-sweep GC & skipped_nested_repos`
- **`crates/pi-vcs/src/git/shadow.rs` (переиспользовать `gix` и `mutate.rs` примитивы, кроме `remove_checkpoint_extras` и `gix::init(worktree_root)`):**
  - хранилище `<app_data>/checkpoints/<workspace_hash>/` (`gitdir/` без `alternates`, `extensions.objectFormat=sha1`, `index.shadow`, `meta.json` с проверкой канонического пути — при коллизии отложить в `.stale-<ts>` и переинициализировать);
  - изолировать `GIT_*`; не переименовывать `.git`; проверять `symlink_metadata` на каталогах, пропускать `.git/` и вложенные `.git/` (возвращать `skipped_nested_repos: Vec<String>`);
  - **racy-safe stat-кэш `index.shadow` сразу в v1:** переиспользовать OID без чтения/хэширования файла при совпадении `(size, mtime_sec, mtime_nsec, mode)` и строгом `file_mtime < index_mtime` (защита от `racy git` и `chmod +x`) + нефатальный предохранитель (кап времени/числа файлов);
  - стек per-dir `.gitignore` + hard-исключения поверх `!`: `.git`, `.env`/`.env.*` (кроме `.example`/`.sample`), `.aragent-tmp/**`, внешние симлинки, файлы `> max_file_mb` (4 MiB), неотслеживаемые бинарники > 1 MiB (отслеживаемые ≤ `max_file_mb` включаются);
  - **diff-scoped restore:** захватываются `tracked ∪ non-ignored untracked` (за вычетом hard-исключений), поэтому до-чекпоинтовые untracked сохраняются, а изменения и новые файлы после чекпоинта откатываются в RAII safety-снимок (`rollback-<seq>-<ts>`) с автооткатом при сбое посреди restore; атомарный `<ref>.lock`;
  - `shadow_diff_preview` (unified diff, UTF-8 граница до 65536 Б + `truncated`);
  - `shadow_prune(keep_per_session)` + **pure-Rust mark-and-sweep** недостижимых loose-объектов внутри приватного shadow `gitdir` под `op_lock` (обход живых shadow refs → достижимые tree/blob OID → удаление недостижимых loose-файлов с grace-окном по `mtime`; без внешнего `git gc`, пользовательский `.git` не трогать никогда!).
- Интеграция в `GitPort`, `session_actor.rs`, `app_host.rs` (`session.rewind_preview` + видимое предупреждение о `skipped_nested_repos` в Rewind-диалоге), `AndroidGitPort::with_shadow_dir` (`filesDir` из `jni.rs`, общий `op_lock`), удаление refs при `session.delete`; ошибки чекпоинтов нефатальны (`write_tree` loop-guard не ломать).
- Ключи `AppConfig` (`[checkpoints]`): `max_file_mb`, `max_turns_per_session`, `excludes` (`AddOnly` в проекте).
- Тесты на tempdir: без `.git`, реальное репо (`.git` нетронут), вложенный `.git` + симлинк на него, `racy git` (правка в ту же мс) и `chmod +x` перехэшируются, неизменённый файл берёт OID из кэша, `.env` и до-чекпоинтовый untracked сохранены, новый файл после чекпоинта откачен в safety-снимок, `> max_file_mb`, `shadow_diff_preview`, `shadow_prune` + mark-and-sweep, RAII rollback.

### 4.2 `feat(hooks): unified agent + project hooks.json with full-file SHA-256 trust, visible untrusted warning, single-shot soft mode, PreCompact & kill-switch`
- **Движок (`hooks.rs`, 0 `std::fs`):**
  - `ObserverHook::on_pre_compact` (в `compaction.rs` внутри `CompactionGuard`, до `find_compaction_cut`), `stop_reason` в `on_turn_end`, `SessionResetter` fan-out в `reset_session`, `HookPipeline::set_enabled(bool)` (`AtomicBool`) + RPC `hooks.set_enabled { session_id, enabled }`;
  - одноразовый `soft`-режим (подсказка в хвост `tool_result`/сообщения, никогда `messages[0]`; двойное напоминание по нетронутому целевому файлу зафиксировано в доках/бэклоге, в v1 не реализовывать);
  - порядок: `agent` до `project` (`add_stream_rule` replace-by-name), `run_before_mutators` до `run_gates`; набор действий v1: `allow | deny | deny_glob | ask | inject | shell` (без `rewrite_args`).
- **Хост (`aragent-android` / `aragent-cli`):**
  - чтение `.aragent/hooks/hooks.json` через `Workspace` port и снэпшот на старте сессии (правка файла на лету не ломает текущий пайплайн и выставляет непостоянную UI-пометку `NextSession`);
  - **полное SHA-256 доверие к проектному `hooks.json`** (от `hooks.json` + байтов локальных скриптов) в отдельном `local_state` (никогда в `config.toml`), управляется `hooks.trust = "ask" | "all"` (`Forbid` в проекте). **Без доверия блокируется весь проектный `hooks.json` целиком (включая декларативные `inject`, даже в `Yolo`)**;
  - **никакого тихого пропуска:** при пропуске недоверенного или битого `hooks.json` всегда показывать видимое предупреждение/баннер в UI (с действием выдачи доверия) и в stderr CLI;
  - `shell`-действия строго через `Shell::exec` с таймаутом (5s, кап 30s) и `CancelSignal`; payload с редакцией секретов передавать через stdin (если адаптер поддерживает) либо временный `0600`-файл с удалением по завершении (**никогда** через argv); коды: `0` = allow (+ JSON stdout), `2` = block + `stderr`, прочие = non-blocking warn (если не `on_error = "block"`). Небольшой набор opt-in примеров (выключены по умолчанию).
- Ключи `AppConfig` (`[hooks]`): `enabled`, `trust` (`Forbid` в проекте), `soft_mode`, `shell_timeout_ms`.
- Тесты: декларативные события, `exit 2` vs `exit 1`, SHA-256 сброс доверия, блокировка **всего** недоверенного `hooks.json` (incl. `inject`) в `Yolo` + видимое предупреждение, `hooks.set_enabled = false`, `soft`-хвост без мутации `messages[0]`, re-arm на `compact`/rewind, live-правка `hooks.json` не ломает текущую сессию и даёт пометку `NextSession`, payload не в argv.

**Гейт Фазы 4:** полный зелёный CI (Rust + clippy + Kotlin/APK).

---

## ФАЗА 5 — Финальный релизный гейт `5.6` и `EmbeddingPort`

### 5.1 Релизный гейт `5.6`
1. E.3 Self-Hosting CLI на отдельной ветке (после восстановления квоты провайдера).
2. Финальный Device Smoke APK: Shadow Git rewind + `skipped_nested_repos`, `ContextMasked` + 400 recovery, retry UI, `AtCompaction`/`NextSession` непостоянные пометки, `ApplicationExitInfo` 14/17/18/LMK, суммарный PSS 3 процессов ≤ ~500 МБ.

> Продолжение после §5.1: [ATT-45 — Фазы 6–8](docs/status/att45-phases-6-8-2027-01-01.md)

### 5.2 `feat(memory,embeddings): EmbeddingPort + pure-Rust BLOB cosine/RRF + /v1/embeddings`
- **Без нативных `.so` `LiteRT-LM` внутри `libaragent.so`** (размер APK, изоляция сторонних нативных бинарников и аппаратные баги пресобранных NPU-моделей; при будущем подключении — только отдельный out-of-process сервис или loopback HTTP).
- В `aragent-engine/src/ports.rs`: `EmbedKind::{Document, Query}`, `EmbeddingInfo`, `EmbeddingPort`, `UnavailableEmbeddingPort` (0 новых зависимостей).
- В `aragent-android/src/memory_store.rs` (на готовой таблице `memory_embeddings`, 0 DDL, 0 `sqlite-vec`):
  - `put_embedding` (finite check + L2-нормализация + `f32::to_le_bytes`), `load_visible_embeddings` (кап 1024 строк / 8 MiB BLOB, сверх — откат к FTS5), RRF `k=60` поверх FTS5 в `DEFERRED`-транзакции;
  - query embed async до `run_blocking`; в `SqliteMemoryPort::retain()` **захватить возвращаемые IDs из `store.add()`** (сейчас отбрасываются) для best-effort эмбеддинга после коммита + bounded lazy backfill; при `Disabled` — побайтово текущий FTS5.
- В `aragent-android/src/embeddings.rs`: клиент `POST /v1/embeddings` (переиспользовать `validate_base_url`, `join_endpoint`, `router/tls.rs`, `read_bounded_body`, `wait_cancelled`), `Disabled` по умолчанию; облачный `openai_compat` требует `allow_remote = true`; `Loopback` без ключа покрывает локальные серверы (`Ollama`/`llama-server`/локальный OpenAI-compat). Вся секция `[embeddings]` (`backend`, `base_url`, `model`, `allow_remote`) — `Forbid` в проектном конфиге.

---

## БЭКЛОГ (только по явной команде владельца после Фазы 5)
- `aragent-mcp` (`[mcp]` + `[mcp_servers.<id>]`, клиентский фасад `mcp_search` + `mcp_call`, белый список `env_vars`, `Forbid` в проекте).
- Двойное напоминание по нетронутому целевому файлу для `soft`-хуков (`hooks.soft_double_remind`).
- `5.4 All files` sheet, `C6` in-file find в `FullViewSheet`, `memory.allow_from_external_content`, доп. грамматики `android-grammars`, UI-троттлинг 1000+ tok/s, расширение `EmbeddingPort` на `session_search`/URL-индекс, `aragent-host`/`aragent-daemon`/`aragent-ssh`/`aragent-codegraph`/`PR 4.7b`.
