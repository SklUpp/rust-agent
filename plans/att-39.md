# ATT-39 — стабилизационный проход перед Фазой 3

База: [Plan.txt](../Plan.txt) — неизменённый текст владельца (§§0–6). Приоритет
по получению: ATT-30 → ATT-32 → ATT-33 → ATT-34 → ATT-35 → ATT-36 → ATT-37 →
ATT-38 → **ATT-39**.

---

Результаты двойной перепроверки аудита (отсев оверхеда, гипотез и новые находки)
Перед сборкой итогового плана каждый пункт из частей 1–2 перепроверен по исходникам и актуальной документации Android/Compose/Rust:
 * Снято как ложная тревога / оверхед:
   * LazyListState.canScrollForward / canScrollBackward в AgentChatScreen.kt: начиная с Compose Foundation 1.4+, оба свойства хранятся во внутренних mutableStateOf(false) и меняются в applyMeasureResult только на пересечении границы списка — оборачивание их в derivedStateOf избыточно (достаточно при желании вынести скролл-скримы в отдельные мелкие composable-функции).
   * График Total в ContextUsedPopup.kt: KDoc явно фиксирует, что Total — кумулятивная сумма Added по ходам, а не текущий размер окна после compaction; менять это без продуктового решения нельзя.
   * Полная миграция BasicTextField на TextFieldState и разбор ~700 записей .github/detekt-baseline.xml / god-классов — отброшено как опасный оверхед перед Фазой 3.
 * Переведено из «подтверждённых багов» в «допроверить в файлах вне среза»:
   * перезапись permissions.mode в yolo на холодном старте (нужно проверить AndroidAgentRuntime.kt, которого не было в срезах);
   * удаление UnifiedBlockCard / OutputBlockSlot (нужно проверить ChatTimelineComponents.kt / ThinkingBlock, которого не было в срезах);
   * наличие теста sleep 60 >&2 & (crates/pi-shell/tests/) и удаление packages/coding-agent/ / .graphtrail/;
   * поведение reconciledQueueAfterCancel (ChatStateReducer.kt) при гонке 500ms-ретрая с новым ходом.
 * Подтверждено в сети и уточнено для реализации:
   * Android App Freezer + watchdog (ProcessDiagnostics.kt): Android замораживает cached-процессы через cgroup v2 через ~10 с после ухода в фон; после разморозки SystemClock.elapsedRealtime() скачет вперёд, что гарантированно даёт ложный ANR-дамп.
   * BlendMode.DstOut (ToolMetaPills.kt): в Compose требует .graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen), но для error-пилюли на сплошном фоне errorContainer дешевле и без offscreen-буфера нарисовать обычный SrcOver-градиент Transparent → container.
   * toml_edit (config_store.rs): стандартный формат-сохраняющий редактор TOML в Rust (toml_edit, MIT/Apache-2.0, сохраняет комментарии, пробелы и порядок ключей) — предпочтительнее починки построчного парсера, если крейт уже в Cargo.lock или допустим политикой зависимостей.
   * BasicTextField + SideEffect (ChatComposerCore.kt): мутация fieldValue внутри SideEffect даёт 1-кадровый рассинхрон и лишнюю рекомпозицию; вычислять синхронизированный TextFieldValue нужно в теле композиции.
 * Дополнительные недоработки, найденные при повторном чтении среза:
   * в AgentChatScreen.kt диалог Rewind при переключении Both ↔ FilesOnly заново шлёт session.rewind_preview (из-за ключа rewindMode в LaunchedEffect), хотя превью уже загружено;
   * в ChatToolCards.kt список ключей remember(...) для syncPresentation пропускает tool.durationMs и tool.truncated, из-за чего factsLines могут устареть при обновлении длительности;
   * при очистке staged-вложений в AgentChatViewModel.kt нельзя удалять файлы на переключении сессий (они ещё хранятся в draftStore) — удалять только при deleteSession, ручном удалении и отказе стейджинга.
