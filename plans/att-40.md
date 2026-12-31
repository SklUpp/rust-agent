# ATT-40 — закрытие остатков и реализация Фаз 3–5 (консолидированный план-промпт)

База: [Plan.txt](../Plan.txt) — неизменённый текст владельца (§§0–6). Приоритет
по получению: ATT-30 → ATT-32 → ATT-33 → ATT-34 → ATT-35 → ATT-36 → ATT-37 →
ATT-38 → ATT-39 → **ATT-40** → ATT-41. При конфликтах с ATT-37 побеждает этот
план (более поздний): аудит бюджета схем ≥300 байт запаса, упрощённый BM25
(выборка по заголовкам/абзацам), payload хуков временным 0600-файлом.
Маркеры `[span_*]` источника сняты при записи.

Дельты к ATT-37 (канонический исполнительный вариант — этот файл; ATT-37 удалён
как дубль): Этап 0 ATT-40 включает стабилизационные P0 ATT-39 первым коммитом
(ATT-37 Этап 0 — только гейт Фазы 2 + точечное дозакрытие); §0 ATT-37
(процесс/границы/токен-инвариант/4 режима/стоп-лист) сюда не повторяется —
покрывается базой Plan.txt §0; вместо §0 добавлены инварианты бюджета схем
(§0.1), KV-чистоты фолда (§0.2), аддитивности протокола + watermark (§0.3)
и анти-оверхеда (§0.4); Фаза 3.2 ATT-37 (ApplyScope-подробно, ключи
`edit.model_overrides`/`hashline_*`, transient badges) в ATT-40 сведена к
Этапу 2 п.3 (выравнивание ApplyScope) + п.4 аудит бюджета ≥300 байт;
guard-ключи compaction ATT-37 §3.3 — в ATT-40 Этап 3 п.1 без ключей;
EventKind payload ATT-37 (masked_until_seq/токены/≥10% порог/ключи shake) в
ATT-40 упрощён до описания события; 400-recovery ATT-37 §3.3 в ATT-40
отсутствует; BM25 ATT-37 §3.4 (IDF, пассажи 200–2000, notes) в ATT-40 Этап 4
упрощён до выборки по заголовкам/абзацам + UI-факт query; Shadow Git ATT-37
§4.1 (shadow.rs, racy-кэш, mark-sweep) в ATT-40 Этап 5.1 облегчён до
op_lock/write_loose_ref + diff/restore; hooks payload: ATT-37 stdin-preferred,
ATT-40 — только 0600-файл; ATT-40 добавляет Этап 6.2 (UI perf-хвост из
ATT-39 P1/P2) и матрицу приёмки с Go-тестом :router и отчётом по байтам схем,
которых в ATT-37 нет. Бэклог един в обоих.

---

Ты работаешь в монорепозитории `aragent` (Rust-движок `aragent-engine`, `aragent-android`, `aragent-cli`, `pi-vcs`, `pi-shell` + Android/Compose UI `agent-app`, `core:chat-ui`, `core:ui`, `core:router-ui`).
Твоя задача — последовательно закрыть входной стабилизационный гейт и довести до готовности **Фазу 3 (3.1–3.4)**, **Фазу 4 (Shadow Git + Хуки)** и **Фазу 5 (EmbeddingPort + сквозная финализация)** с полной синхронизацией Android UI и тестами.

---

## 0. Границы реализации и жёсткие инварианты (нарушать запрещено)

1. **Бюджет схем тулов (`tools/mod.rs`):** тест `tool_definitions_stay_within_schema_budget_and_are_closed` требует `serialized.len() <= 13_600` байт (текущий факт `13_531`, запас 69 байт). Перед добавлением новых параметров (в т.ч. `web_fetch.query`) ужать формулировки описаний схем так, чтобы тест проходил с запасом.
2. **KV-кэш и чистота фолда:** `apply_history_event` (`ports/history.rs`) обязан оставаться чистой функцией без I/O; изменения контекста с `ApplyScope::AtCompaction` (включая `memory.enabled = false`) применяются только на границе compaction/rewind (`session_actor.rs::after_append` + `apply_rewind`), никогда посреди обычного хода.
3. **Обратная совместимость протокола:** все новые поля/события аддитивны (`#[serde(default)]` в Rust, nullable defaults в Kotlin). Любое новое журнальное событие (в т.ч. `ContextMasked`) обязано корректно учитываться в watermark-логике Android VM, не провоцируя ложных `durable_seq_gap` resync.
4. **Анти-оверхед:**
   * не придумывать ветку `malformed-function` в `turn_loop.rs` (её нет в движке);
   * не рефакторить god-классы UI, не мигрировать `ChatComposerCore` на `TextFieldState`, не чистить исторический `.github/detekt-baseline.xml` (но не добавлять туда новых записей);
   * не менять продуктовую семантику `ContextUsedPopup` (серия `Total` намеренно кумулятивная);
   * не тянуть новые Rust-крейты без проверки `Cargo.lock` и `deny.toml`.
