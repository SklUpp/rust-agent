package dev.aragent.feature.chat

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.browser.customtabs.CustomTabsIntent
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material3.AssistChip
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SmallFloatingActionButton
import androidx.compose.material3.SuggestionChip
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.aragent.core.chatui.AssistantMessageCard
import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ModelPickerSheet
import dev.aragent.core.chatui.ToolExecutionCard
import dev.aragent.core.chatui.UserMessageBubble
import dev.aragent.core.data.net.isSafeHttpsUrl
import dev.aragent.core.data.rpc.InspectorSection
import dev.aragent.core.data.rpc.InspectorSnapshot
import dev.aragent.core.data.rpc.RpcTodoPhase
import dev.aragent.core.data.workspace.WorkspaceFileIndex
import dev.aragent.core.ui.AragentDimensTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentSpacingTokens
import dev.aragent.core.ui.EmptyStateCard
import dev.aragent.core.ui.NoticeBanner
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ChatScreen(
    state: ChatUiState,
    workspaceName: String,
    onSend: (String) -> Unit,
    onSteer: (String) -> Unit,
    onAbort: () -> Unit,
    onSelectModel: (String, String) -> Unit,
    onRefreshModels: () -> Unit,
    onOpenProjects: () -> Unit,
    onOpenRouter: () -> Unit,
    onAnswerConfirmed: (Boolean) -> Unit,
    onAnswerValue: (String) -> Unit,
    onCancelDialog: () -> Unit,
    onDismissError: () -> Unit,
    onDismissNotice: () -> Unit,
    onFollowUp: (String) -> Unit = {},
    onOpenSettings: () -> Unit = {},
    onAttachImage: (String, String, String?, String) -> Unit = { _, _, _, _ -> },
    onRemoveImage: (String) -> Unit = {},
    onAbortBash: () -> Unit = {},
    onSetThinkingLevel: (String) -> Unit = {},
    onToggleAutoCompaction: () -> Unit = {},
    onCompactNow: (String?) -> Unit = {},
    onLoadStats: () -> Unit = {},
    onExportHtml: () -> Unit = {},
    onClearStats: () -> Unit = {},
    onSetSubagentSubscription: (String) -> Unit = {},
    onSetFastMode: (Boolean) -> Unit = {},
    onSetAutoRetry: (Boolean) -> Unit = {},
    onAbortRetry: () -> Unit = {},
    onSetSteeringMode: (String) -> Unit = {},
    onSetFollowUpMode: (String) -> Unit = {},
    onSetInterruptMode: (String) -> Unit = {},
    onLoadAdvisorStatus: () -> Unit = {},
    onLoadBranchMessages: () -> Unit = {},
    onBranchTo: (String) -> Unit = {},
    onBranchFromMessage: (ChatMessage) -> Unit = {},
    onConsumePendingComposerAppend: () -> Unit = {},
    onConsumeBranchPickerRequest: () -> Unit = {},
    onOpenSubagentTranscript: (String) -> Unit = {},
    onCloseSubagentTranscript: () -> Unit = {},
    onDismissOpenUrl: () -> Unit = {},
    onAbortAndPrompt: (String) -> Unit = {},
    onLoadNextMessagesPage: () -> Unit = {},
    onLoadFirstMessagesPage: () -> Unit = {},
    onOpenModelPicker: () -> Unit = {},
    onRetryTurn: () -> Unit = {},
    onDismissTurnError: () -> Unit = {},
    onUpdateTodos: (List<RpcTodoPhase>) -> Unit = {},
    onDismissTodoReminder: () -> Unit = {},
    onRemoveQueued: (String, Int) -> Unit = { _, _ -> },
    onLoadQueue: () -> Unit = {},
    onLoadContextBreakdown: () -> Unit = {},
    onAskBtw: (String) -> Unit = {},
    onDismissBtw: () -> Unit = {},
    onForkSession: () -> Unit = {},
    onForkEntry: (String) -> Unit = {},
    onOpenInspector: (InspectorSection) -> Unit = {},
    onRefreshSubagents: () -> Unit = {},
    onLoadSessionTree: () -> Unit = {},
    onConsumeTreeSheetRequest: () -> Unit = {},
    onConsumeInspectorRequest: () -> Unit = {},
    onConsumeStatsSheetRequest: () -> Unit = {},
    workspaceRoot: String? = null,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val prefs = remember(context) { context.getSharedPreferences("aragent_ui_prefs", Context.MODE_PRIVATE) }
    var terminalMode by rememberSaveable {
        mutableStateOf(prefs.getBoolean("chat_terminal_mode", false))
    }
    var draft by rememberSaveable { mutableStateOf("") }
    var showModelSheet by remember { mutableStateOf(false) }
    var showThinkingSheet by remember { mutableStateOf(false) }
    var showStatsSheet by remember { mutableStateOf(false) }
    var showBranchSheet by remember { mutableStateOf(false) }
    var showSubagentsSheet by remember { mutableStateOf(false) }
    var showTreeSheet by remember { mutableStateOf(false) }
    var showQueueSheet by remember { mutableStateOf(false) }
    var showHistorySheet by remember { mutableStateOf(false) }
    var copyRequest by remember { mutableStateOf<ChatMessage?>(null) }
    var messageContext by remember { mutableStateOf<ChatMessage?>(null) }
    var imageError by remember { mutableStateOf<String?>(null) }
    val listState = rememberLazyListState()
    val coroutineScope = rememberCoroutineScope()

    val imagePicker = rememberLauncherForActivityResult(ActivityResultContracts.GetContent()) { uri ->
        if (uri != null) {
            coroutineScope.launch {
                val result = withContext(Dispatchers.IO) { readImagePayload(context, uri) }
                result
                    .onSuccess { payload ->
                        imageError = null
                        onAttachImage(uri.toString(), payload.mimeType, payload.fileName, payload.dataUrl)
                    }
                    .onFailure { error -> imageError = error.message ?: "Unable to read image" }
            }
        }
    }

    val slashSuggestions = remember(
        draft,
        state.availableCommands,
        state.currentModel,
        state.thinkingLevel,
        state.fastModeEnabled,
        state.autoRetry,
    ) {
        if (draft.startsWith("/")) {
            buildSlashSuggestions(draft, state)
        } else {
            emptyList()
        }
    }

    var workspaceFiles by remember { mutableStateOf<List<String>>(emptyList()) }
    LaunchedEffect(workspaceRoot) {
        val root = workspaceRoot?.takeIf { it.isNotBlank() } ?: return@LaunchedEffect
        workspaceFiles = WorkspaceFileIndex.scan(File(root))
    }
    val atToken = remember(draft) { WorkspaceFileIndex.extractAtToken(draft) }
    val atSuggestions = remember(atToken, workspaceFiles) {
        if (atToken == null) {
            emptyList()
        } else {
            WorkspaceFileIndex.filterMatches(workspaceFiles, atToken.query)
        }
    }

    LaunchedEffect(state.composerDraftSeq) {
        if (state.composerDraftSeq > 0L) {
            draft = state.composerDraft
        }
    }

    LaunchedEffect(state.pendingComposerAppend) {
        val append = state.pendingComposerAppend ?: return@LaunchedEffect
        draft = when {
            draft.isBlank() -> append
            draft.endsWith(' ') -> draft + append
            else -> "$draft $append"
        }
        onConsumePendingComposerAppend()
    }

    LaunchedEffect(state.branchPickerRequested) {
        if (state.branchPickerRequested) {
            showBranchSheet = true
            onConsumeBranchPickerRequest()
        }
    }

    LaunchedEffect(state.sessionTreeRequested) {
        if (state.sessionTreeRequested) {
            showTreeSheet = true
            onConsumeTreeSheetRequest()
        }
    }

    LaunchedEffect(state.pendingInspectorSection) {
        val section = state.pendingInspectorSection ?: return@LaunchedEffect
        onOpenInspector(section)
        onConsumeInspectorRequest()
    }

    LaunchedEffect(state.statsSheetRequested) {
        if (state.statsSheetRequested) {
            showStatsSheet = true
            onConsumeStatsSheetRequest()
        }
    }

    val rows = remember(state.timeline, terminalMode) {
        buildChatRows(state.timeline, terminalMode)
    }

    val isNearBottom by remember {
        derivedStateOf {
            val layoutInfo = listState.layoutInfo
            val total = layoutInfo.totalItemsCount
            val lastVisible = layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0
            total == 0 || lastVisible >= total - 2
        }
    }

    LaunchedEffect(state.timeline.size, state.messages.lastOrNull()?.text?.length) {
        if (state.timeline.isNotEmpty() && isNearBottom) {
            listState.animateScrollToItem(state.timeline.lastIndex)
        }
    }

    Column(modifier = modifier.fillMaxSize()) {
        ChatContextBar(
            streaming = state.streaming,
            ready = state.ready,
            terminalMode = terminalMode,
            onToggleTerminalMode = {
                val next = !terminalMode
                terminalMode = next
                prefs.edit().putBoolean("chat_terminal_mode", next).apply()
            },
            thinkingLevel = state.thinkingLevel,
            contextUsage = state.contextUsage,
            queuedCount = state.queuedCount,
            onThinkingClick = { showThinkingSheet = true },
            onStatsClick = {
                onLoadStats()
                showStatsSheet = true
            },
            onQueueClick = {
                onLoadQueue()
                showQueueSheet = true
            },
        )

        if (state.streaming) {
            LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
        } else {
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
        }

        if (state.subagents.isNotEmpty()) {
            SubagentsBar(
                subagents = state.subagents,
                onOpenTranscript = onOpenSubagentTranscript,
                onOpenHub = { showSubagentsSheet = true },
            )
        }

        if (state.todoPhases.isNotEmpty()) {
            TodoTrackerBanner(phases = state.todoPhases, onUpdate = onUpdateTodos)
        }

        state.todoReminder?.let { reminder ->
            TodoReminderCard(text = reminder, onDismiss = onDismissTodoReminder)
        }

        if (state.retrying) {
            RetryBanner(state = state, onAbortRetry = onAbortRetry)
        }

        state.notice?.let { message ->
            NoticeBanner(
                text = message,
                onDismiss = onDismissNotice,
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
            )
        }

        imageError?.let { message ->
            NoticeBanner(
                text = message,
                onDismiss = { imageError = null },
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
            )
        }

        state.error?.let { message ->
            val providerError = state.providerError
            val errorModifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp)
            if (providerError != null) {
                ProviderErrorCard(
                    info = providerError,
                    retryEnabled = !state.streaming,
                    onRetry = onRetryTurn,
                    onSwitchModel = {
                        onRefreshModels()
                        showModelSheet = true
                    },
                    onDismiss = onDismissError,
                    modifier = errorModifier,
                )
            } else {
                ChatErrorBanner(
                    message = message,
                    onDismiss = onDismissError,
                    onOpenRouter = onOpenRouter,
                    modifier = errorModifier,
                )
            }
        }

        state.activeTurnError()
            ?.takeIf { it.id != state.errorBannerDismissedFor }
            ?.let { message ->
                TurnErrorBanner(
                    message = message,
                    onRetry = onRetryTurn,
                    onDismiss = onDismissTurnError,
                )
            }

        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            if (state.timeline.isEmpty()) {
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .verticalScroll(rememberScrollState())
                        .padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(16.dp),
                ) {
                    EmptyStateCard(
                        icon = AragentIcons.Outlined.SmartToy,
                        title = "Ready in $workspaceName",
                        subtitle = state.currentModel?.let { "Active model: $it" }
                            ?: "Connecting to runtime and discovering models…",
                    ) {
                        WelcomeInspectorChips(
                            inspector = state.inspector,
                            onOpenInspector = onOpenInspector,
                        )
                    }
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(
                            text = stringResource(R.string.quick_prompts),
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        val suggestions = listOf(
                            "Inspect this workspace and list key files",
                            "Check git status and recent changes",
                            "Explain the project architecture briefly",
                        )
                        suggestions.forEach { prompt ->
                            SuggestionChip(
                                onClick = { onSend(prompt) },
                                label = { Text(prompt) },
                            )
                        }
                    }
                }
            } else {
                LazyColumn(
                    state = listState,
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = if (terminalMode) {
                        PaddingValues(horizontal = 8.dp, vertical = 6.dp)
                    } else {
                        PaddingValues(horizontal = 12.dp, vertical = 12.dp)
                    },
                    verticalArrangement = Arrangement.spacedBy(if (terminalMode) 4.dp else 10.dp),
                ) {
                    state.compactionCard?.let { card ->
                        item(key = "compaction-card", contentType = "compaction") {
                            CompactionDividerCard(card = card)
                        }
                    }
                    items(
                        items = rows,
                        key = { it.key },
                        contentType = { it.contentType },
                    ) { row ->
                        when (row) {
                            is ChatRow.Item -> when (val item = row.item) {
                                is ChatTimelineItem.Message -> {
                                    if (item.message.role == "user") {
                                        if (terminalMode) {
                                            TerminalUserLine(
                                                message = item.message,
                                                onContextRequest = { messageContext = it },
                                            )
                                        } else {
                                            UserMessageBubble(
                                                message = item.message,
                                                onContextRequest = { messageContext = it },
                                            )
                                        }
                                    } else {
                                        if (terminalMode) {
                                            TerminalAssistantBlock(
                                                message = item.message,
                                                onContextRequest = { messageContext = it },
                                            )
                                        } else {
                                            AssistantMessageCard(
                                                message = item.message,
                                                onCopyRequest = { copyRequest = it },
                                                onContextRequest = { messageContext = it },
                                            )
                                        }
                                    }
                                }
                                is ChatTimelineItem.Tool -> {
                                    if (terminalMode) {
                                        TerminalToolLine(item.tool)
                                    } else {
                                        ToolExecutionCard(item.tool)
                                    }
                                }
                                is ChatTimelineItem.BashResult -> {
                                    if (terminalMode) {
                                        TerminalBashLine(item)
                                    } else {
                                        BashResultCard(item)
                                    }
                                }
                            }
                            is ChatRow.ReadGroup -> ReadToolGroupCard(tools = row.tools)
                        }
                    }
                    if (state.messagesNextCursor != null) {
                        item(key = "load-more-messages", contentType = "load-more") {
                            LoadMoreMessagesRow(
                                loading = state.loadingMessagesPage,
                                enabled = !state.loadingMessagesPage &&
                                    !state.streaming &&
                                    !state.compacting,
                                onClick = onLoadNextMessagesPage,
                            )
                        }
                    }
                }
                if (!isNearBottom && state.timeline.isNotEmpty()) {
                    SmallFloatingActionButton(
                        onClick = {
                            coroutineScope.launch {
                                listState.animateScrollToItem(state.timeline.lastIndex)
                            }
                        },
                        modifier = Modifier
                            .align(Alignment.BottomEnd)
                            .padding(12.dp)
                            .size(AragentDimensTokens.touchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.KeyboardArrowDown,
                            contentDescription = stringResource(R.string.scroll_to_bottom),
                        )
                    }
                }
            }
        }

        if (slashSuggestions.isNotEmpty()) {
            SlashAutocompleteBar(
                suggestions = slashSuggestions,
                onSelect = { command ->
                    when (command.name.removePrefix("/").lowercase()) {
                        "model" -> {
                            draft = ""
                            onRefreshModels()
                            onOpenModelPicker()
                            showModelSheet = true
                        }
                        else -> draft = "/${command.name.removePrefix("/")} "
                    }
                },
            )
        }

        if (atSuggestions.isNotEmpty()) {
            AtFileAutocompleteBar(
                suggestions = atSuggestions,
                onSelect = { path ->
                    draft = WorkspaceFileIndex.applyAtCompletion(draft, path)
                },
            )
        }

        ChatComposerDock(
            draft = draft,
            streaming = state.streaming,
            terminalMode = terminalMode,
            pendingImages = state.pendingImages,
            queuedCount = state.queuedCount,
            bashRunning = state.bashRunning,
            ultrathinkActive = state.thinkingLevel == "high",
            onToggleUltrathink = {
                onSetThinkingLevel(if (state.thinkingLevel == "high") "medium" else "high")
            },
            onAppend32k = {
                if (!draft.contains("+32k")) {
                    draft = (draft.trimEnd() + " +32k").trimStart()
                }
            },
            onOpenHistory = { showHistorySheet = true },
            onInsertBtw = {
                if (!draft.contains("/btw")) {
                    draft = (draft.trimEnd() + " /btw ").trimStart()
                }
            },
            onDraftChange = { draft = it },
            onSend = {
                if (draft.isNotBlank()) {
                    onSend(draft)
                    draft = ""
                }
            },
            onSteer = {
                if (draft.isNotBlank()) {
                    onSteer(draft)
                    draft = ""
                }
            },
            onFollowUp = {
                if (draft.isNotBlank()) {
                    onFollowUp(draft)
                    draft = ""
                } else {
                    onLoadQueue()
                    showQueueSheet = true
                }
            },
            onAbort = onAbort,
            onReplace = {
                if (draft.isNotBlank()) {
                    onAbortAndPrompt(draft)
                    draft = ""
                }
            },
            onAbortBash = onAbortBash,
            onPickImage = { imagePicker.launch("image/*") },
            onRemoveImage = onRemoveImage,
        )
    }

    if (showQueueSheet) {
        QueueSheet(
            steering = state.queuedSteering,
            followUp = state.queuedFollowUp,
            onRemoveQueued = onRemoveQueued,
            onRefresh = onLoadQueue,
            onDismiss = { showQueueSheet = false },
        )
    }

    if (showHistorySheet) {
        PromptHistorySheet(
            history = state.promptHistory,
            onPick = { prompt ->
                draft = prompt
                showHistorySheet = false
            },
            onDismiss = { showHistorySheet = false },
        )
    }

    copyRequest?.let { message ->
        CopySheet(
            message = message,
            allMessages = state.messages,
            bashOutput = state.timeline.asReversed()
                .firstNotNullOfOrNull { item -> (item as? ChatTimelineItem.BashResult)?.output },
            onDismiss = { copyRequest = null },
        )
    }

    state.btw?.let { btw ->
        BtwSheet(
            ask = btw,
            onAsk = onAskBtw,
            onDismiss = onDismissBtw,
        )
    }

    if (showModelSheet) {
        ModelPickerSheet(
            models = state.availableModels,
            currentModel = state.currentModel,
            loading = state.modelsLoading,
            onRefresh = onRefreshModels,
            onSelect = { model ->
                onSelectModel(model.provider, model.modelId)
                showModelSheet = false
            },
            onOpenRouter = {
                showModelSheet = false
                onOpenRouter()
            },
            onDismiss = { showModelSheet = false },
        )
    }

    if (showThinkingSheet) {
        ThinkingLevelSheet(
            current = state.thinkingLevel,
            onSelect = { level ->
                onSetThinkingLevel(level)
                showThinkingSheet = false
            },
            onDismiss = { showThinkingSheet = false },
        )
    }

    if (showStatsSheet) {
        StatsSheet(
            state = state,
            onRefresh = onLoadStats,
            onCompactNow = onCompactNow,
            onExportHtml = onExportHtml,
            onLoadNextMessagesPage = onLoadNextMessagesPage,
            onLoadFirstMessagesPage = onLoadFirstMessagesPage,
            onLoadContextBreakdown = onLoadContextBreakdown,
            onDismiss = { showStatsSheet = false },
        )
    }

    messageContext?.let { message ->
        MessageActionSheet(
            message = message,
            onCopy = {
                messageContext = null
                copyRequest = message
            },
            onBranch = {
                messageContext = null
                onBranchFromMessage(message)
            },
            onFork = {
                messageContext = null
                onForkSession()
            },
            onAskBtw = {
                messageContext = null
                onAskBtw(message.text.take(4000))
            },
            onDismiss = { messageContext = null },
        )
    }

    if (showBranchSheet) {
        BranchPickerSheet(
            messages = state.branchMessages,
            onSelect = { entryId ->
                onBranchTo(entryId)
                showBranchSheet = false
            },
            onRefresh = onLoadBranchMessages,
            onDismiss = { showBranchSheet = false },
        )
    }

    if (showSubagentsSheet) {
        SubagentsHubSheet(
            subagents = state.subagents,
            onOpenTranscript = { subagentId ->
                showSubagentsSheet = false
                onOpenSubagentTranscript(subagentId)
            },
            onRefresh = onRefreshSubagents,
            onDismiss = { showSubagentsSheet = false },
        )
    }

    if (showTreeSheet) {
        SessionTreeSheet(
            entries = state.sessionTree,
            loading = state.sessionTreeLoading,
            onBranch = { entryId ->
                onBranchTo(entryId)
                showTreeSheet = false
            },
            onFork = { entryId ->
                onForkEntry(entryId)
                showTreeSheet = false
            },
            onRefresh = onLoadSessionTree,
            onDismiss = { showTreeSheet = false },
        )
    }

    if (state.subagentTranscript != null || state.subagentTranscriptLoading) {
        SubagentTranscriptSheet(
            transcript = state.subagentTranscript,
            loading = state.subagentTranscriptLoading,
            onClose = onCloseSubagentTranscript,
        )
    }

    state.dialog?.let { dialog ->
        DialogPrompt(
            dialog = dialog,
            onAnswerConfirmed = onAnswerConfirmed,
            onAnswerValue = onAnswerValue,
            onCancel = onCancelDialog,
        )
    }

    state.pendingOpenUrl?.let { url ->
        PendingOpenUrlDialog(
            url = url,
            onDismiss = onDismissOpenUrl,
        )
    }
}