Итоговый план-промпт (для передачи в работу / второму проектировщику)
> Задача: провести стабилизационный проход перед Фазой 3 по Rust-движку (aragent-engine, aragent-android, aragent-cli, pi-vcs) и Android UI (agent-app, core:chat-ui, core:ui, core:router-ui), устранив блокеры сборки, дыры безопасности, гонки состояния и главные узкие места на Main thread, не нарушив стыки Фаз 3–5.
> 
1. Границы реализации (Scope & Anti-Overhead)
 * Делаем: только подтверждённые баги, ошибки компиляции, гонки, утечки/зависания и точечные оптимизации Main thread с измеримым эффектом.
 * НЕ делаем в этом проходе:
   * не рефакторим god-классы (AgentChatViewModel, AgentChatScreen, ToolPresentation, AgentSheets) и не чистим старые записи .github/detekt-baseline.xml (но не добавляем новых нарушений);
   * не мигрируем ChatComposerCore на TextFieldState;
   * не меняем продуктовую семантику ContextUsedPopup (серия Total намеренно кумулятивная) и не вводим новых UI-фич;
   * не меняем wire-протокол без обратной совместимости и не трогаем логику Фаз 3–5, кроме зачистки прямых блокеров.
2. Блок 0 — Обязательная проверка на месте до правок (файлы вне среза)
 * AndroidAgentRuntime.kt: проверить, откуда permissionMode() читает режим после одноразовой миграции clearPermissionMode(). Если читает AgentPreferences (возвращающий "yolo" после очистки ключа), а AgentChatViewModel.restorePermissionAndThinkingPreferences() пушит его в движок — перевести чтение на config.get (permissions.mode), иначе config.toml сбрасывается в yolo на каждом запуске.
 * ChatTimelineComponents.kt: проверить, используется ли UnifiedBlockCard / OutputBlockSlot из ChatToolCards.kt в ThinkingBlock. Удалять только неиспользуемые ветки (showInputFull, diffGapExpanded / DIFF_GAP_EXPAND_STEP).
 * ChatStateReducer.kt: проверить reconciledQueueAfterCancel(state, serverQueue) на безопасность при старте нового хода во время 500ms-задержки в reconcileQueuedPromptsAfterCancel().
 * Репозиторий: убедиться, что тест sleep 60 >&2 & есть в crates/pi-shell/tests/, packages/coding-agent/ и .graphtrail/ удалены, и проверить наличие toml_edit в Cargo.lock / deny.toml.