5. **Обязательная проверка файлов вне аудиторских срезов до старта:**
   * `AndroidAgentRuntime.kt`: проверить источник `permissionMode()` после одноразовой миграции `clearPermissionMode()` (если читает `AgentPreferences` → возвращает `"yolo"` и перетирает `config.toml` на холодном старте — перевести на `config.get`);
   * `ChatTimelineComponents.kt`: проверить, используется ли ещё `UnifiedBlockCard` / `OutputBlockSlot` из `ChatToolCards.kt` в `ThinkingBlock`;
   * `ChatStateReducer.kt`: проверить `reconciledQueueAfterCancel` на гонку с 500ms-ретраем при старте нового хода;
   * `crates/pi-shell/tests/` (наличие теста `sleep 60 >&2 &`) и отсутствие `packages/coding-agent/` / `.graphtrail/`.

---

## Этап 0 (Prerequisite Gate) — Стабилизационные блокеры до Фазы 3

Если пункты ниже ещё не закрыты в ветке, выполнить их **первым коммитом** до старта Фазы 3:

* **Rust P0 (инварианты и безопасность):**
  * `output_sink.rs` + `artifacts.rs`: в `bound_output` ставить `pin: false` (оставить `pin: true` только под артефакты активного summary/`ContextMasked` из Фазы 3.3); в `FsArtifactStore` защитить от LRU-выселения артефакты всех открытых акторов на время их жизни, а не только на длительность `put_sync`.
  * `aragent-engine/src/policy.rs`: починить `glob_matches → segment_matches` (перебор длины совпадения для `*` и `?`); различать «ключ не задан» и явный пустой `protected_paths = []`; закрепить относительные паттерны в корне (`deny.toml` ≠ `sub/deny.toml`).
  * `config.rs`: при `permissions_failure.is_some()` падать в реальный fail-closed (`ReadOnly`/`Prompt`), а не в дефолтный `Yolo`; починить `default_deny_commands` для fork-bomb (`:(){ :|:& };:`) и `dd` с `of=` / `of=/dev/` в любой позиции аргументов.
  * `pi-vcs::delete_checkpoints`: выставлять `skipped_locked = true` при наличии `<ref>.lock`, не вызывать `remove_dir_all` из-под активного писателя.
  * `app_host.rs::open_session_with_bundle`: синхронизировать снятие `live_turn` с `close_active()`, чтобы прерванный ход не оставался `open` с крутящимися тулами; считать `system_tokens` по `context_append_system_prompt`.
  * `config_store.rs` + `aragent-cli/src/main.rs`: заменить построчный merge секций (ломает многострочные массивы и сброс `Some(None)` для `append_system_prompt`) на `toml_edit::DocumentMut` (если допустим политикой зависимостей) или state-machine парсер; перевести `write_atomic` на `atomic_write_sync`; починить CLI `config init|show`, убрать перезапись `config.toml` clap-дефолтами и уважать `--untrusted` / `discovery.skills = false`.
