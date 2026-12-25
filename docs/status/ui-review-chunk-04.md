---
title: "Ревью android/agent-app + android/core/ui — кусок 04"
kind: status
status: active
date: 2026-12-25
updated: 2026-12-25
domain: android
---

# Ревью android/agent-app + android/core/ui — Кусок 04 (сквозной реестр ревью)

> Сохранено 2026-12-25 по указанию пользователя («запиши еще»). Присланный
> срез Kotlin слегка отстаёт от последних записей §14 за 2026-12-25
> (RouterConfig.kt ещё не слит, нет askGeneration в AskCoordinator и
> ACTION_STOP в AgentService), поэтому аудит дан по фактическому коду
> присланного среза; реализация находок отложена.

Зафиксировано в реестр ревью — Кусок 04 (android/agent-app + android/core/ui; legacy android/app уже разобран в Куске 01). Присланный срез Kotlin слегка отстаёт от последних записей §14 за 2026-12-25 (RouterConfig.kt ещё не слит, нет askGeneration в AskCoordinator и ACTION_STOP в AgentService), поэтому аудит даю по фактическому коду.

1. Баги, гонки и производительность
 * Компиляция Regex на каждой строке Markdown (MarkdownParser.kt): внутри while (idx < lines.size) на каждую строку заново компилируются Regex("^(#{1,4})...") и Regex("^([-*•]|\\d+\\.)...") + аллоцируется listOf("-", "*", "•"); при этом Heading матчит только #{1,4} (ломается на #####/######, хотя markdownHeadingMarker ждёт #{1,6}), а bulletMatch пропускает +.
 * Синхронный Keystore I/O на UI-потоке (AgentChatViewModel.kt + AgentChatScreen.kt): providerManagementSecret() игнорирует уже предзагруженный cachedManagementSecret и напрямую вызывает runtime.managementSecret() внутри remember(state.providerOpen) на главном потоке.
 * Гонка AskCoordinator и визуальный баг AskCard (AskCoordinator.kt, AgentSheets.kt): нет askGeneration-гарда при смене сессии/ошибке; при невалидном ask.requested авто-отмена может затереть askSubmitting/error живого вопроса; в AskCard при ask.cancelled == true левая полоса PromptCardShell остаётся жёлтой (warning) вместо красной (error).
 * Утечка scope и старые IPC-дефекты (AndroidAgentRuntime.kt, RouterClient.kt, AgentService.kt): routerStartScope никогда не отменяется в close(); сохраняются копии RouterClient (дедлок на MainLooper + Thread.sleep) и NativeLog без redaction; в AgentService захардкожены строки уведомления и нет кнопки Stop.
 * Гонки и UX-баги ленты (AgentChatScreen.kt, RichContent.kt):
   * StreamingDock виден всегда при state.running (даже если пользователь отскроллил вверх) и скроллит по LaunchedEffect(tailText) до обновления maxValue.
   * В TodoFloatingBar одновременно кликабельны и строка целиком, и вложенная IconButton (двойной фокус для TalkBack).
   * В TableBlock SelectionContainer внутри каждой ячейки конфликтует с .clickable всей таблицы, а в открывающемся FullScreenDialog текст таблицы вообще без SelectionContainer (нельзя скопировать).
   * PendingAttachmentStrip использует dataBase64.hashCode() и index как ключи produceState (лишние передекодирования при удалении первого вложения).
 * Лишние аллокации на рендере (StatusComponents.kt, AgentChatScreen.kt, Formatters.kt, AgentChatViewModel.kt): 3 Regex в summarizeError() и SimpleDateFormat в formatSessionTime() + DateTimeFormatter.ofPattern в formatChatTime() создаются заново на каждый вызов; в applyEvent("assistant.message") parseToolCalls вызывается дважды; в MarkdownCache.kt кэш-ключ по-прежнему привязан к Compose Color и держит глобальный synchronized на весь парсинг.