/**
 * Opens [url] in a Custom Tab, falling back to a plain `ACTION_VIEW` intent.
 * Returns true when a handler accepted the URL.
 */
fun launchCustomTabUrl(context: Context, url: String): Boolean {
    if (!isSafeHttpsUrl(url)) return false
    val trimmed = url.trim()
    val uri = runCatching { Uri.parse(trimmed) }.getOrNull() ?: return false
    // Defence in depth: Android's Uri is more permissive than java.net.URI.
    if (!uri.scheme.equals("https", ignoreCase = true) || uri.host.isNullOrBlank()) return false
    if (uri.userInfo != null) return false
    val customTabOpened = runCatching {
        CustomTabsIntent.Builder().build().launchUrl(context, uri)
    }.isSuccess
    if (customTabOpened) return true
    return runCatching {
        context.startActivity(Intent(Intent.ACTION_VIEW, uri))
        true
    }.recoverCatching {
        context.startActivity(
            Intent(Intent.ACTION_VIEW, uri).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        )
        true
    }.getOrDefault(false)
}

@Composable
internal fun ChatContextBar(
    streaming: Boolean,
    ready: Boolean,
    terminalMode: Boolean,
    onToggleTerminalMode: () -> Unit,
    thinkingLevel: String?,
    contextUsage: ContextUsageSummary?,
    queuedCount: Int,
    onThinkingClick: () -> Unit,
    onStatsClick: () -> Unit,
    onQueueClick: () -> Unit,
) {
    val percent = contextUsage?.let { usage ->
        val raw = if (usage.percent > 0f) usage.percent else usage.fraction * 100f
        raw.coerceIn(0f, 100f).toInt()
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 8.dp, vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        CompactStatusChip(
            label = when {
                streaming -> "Running"
                ready -> "Ready"
                else -> "Starting"
            },
            container = when {
                streaming -> MaterialTheme.colorScheme.secondaryContainer
                ready -> MaterialTheme.colorScheme.surfaceContainerHigh
                else -> MaterialTheme.colorScheme.tertiaryContainer
            },
        )
        FilterChip(
            selected = terminalMode,
            onClick = onToggleTerminalMode,
            label = { Text(if (terminalMode) "Terminal" else "Cards", maxLines = 1) },
            modifier = Modifier.height(AragentDimensTokens.chip),
        )
        AssistChip(
            onClick = onThinkingClick,
            label = { Text(thinkingLevel ?: "default", maxLines = 1) },
            modifier = Modifier.height(AragentDimensTokens.chip),
        )
        Spacer(Modifier.width(AragentSpacingTokens.xs))
        AssistChip(
            onClick = onStatsClick,
            label = {
                Text(
                    text = if (percent == null) "ctx — · Stats" else "ctx $percent% · Stats",
                    maxLines = 1,
                )
            },
            modifier = Modifier.height(AragentDimensTokens.chip),
        )
        if (queuedCount > 0) {
            AssistChip(
                onClick = onQueueClick,
                label = { Text(stringResource(R.string.queue_chip, queuedCount), maxLines = 1) },
                modifier = Modifier.height(AragentDimensTokens.chip),
            )
        }
    }
}