* **Android P0 (сборка, графика, потеря гейтов, зависание стриминга):**
  * `ChatStatusBar.kt`: сделать `onThinkingLevelChange` nullable в `ModelThinkingBlock`.
  * `ToolContainer.kt`: добавить недостающие импорты (`Icons.Outlined.Close`, `minimumInteractiveComponentSize`, `Modifier.clickable`) или вынести `ContextPopupHeader`/`ContextChartTabs`/`ContextChartAxis` в отдельный файл `ContextUsedPopupComponents.kt`.
  * `FileTypeIcons.kt` + `AragentIcons.kt`: в `addPixelPattern` принимать `'1'` (иначе 38/48 иконок пустые); исправить пути `Language`, `GitBranch`, `HelpOutline`, `WrapText`.
  * `AgentChatViewModel.kt` + `AskCoordinator.kt`: в `setForeground(true)` сверять и восстанавливать гейты через `probeSessionStatus` + `reconcileFromStatus`; починить обработку ошибок/таймаутов `ask.respond` в очереди из 2+ вопросов (generation per-`requestId`) и добавить `reconcileTimedOutApproval` в `stopApprovals()`; убрать зомби-`UiAsk(cancelled = true)` после `TurnFinished(Cancelled)`.
  * `RichContent.kt`: в `rememberMarkdownBlocks` заменить перезапускаемый `LaunchedEffect(text, syncBlocks)` на conflated-поток парсинга, чтобы стриминг длинного Markdown не замирал до конца ответа.
  * `ProcessDiagnostics.kt`: паузить ANR-watchdog в фоне и сбрасывать `lastMainPongMs` на resume (защита от ложных ANR после Android App Freezer); писать `exit-$timestamp-$pid.json` и парсить JSON через `kotlinx.serialization`.

---

## Этап 1 — Фаза 3.1: OMP Retry и восстановление после Overflow

1. **Разделение `attempt_emitted` (`turn_loop.rs`, `session_actor.rs`):**
   * Различать «эмитированы видимые токены / tool calls» и «эмитирован только `Reasoning` (thinking-only)».
   * Thinking-only попытка, оборвавшаяся сетевой/провайдерной ошибкой или `ContextOverflow`, **не должна** ветоить ретрай в `turn_loop.rs` и **не должна** блокировать `force_compact_history` в `session_actor.rs`.
   * При ретрае чисто сбрасывать буферы попытки (`begin_attempt` уже сбрасывает `DecodeSpan` — убедиться, что не утекают partial reasoning/tool-args дельты и UI корректно сбрасывает незафиксированный thinking-черновик).
2. **`Retry-After` fail-fast (`turn_loop.rs`):**
   * В `retry_sleep`: если серверный `Retry-After` превышает `retry_sleep_cap_secs`, немедленно завершать попытку с ошибкой (fail-fast) вместо клампа и бесполезного сна, пробрасывая `retry_after_ms` в `ApiError` (Android UI в `AgentChatScreen.kt` уже рендерит баннер обратного отсчёта по `rateLimitDeadlineMs`).
3. **Тесты Фазы 3.1:**
   * ретрай и `force_compact_history` срабатывают после thinking-only `ContextOverflow`;
   * при реальном `Text` / `ToolArguments` ретрай по-прежнему запрещён;
   * `Retry-After > retry_sleep_cap_secs` возвращает `Err` мгновенно с сохранённым `retry_after_ms`.

---

## Этап 2 — Фаза 3.2: Правки, подсказки, цикл хода и бюджет схем

1. **Цикл хода и сабагенты (`turn_loop.rs`, `app_host.rs`):**
   * Сбрасывать `state.empty_stops = 0` в `absorb_steers` (`turn_loop.rs`).
   * Добавить parent `max_steps` wrap-up: на достижении лимита шагов давать модели один финальный wrap-up шаг с отключёнными тулами для осмысленной сводки вместо резкого обрыва.
   * В `AppHostSpawner::spawn` (`app_host.rs`) убрать хардкод `thinking_level: None` для `Reviewer` (брать из конфига/наследовать от родителя с учётом профиля роли).
2. **Правки и валидация аргументов (`engine.rs`, `args.rs`, `mismatch.rs`, `policy.rs`):**
   * В `prepare_depth0_call` (`engine.rs`) добавить ранний гейт `EditHashline`; в `execute_hashline` заменить голый `Err` при prepare miss на структурированный mismatch-ответ с контекстными строками (переиспользовать `mismatch.rs`, без ломки `RosterLatch` по `(model, edit_mode, tools_disabled)` и присутствия `apply_patch` в ростере).
   * В `args.rs::ensure_only_keys` переиспользовать `config.rs::did_you_mean` (Levenshtein ≤ 2) для подсказки опечаток в именах параметров.
   * Реализовать `Policy::denial_hint` в `ToolPolicy` и `BashAwarePolicy` (точки вызова в `turn_loop.rs` и `tool_scheduler.rs` уже подключены).