2. Расхождения с собственными правилами (design-patterns.md / patterns.md)
| Где | Факт в коде | Конфликт с нормативом |
|---|---|---|
| Components.kt | Везде AragentSpacingTokens / AragentDimensTokens, secondaryContainer в ListRowItem, errorContainer в ErrorStateCard | Нарушает patterns.md (только Local*Tokens.current) и design-patterns.md §2 (цветные фоны запрещены; ErrorStateCard используется прямо в AgentChatScreen) |
| StatusComponents.kt | 3 иконки на LocalAragentSpacingTokens.current.lg, хардкод "Details"/"Dismiss", цветные фоны ErrorBannerCard/NoticeBanner | Нарушает design-patterns.md §2/§14 и локализацию |
| AgentSheets.kt + AgentChatScreen.kt | SessionRow с LeftStripe(primary) и warning на Current/›; heightIn(min = touchTarget) на TextButton диалогов; InlineApprovalRow (Button) vs ApprovalCard (FilledTonalButton); TimelineNotice на spacing-токене lg | Нарушает design-patterns.md §2, §10, §13, §14 |
| AragentTheme.kt + Tokens.kt + Templates.kt | AMOLED-нейтрали (06/10/1A/24) не совпадают с таблицей design-patterns.md §1 (05/0B/11/17); есть iconButton = 20.dp (в доках «токена 20dp нет»); мёртвый titleSmall.copy(fontWeight = SemiBold) в FullScreenDialog | Дрейф кода и спецификации |
| MainActivity.kt (agent-app) | Нет enableEdgeToEdge(), тема android:Theme.Material.NoActionBar | Отстаёт от :app |
3. Архитектура, переиспользование и типизация
 * God-ViewModel и God-Screen: AgentChatViewModel.kt (~164 КБ) по-прежнему держит 4 ортогональные роли: контроллер роутера (startRouter/stopRouter/pollRouterUntilRunning), парсер wire-ответов/событий (сотни строк ручного JsonObject), движок поллинга и стейт чата. Вынос RouterController и ProtocolEventDecoder разгрузит VM вдвое без боли разрыва EventReducer.
 * Дублирование кода:
   * formatSessionSize (AgentChatScreen.kt) и formatSessionBytes (AgentSheets.kt) — два дубля форматтера байтов вне Formatters.kt.
   * RouterConfig.kt, RouterCredentials.kt, PythonProvisioning.kt и 5 файлов core/nativebridge/* всё ещё продублированы в :agent-app.
   * ProtocolDtos.kt генерирует только request-params (12 типов); все ответы и события в AgentChatViewModel.kt по-прежнему парсятся вручную по строковым ключам.
 * Типизация и Compose stability:
   * На AgentChatUiState, UiSession, UiApproval, UiAsk, UiSessionStats, UiTurnSummary нет @Immutable (плюс стандартные List/Map), что мешает skippability Compose.
   * AragentTheme(themeMode: String), TodoUiItem.status: String, TimelineMessage (when (message.role)), UiAttachment.kind: String — везде строковые дискриминанты вместо enum class.
Статус сквозного реестра ревью
 * Закрыто: docs/ (100%), crates/aragent-engine (100%), crates/aragent-android (100%), android/agent-app (100%), android/core/ui (100%), ключевые файлы android/app + :core:data.
 * Осталось для полной картины (по твоему выбору):
   * android/core/chat-ui + android/core/router-ui (карточки инструментов, ToolPresentation.kt, TurnDigest.kt, ChatTurnFooter.kt, RouterScreen.kt) — последний крупный кусок UI.
   * router-android/ (Go + JNI).
   * crates/pi-shell и CI/codegen (Cargo.toml, scripts/*.py, agent-ci.yml).
Присылай следующий кусок (android/core/chat-ui + router-ui), либо скажи «собирай итог» — и я сведу весь накопленный реестр в структурированный отчёт (или выгружу готовым .md файлом).