3. Блок P0 — Блокеры сборки, безопасности и сломанных инвариантов
Android / Kotlin
 * Починить сборку ChatStatusBar.kt и ToolContainer.kt:
   * в ModelThinkingBlock сменить тип параметра onThinkingLevelChange на nullable ((String) -> Unit)?;
   * в ToolContainer.kt добавить недостающие импорты (Icons.Outlined.Close, minimumInteractiveComponentSize, Modifier.clickable) либо вернуть ContextPopupHeader/ContextChartTabs/ContextChartAxis в ContextUsedPopup.kt (или отдельный файл ContextUsedPopupComponents.kt в core:chat-ui).
 * Починить рендер иконок FileTypeIcons.kt и AragentIcons.kt:
   * в FileTypeIcons.kt::addPixelPattern принимать '1' наравне с '#' (или перевести PIXEL_FONT на #/.), иначе 38 из 48 файловых иконок рисуются пустыми цветными прямоугольниками;
   * исправить геометрию путей в AragentIcons.Outlined: Language, GitBranch, HelpOutline, WrapText (проверить в 24×24 viewport).
 * Починить потерю гейтов Approval/Ask при уходе в фон и открытии пикера (AgentChatViewModel.kt):
   * setForeground(false) не должен безвозвратно стирать ожидающие гейты без восстановления; при setForeground(true) (когда connected && sessionId != null) выполнять probeSessionStatus + askCoordinator.reconcileFromStatus(...) (включая RESYNC, если ход завершился в фоне);
   * не вызывать askCoordinator.invalidateAsk() на простом сворачивании, если ответ уже в полёте, либо гарантированно сверять его через session.status при возврате.
 * Починить потерю ошибки ask.respond в очереди и зомби-UiAsk(cancelled = true):
   * в AskCoordinator.kt::respondAsk при наличии nextHead не отбрасывать ошибку/таймаут ответа на предыдущий requestId из-за преждевременного askGeneration++ — отслеживать поколение per-requestId (или через RespondAttemptTracker), и добавить reconcileTimedOutApproval при таймауте в stopApprovals();
   * в AgentChatViewModel.kt (TurnFinished(Cancelled)) не держать UiAsk(cancelled = true) вечно в state.ask — закрытый/отменённый ask не должен вечно блокировать canResyncOverflowNow, держать ChatStatusKind.Paused, поллинг 120ms и открывать AskSheet с двумя задизейбленными кнопками.
 * Починить зависание стриминга длинного Markdown (RichContent.kt):
   * в rememberMarkdownBlocks заменить перезапускаемый LaunchedEffect(text, syncBlocks) на conflated-пайплайн (LaunchedEffect(Unit) + snapshotFlow { latestText.value }.conflate() или сериализованный цикл), чтобы новые токены не отменяли фоновый парсинг бесконечно до конца ответа.
Rust
 * Починить LRU в FsArtifactStore (output_sink.rs + artifacts.rs):
   * в bound_output выставлять pin: false (оставить pin: true только для артефактов, на которые ссылается активное summary/ContextMasked в Фазе 3.3);
   * защитить от выселения артефакты всех открытых акторов (lease/active-session set на время жизни актора, а не только на длительность put_sync).
 * Починить безопасность policy.rs и config.rs:
   * aragent-engine/src/policy.rs: переписать segment_matches в glob_matches с корректным перебором длины совпадения для * (и ?); различать «ключ не задан» и явный пустой protected_paths = []; закрепить относительные паттерны (deny.toml только в корне, **/deny.toml рекурсивно);
   * config.rs: при permissions_failure.is_some() падать в настоящий fail-closed (PermissionMode::ReadOnly или Prompt по спецификации, но ни в коем случае не Yolo);
   * default_deny_commands: исправить токенизацию/паттерн fork-bomb (:(){ как единый токен или подстрочный/структурный матчер) и dd с of=/dev/ / of= в любой позиции аргументов.
 * Починить целостность pi-vcs и session.open:
   * в pi-vcs::delete_checkpoints выставлять skipped_locked = true при встрече <ref>.lock, не вызывать remove_dir_all из-под активного писателя;
   * в app_host.rs::open_session_with_bundle синхронизировать снятие live_turn с close_active(), чтобы прерванный ход не оставался в снапшоте в статусе open с крутящимися тулами.
4. Блок P1 — Конфигурация AppConfig, CLI и гонки состояния
Rust
 * Заменить хрупкий построчный merge в config_store.rs:
   * перейти на toml_edit::DocumentMut (если допустимо зависимостями) либо переписать merge_section_block с отслеживанием многострочных массивов/строк;
   * починить явный сброс Some(None) и парсинг "" для context.append_system_prompt;
   * перевести write_atomic на существующий atomic_write_sync (уникальное временное имя + sync_dir).
 * Допровести ключи AppConfig и синхронизировать ApplyScope:
   * прокинуть tools.git_bin в WorkspaceManager::build_bundle;
   * либо сделать web.search_fallback_ddg, web.fetch_allow_local, tools.git_bin, subagents.max_depth, subagents.max_concurrent реально live-читаемыми (через Arc/live_app_config()), либо честно пометить их NextSession в config_meta.rs (и выровнять subagents.finish_timeout_secs);
   * прокинуть compaction.max_output_tokens в ModelRequest.max_output_tokens (убрать хардкод 4096);
   * прокинуть memory.recall_limit в MemoryPort::recall и context.memory_index_bytes в SqliteMemoryPort::index (убрать жёсткие капы 20 и 4096);
   * при memory.enabled = false не чистить latched.set.dynamic посреди сессии (применять на границе compaction, не сбрасывая KV-кэш);
   * в AppHost::execute("policy.set") сохранять permissions.tool_overrides и обновлять AppHost.live_config;
   * удалить/унифицировать остаточные preset_patch + ARAGENT_PRESET с неверной provenance Global.
 * Починить CLI (aragent-cli/src/main.rs):
   * перевести config init|show на нормальную clap-подкоманду (убрать чтение из --thinking и блокировку при --config);
   * сделать CLI-флаги Option<...> поверх config.toml (не перетирать конфиг дефолтами max_steps = 100 и mode = "yolo"), подключить или удалить --preset, уважать --untrusted и discovery.skills = false перед scan_skills; передавать лимит 4 в WorkspaceManager.
 * Мелкие дефекты Rust: реализовать Policy::denial_hint в ToolPolicy/BashAwarePolicy; в BoundedText::finish ставить маркер обрезки между head и tail с переносом строки; в router/sse/framing.rs::parse_sse_data принимать финальные фреймы с timings/eval_duration; в open_session_with_bundle считать system_tokens по context_append_system_prompt.
Android / Kotlin
 * Убрать гонки в AgentChatViewModel.kt:
   * разделить ownership sessionBusy (счётчик или выделенный флаг/мьютекс), чтобы вложенный resyncSessionFromPoll или renameSession не сбрасывали чужую блокировку досрочно;
   * в acceptDurableEvent не триггерить ложный durable_seq_gap на пропусках от не-водяных журнальных событий (ttsr_injection, session.renamed, session.compacted, будущий ContextMasked) — либо проверять реальную потерю по bridge.overflow/monotonic gap, либо расширить watermark на все журнальные seq;
   * в selectModel() не записывать встроенный "high" в customThinkingLevel при несовпадении кастомного уровня — сбрасывать customThinkingLevel = null и ставить thinkingLevel = "high";
   * в TimelineProjector.kt::mergeThinkingMessages суммировать generationMs;
   * удалять staged-файлы при deleteSession, ошибке превышения лимита в stagePendingAttachment и ручном удалении (не трогая файлы активных черновиков в draftStore).
 * Починить телеметрию и ANR-watchdog (ProcessDiagnostics.kt):
   * останавливать/паузить watchdog при уходе в фон и сбрасывать lastMainPongMs при возврате на передний план (защита от ложных ANR после Android App Freezer);
   * включить pid в имя exit-$timestamp-$pid.json, заменить extractJsonLong/extractJsonString на нормальный Json.parseToJsonElement (kotlinx.serialization уже подключён в файле), убрать target.delete() перед renameTo.
5. Блок P2 — Производительность на Main thread и UX-дефекты
Производительность
 * TimelineProjector.kt: заменить entries = entries + ... на ArrayList в mapTimelineItems (убрать O(N²) копирование на открытии сессии).
 * ChatToolCards.kt + TurnDigest.kt + ToolMetaPills.kt:
   * удалить мёртвый расчёт collapsedOutputOverflow (headerMeasurer.measure) в ToolExecutionCard (результат игнорируется при expanded == false);
   * в DigestToolRow убрать повторный синхронный summarizeTurnDigestWithPresentations(listOf(tool)) на Main thread, чтобы заработал 64 KiB async-порог в ToolExecutionCard;
   * передавать уже распарсенные args/detailsRoot (или предвычисленные поля) в toolMetaPills, убрать некешированный Json.parseToJsonElement в childSessionId()/taskRoleLabel() и добавить tool.durationMs + tool.truncated в ключи remember syncPresentation;
   * добавить ограничение строк / пагинацию (аналог TOOL_INLINE_LINE_CAP + кнопка в FullViewSheet) в развёрнутых read, write и DiffLinesView, чтобы 1000+ строк не фризили Main thread.
 * AgentChatScreen.kt: кэшировать latestTodoItems по последнему todo-элементу (id, detailsJson, output), а не по всему state.timeline; обернуть packageManager.loadLabel в remember(context); убрать аллокацию .map { it.size } в snapshotFlow.
 * FullViewSheet.kt + SyntaxHighlighter.kt:
   * в FullViewLineRow убрать Modifier.height(IntrinsicSize.Min) (рисовать 1dp разделитель через drawBehind на Row); в rememberFullViewNowrapWidth заменить distinct().sortedByDescending на один линейный проход за top-3 (с учётом \t);
   * в SyntaxHighlighter.kt убрать toByteArray(UTF_8) с Main thread (подсчёт UTF-8 длины в цикле без аллокации) и включить проверку равенства строки (или SHA/strong check) в SyntaxTokenCache, чтобы исключить 32-битные коллизии hashCode().
Визуальные и UX-дефекты
 * ToolContainer.kt: перенести отрисовку scrollCanShowBottomFade в ToolScrollableContent перед ранним выходом if (alpha <= 0f) return@drawWithContent, чтобы нижний градиент оставался виден в покое.
 * ToolMetaPills.kt: заменить BlendMode.DstOut в errorRightFade на SrcOver-градиент Color.Transparent → container (убирает чёрную дыру без offscreen-слоя); не показывать "0" на ошибке с exitCode == 0; исключить "No files found matching pattern" из подсчёта glob/find.
 * AgentSheets.kt (AskCard): проверять галочку ✓ на табах через isAskQuestionAnswered; при свайпе вниз внутри AskSheet вызывать onDismiss (переход в FoldedAskRow) вместо CollapsedPromptStrip внутри модального шита; не перезаписывать questionOffsets, если значение y не изменилось.
 * AgentChatScreen.kt:
   * в Rewind-диалоге блокировать подтверждение для Both/FilesOnly при rewindPreviewFailed и не перезапрашивать rewindPreview при переключении Both ↔ FilesOnly;
   * в AgentSidebar при клике по текущей сессии просто закрывать шторку (не вызывать viewModel.openSession), и добавить verticalScroll на колонку меню в AgentSidebar.kt;
   * в onSend не дёргать viewModel.updateInput(text) (запускает лишний refreshFileSuggestions), а передавать text напрямую в sendMessage(text);
   * в 5 баннерах заменить Modifier.height(IntrinsicSize.Max) на matchParentSize() (как уже сделано в PromptCardShell).
 * ChatComposerCore.kt & ChatStatusBar.kt: убрать мутацию fieldValue внутри SideEffect (вычислять синхронизированное значение в композиции); использовать единый rememberReduceMotion() в ChatStatusBar.kt (Working pulse) и ChatComposerCore.kt.
 * Полировка (RichContent.kt, TurnDigest.kt, SessionInfoSheet, RouterLogSanitizer.kt):
   * RichContent.kt: клиппировать ячейки таблицы и вынести кнопку разворота из зоны перекрытия заголовка;
   * TurnDigestHeaderRow: повысить контраст жёлтого warning-бейджа и убрать вложенный MaterialTheme (передать tint параметром в ChevronGlyph);
   * SessionInfoSheet: выровнять TimelineCounts.failedTools с TurnDigest (detailsFailed, !isDenied());
   * RouterLogSanitizer.kt: расширить BEARER_PATTERN на Basic и не обрывать SENSITIVE_SCHEME_PATTERN на пробелах внутри кавычек.
6. Инварианты и стыки для Фаз 3–5 (не сломать при правках)
 * Бюджет схем тулов (tools/mod.rs): tool_definitions_stay_within_schema_budget_and_are_closed имеет запас 69 байт (13_531 / 13_600) — не раздувать описания схем в этом проходе и заранее заложить компактность под web_fetch.query (Фаза 3.4).
 * OMP Retry (3.1): attempt_emitted в turn_loop.rs сейчас ветоит и ретрай, и force_compact_history после thinking-only; в turn_loop.rs нет ветки malformed-function — не плодить обходных путей.
 * Compaction / Web / Хуки / Embeddings (3.3–5.2): сохранять чистоту apply_history_event (без I/O) и границу AtCompaction в session_actor.rs::after_append + apply_rewind; учитывать, что fallback_html_to_markdown пока теряет # заголовков, Shell::exec не принимает stdin, а SqliteMemoryPort::retain отбрасывает id записи.
7. Критерии приёмки (Verification Gate)
 * Rust: cargo test --workspace зелёный + новые unit-тесты на: (1) выселение в FsArtifactStore при pin: false и защиту открытого актора; (2) glob_matches для *.yml/.env.*/пустого []/корневого deny.toml; (3) fail-closed [permissions] при битом TOML; (4) default_deny_commands на :(){ :|:& };: и dd if=/dev/zero of=/dev/sda; (5) многострочный массив и сброс append_system_prompt в config_store; (6) pi-vcs::delete_checkpoints при наличии только .lock; (7) CLI config show/init и приоритет флагов над config.toml.
 * Android: ./gradlew :agent-app:assembleDebug :agent-app:testDebugUnitTest :core:chat-ui:testDebugUnitTest :core:router-ui:testDebugUnitTest detekt зелёные без новых записей в detekt-baseline.xml + unit-тесты на: (1) непустой path у монограммных иконок FileTypeIcons; (2) восстановление гейтов в setForeground(true) и очередь из 2 ask при ошибке первого; (3) отсутствие зомби-UiAsk(cancelled=true) в canResyncOverflowNow/chatStatusKindFor; (4) отсутствие anr-*-ui.txt после паузы/разморозки фона; (5) Rewind-блокировку при rewindPreviewFailed и отсутствие повторного RPC при смене Both ↔ FilesOnly.