3. **`output_sink.rs` и `AppConfig`:**
   * Добавить O(1) индексацию заголовков секций при spill-выводе в `output_sink.rs`.
   * В `BoundedText::finish` (`aragent-android/src/shell.rs`) ставить маркер обрезки между head и tail с явным переносом строки.
   * В `router/sse/framing.rs::parse_sse_data` принимать финальные SSE-фреймы, содержащие только `timings` / `eval_duration`.
   * Выровнять `ApplyScope` ключей `AppConfig`: прокинуть `tools.git_bin` в `WorkspaceManager::build_bundle`; сделать `web.search_fallback_ddg`, `web.fetch_allow_local`, `tools.git_bin`, `subagents.max_depth`, `subagents.max_concurrent` реально live-читаемыми либо перевести в `NextSession` в `config_meta.rs` (и синхронизировать `subagents.finish_timeout_secs`); сохранять `permissions.tool_overrides` и обновлять `live_config` в `AppHost::execute("policy.set")`.
4. **Запас бюджета схем (`tools/mod.rs`):**
   * Провести аудит строк описаний в `tools/mod.rs` и освободить ≥ 300 байт запаса под `web_fetch.query` (Фаза 3.4) без потери смысла, сохранив прохождение `tool_definitions_stay_within_schema_budget_and_are_closed`.
5. **Тесты Фазы 3.2:** `empty_stops` + steer, parent wrap-up, `Reviewer` thinking, `EditHashline` early gate + mismatch body, `did_you_mean` в `ensure_only_keys`, `Policy::denial_hint`, `schema_budget <= 13_600`.

---

## Этап 3 — Фаза 3.3: `ContextMasked` и Compaction Guards

1. **Защиты в `compaction.rs`:**
   * Прокинуть `compaction.max_output_tokens` в `ModelRequest.max_output_tokens` (убрать хардкод `COMPACTION_MAX_OUTPUT_TOKENS = 4096`).
   * Добавить `progress-guard`: если compaction не уменьшил размер истории на минимальный порог, фиксировать это и не входить в бесконечный цикл повторных сжатий.
   * Добавить `413 headroom-guard`: при `ContextOverflow`/HTTP 413 гарантировать достаточный запас под ответ суммаризатора и системный промпт.
2. **Событие `ContextMasked` (`domain.rs`, `ports/history.rs`, `session_actor.rs`, `artifacts.rs`):**
   * Ввести журнальное событие `ContextMasked` (маскирование старых крупных выводов тулов в истории до компактной заглушки со ссылкой на `ArtifactId`).
   * При создании/ссылке артефакта из `ContextMasked` или активного summary выставлять ему `pin: true` в `FsArtifactStore`; при замене/rewind/удалении сессии снимать pin.
   * Реализовать фолд `ContextMasked` строго внутри чистого `apply_history_event` (`ports/history.rs`) без I/O.
   * Применять `AtCompaction`-изменения конфига (включая `memory.enabled = false`) на границе `session_actor.rs::after_append` + `apply_rewind`.
3. **Синхронизация Android UI (`AgentChatViewModel.kt`, `ProtocolEventDecoder.kt`):**
   * Обновить `acceptDurableEvent` и `durableSeqGap` так, чтобы промежуточные журнальные события (`session.compacted`, `session.renamed`, `ttsr_injection`, `context.masked`) не провоцировали ложные `session.open` resync (либо вести единый `lastJournalSeq` по всем журнальным событиям, либо не считать пропуск между 5 подмножествами за потерю).
   * Проверить, что `TimelineProjector.mapTimelineItems` и live-декодер безопасно игнорируют/отражают `ContextMasked` без сбоя парсинга.
4. **Тесты Фазы 3.3:** `progress-guard`, `413 headroom-guard`, чистый фолд `ContextMasked` + реплей после `session.open`, `pin: true` на маскированных артефактах + `evict_inactive_bytes` на обычных, `memory.enabled = false` не ломает KV-кэш до границы compaction, Kotlin-тест на отсутствие ложного `durable_seq_gap`.

---

## Этап 4 — Фаза 3.4: `web_fetch` (Markdown-заголовки + `query`)

1. **Фикс `fallback_html_to_markdown` (`eval_kernel/output.rs`):**
   * Конвертировать `<h1>`–`<h6>` в `#`–`######` с сохранением структуры разделов (до этого заголовки сдирались в плоский текст).