@Composable
private fun CompactStatusChip(label: String, container: androidx.compose.ui.graphics.Color) {
    Surface(
        color = container,
        shape = RoundedCornerShape(50),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            maxLines = 1,
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 5.dp),
        )
    }
}

@Composable
internal fun WelcomeInspectorChips(
    inspector: InspectorSnapshot,
    onOpenInspector: (InspectorSection) -> Unit,
) {
    Row(
        modifier = Modifier.horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        InspectorSummaryChip(
            label = "MCP: ${inspector.mcpServers.size}",
            onClick = { onOpenInspector(InspectorSection.MCP) },
        )
        InspectorSummaryChip(
            label = "Skills: ${inspector.skills.size}",
            onClick = { onOpenInspector(InspectorSection.SKILLS) },
        )
        InspectorSummaryChip(
            label = "Context: ${inspector.contextFiles.size}",
            onClick = { onOpenInspector(InspectorSection.CONTEXT) },
        )
        InspectorSummaryChip(
            label = "Memory: ${inspector.memoryEntries.size}",
            onClick = { onOpenInspector(InspectorSection.MEMORY) },
        )
    }
}

@Composable
private fun InspectorSummaryChip(label: String, onClick: () -> Unit) {
    SuggestionChip(
        onClick = onClick,
        label = { Text(label, maxLines = 1) },
    )
}