2. **Параметр `query` в `web_fetch` (`tools/mod.rs`, `web_fetch` handler):**
   * Добавить опциональное поле `query: Option<String>` в схему `web_fetch` (проверить `schema_budget <= 13_600`).
   * Реализовать выборку релевантных секций по Markdown-заголовкам / абзацам при заданном `query`, с детерминированным fallback на усечённый документ без `query`, если совпадений нет.
3. **Android UI (`ToolPresentation.kt`):**
   * Оставить `url` первичным таргетом в `headerPartsPresentation("web_fetch")`, а при наличии `query` добавить его компактным фактом в `factsPresentation` (не подменяя URL).
4. **Тесты Фазы 3.4:** сохранение `h1`–`h6` в `fallback_html_to_markdown`, фильтрация по `query`, query-less fallback, schema budget test.

---

## Этап 5 — Фаза 4: Shadow Git и система хуков

### 5.1 Shadow Git / Checkpoints (`git.rs`, `pi-vcs`, `AgentChatScreen.kt`)
1. Использовать существующие `op_lock` и `release_gix_after_op` в `AndroidGitPort` (`git.rs`) и атомарный `write_loose_ref` с `<ref>.lock` в `pi-vcs`.
2. Убедиться, что создание чекпоинтов не трогает пользовательский `.git/index` / `HEAD` / working tree (изолированный shadow git dir / refs namespace), корректно чистится в `dispose_session` при `session.delete`, и использует `tools.git_bin` из конфига в `WorkspaceManager::build_bundle`.
3. Подключить реальный diff в `session.rewind_preview` и восстановление файлов в `session.rewind` (`Both` / `FilesOnly`).
4. В Android UI (`AgentChatScreen.kt`): блокировать кнопку подтверждения Rewind для `Both`/`FilesOnly` при `rewindPreviewFailed`, не перезапрашивать `rewindPreview` при переключении `Both ↔ FilesOnly`.

### 5.2 Хуки (`hooks.rs`, `session_actor.rs`, `ports.rs`)
1. Расширить существующий `hooks.rs` (уже реализованы L0–L3 и `TurnEndEvent.reason`):
   * добавить `on_pre_compact` (вызывается перед compaction, может вернуть дополнительные инструкции/отмену по контракту);
   * добавить `set_enabled` (живое включение/вы1ключение без пересборки реестра) и `SessionResetter` (сброс per-session состояния хуков при `session.open` / `rewind` / `delete`).
2. **Безопасная передача payload в shell-хуки:**
   * `Shell::exec` (`ports.rs`) не принимает stdin; передавать JSON-payload во временный файл с правами `0600` (путь через env-переменную `ARAGENT_HOOK_PAYLOAD_FILE`, гарантированная очистка через RAII-guard) — **никогда** через argv.
   * Ограничить таймаут выполнения и размер stdout/stderr каждого хука; ошибки non-blocking хуков логировать, не роняя ход.
3. **Тесты Фазы 4:** shadow checkpoint create/preview/restore без мутации пользовательского `.git`, конкурентный `delete_checkpoints` при активном `.lock`, `on_pre_compact`, `set_enabled`, `SessionResetter`, `0600` temp-файл payload + уборка после выполнения/ошибки.

---

## Этап 6 — Фаза 5: `EmbeddingPort`, лимиты памяти и сквозная финализация

### 6.1 Память и `EmbeddingPort` (`memory_store.rs`, `ports.rs`)
1. **Захват ID и прокидка лимитов конфига:**
   * В `SqliteMemoryPort::retain()` захватывать `MemoryRecord.id` из `store.add()` (сейчас отбрасывается).
   * Передать `memory.recall_limit` (до 50) в `MemoryPort::recall` и `context.memory_index_bytes` (до 64 KiB) в `SqliteMemoryPort::index` (убрать захардкоженные `20` и `4096`).
2. **Реализация `EmbeddingPort`:**
   * Использовать уже существующую таблицу `memory_embeddings` DDL и логику инвалидации в `memory_store.rs`.
   * Добавить trait `EmbeddingPort` с bounded timeout; вычислять эмбеддинг **вне** SQLite write-транзакции и сохранять по `MemoryRecord.id`.
   * В `recall`: гибридное ранжирование (FTS + cosine similarity по `memory_embeddings`) с обязательным graceful fallback на чистый FTS, если `EmbeddingPort` отключён/недоступен/вернул ошибку.
   * Сохранить `DEFERRED`-транзакцию чтения в `recall` (без `UPDATE access_count`), `auto_vacuum = INCREMENTAL` и `wal_checkpoint(TRUNCATE)` на `Drop`.

### 6.2 Сквозная финализация производительности и UX (Android UI)
Закрыть оставшиеся P1/P2 узкие места, чтобы UI выдерживал длинные сессии Фаз 3–5 без фризов:
* `AgentChatViewModel.kt`: разделить ownership `sessionBusy` (исключить досрочный сброс из вложенного `resyncSessionFromPoll` / `renameSession`); в `selectModel()` сбрасывать несовместимый `customThinkingLevel = null` вместо записи `"high"`; удалять staged-файлы при `deleteSession` и отказе стейджинга (не трогая файлы в `draftStore`).
* `TimelineProjector.kt`: заменить O(N²) `entries = entries + ...` на `ArrayList` в `mapTimelineItems`; суммировать `generationMs` в `mergeThinkingMessages`.
* `ChatToolCards.kt` + `TurnDigest.kt` + `ToolMetaPills.kt` + `ToolContainer.kt`: удалить мёртвый `collapsedOutputOverflow`; убрать повторный синхронный `summarizeTurnDigestWithPresentations(listOf(tool))` в `DigestToolRow` (вернуть 64 KiB async-порог); добавить `tool.durationMs` и `tool.truncated` в ключи `remember` `syncPresentation`; добавить лимит строк с переходом в `FullViewSheet` для развёрнутых `read`/`write`/`DiffLinesView`; перенести `scrollCanShowBottomFade` выше раннего выхода по альфе скроллбара; заменить `BlendMode.DstOut` в `errorRightFade` на `SrcOver`-градиент `Transparent → container`; не показывать `"0"` на ошибке с `exitCode == 0` и не считать `"No files found matching pattern"` за 1 файл.
* `AgentChatScreen.kt` + `AgentSheets.kt` + `AgentSidebar.kt` + `ChatComposerCore.kt` + `ChatStatusBar.kt`: кэшировать `latestTodoItems` по последнему `todo`-тулу и `packageManager.loadLabel` в `remember`; убрать `updateInput(text)` перед `sendMessage` (передавать `text` напрямую); заменить `height(IntrinsicSize.Max)` в 5 баннерах на `matchParentSize()`; чинить галочку `✓` и свайп-закрытие в `AskCard`/`AskSheet`; добавить `verticalScroll` и закрытие шторки при тапе по текущей сессии в `AgentSidebar`; убрать мутацию `fieldValue` внутри `SideEffect` в `ChatComposerCore` и перевести `ChatStatusBar` / `ChatComposerCore` на общий `rememberReduceMotion()`.
* `FullViewSheet.kt` + `SyntaxHighlighter.kt` + `RichContent.kt` + `RouterLogSanitizer.kt`: убрать `IntrinsicSize.Min` в `FullViewLineRow` и сортировку всех строк в `rememberFullViewNowrapWidth`; считать UTF-8 длину без `toByteArray` и защитить `SyntaxTokenCache` от коллизий `hashCode()`; клиппировать ячейки таблицы и убрать перекрытие заголовка кнопкой разворота в `RichContent.kt`; выровнять `SessionInfoSheet::TimelineCounts` с `TurnDigest`; расширить `RouterLogSanitizer` на `Basic` и `data:` с пробелами в кавычках.

---

## Матрица приёмки (запускать после каждого этапа)

1. **Rust:** `cargo test --workspace` (включая `tool_definitions_stay_within_schema_budget_and_are_closed`, `aragent-cli`, `pi-vcs`, `pi-shell`).
2. **Go `:router`:** `go test ./internal/androidenv/ -count=1` (проверить, что не сломаны правки `0002-android-runtime.patch`).
3. **Android:** `./gradlew :agent-app:assembleDebug :agent-app:testDebugUnitTest :core:chat-ui:testDebugUnitTest :core:ui:testDebugUnitTest :core:router-ui:testDebugUnitTest detekt` — 0 новых записей в `.github/detekt-baseline.xml`.
4. **Отчётность по каждому этапу:** перед переходом к следующему этапу кратко фиксировать: (а) какие файлы изменены, (б) какие тесты добавлены и прошли, (в) текущий размер сериализованных схем в `tools/mod.rs` (байт / `13_600`), (г) какие допущения или блокеры всплыли в файлах вне исходного среза.
