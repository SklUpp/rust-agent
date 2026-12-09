package dev.aragent.feature.chat

import dev.aragent.core.ui.AragentIcons

import android.content.Context
import android.content.Intent
import android.graphics.BitmapFactory
import android.net.Uri
import android.provider.OpenableColumns
import android.util.Base64
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.browser.customtabs.CustomTabsIntent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Send
import androidx.compose.material.icons.outlined.Build
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.SmallFloatingActionButton
import androidx.compose.material3.SuggestionChip
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.aragent.core.data.net.isSafeHttpsUrl
import dev.aragent.core.data.rpc.ExtensionUiRequest
import dev.aragent.core.data.rpc.InspectorSection
import dev.aragent.core.data.rpc.InspectorSnapshot
import dev.aragent.core.data.rpc.SessionTreeEntry
import dev.aragent.core.data.rpc.nestSessionTree
import dev.aragent.core.data.workspace.WorkspaceFileIndex
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive
import dev.aragent.core.data.rpc.RpcTodoItem
import dev.aragent.core.data.rpc.RpcTodoPhase
import dev.aragent.core.ui.CodeBlockCard
import dev.aragent.core.ui.EmptyStateCard
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.MarkdownText
import dev.aragent.core.ui.NoticeBanner
import dev.aragent.core.ui.StatusPill
import dev.aragent.core.ui.StatusTone
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream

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
            val isQuotaOrProvider = message.contains("429") || message.contains("provider", ignoreCase = true)
            ErrorBannerCard(
                errorText = message,
                onDismiss = onDismissError,
                actionLabel = if (isQuotaOrProvider) "Switch model" else "Open Router",
                onAction = {
                    if (isQuotaOrProvider) {
                        onRefreshModels()
                        showModelSheet = true
                    } else {
                        onOpenRouter()
                    }
                },
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
            )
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
                            text = "Quick prompts",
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
                        contentType = { row ->
                            when (row) {
                                is ChatRow.Item -> when (val item = row.item) {
                                    is ChatTimelineItem.Message -> "message-${item.message.role}"
                                    is ChatTimelineItem.Tool -> "tool"
                                    is ChatTimelineItem.BashResult -> "bash"
                                }
                                is ChatRow.ReadGroup -> "read-group"
                            }
                        },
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
                            .padding(12.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.KeyboardArrowDown,
                            contentDescription = "Scroll to bottom",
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

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun MessageActionSheet(
    message: ChatMessage,
    onCopy: () -> Unit,
    onBranch: () -> Unit,
    onFork: () -> Unit,
    onAskBtw: () -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = if (message.role == "user") "User message" else "Agent message",
                style = MaterialTheme.typography.titleSmall,
            )
            Text(
                text = message.text.replace('\n', ' ').trim().take(180),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))
            SheetAction("Copy…", onCopy)
            SheetAction(
                label = "Branch from here",
                onClick = onBranch,
                enabled = message.id.isNotBlank(),
            )
            SheetAction("Fork session", onFork)
            SheetAction("Ask /btw", onAskBtw)
        }
    }
}

@Composable
private fun SheetAction(
    label: String,
    onClick: () -> Unit,
    enabled: Boolean = true,
) {
    TextButton(
        onClick = onClick,
        enabled = enabled,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Text(label, modifier = Modifier.fillMaxWidth())
    }
}

@Composable
private fun ChatContextBar(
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
            modifier = Modifier.height(32.dp),
        )
        AssistChip(
            onClick = onThinkingClick,
            label = { Text(thinkingLevel ?: "default", maxLines = 1) },
            modifier = Modifier.height(32.dp),
        )
        Spacer(Modifier.weight(1f))
        AssistChip(
            onClick = onStatsClick,
            label = {
                Text(
                    text = if (percent == null) "ctx — · Stats" else "ctx $percent% · Stats",
                    maxLines = 1,
                )
            },
            modifier = Modifier.height(32.dp),
        )
        if (queuedCount > 0) {
            AssistChip(
                onClick = onQueueClick,
                label = { Text("Queue $queuedCount", maxLines = 1) },
                modifier = Modifier.height(32.dp),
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
private fun ContextUsagePill(usage: ContextUsageSummary?) {
    val fraction = usage?.fraction ?: 0f
    val percent = if (usage == null) 0 else {
        val raw = if (usage.percent > 0f) usage.percent else fraction * 100f
        raw.coerceIn(0f, 100f).toInt()
    }
    val tone = when {
        fraction >= 0.9f -> MaterialTheme.colorScheme.errorContainer
        fraction >= 0.7f -> MaterialTheme.colorScheme.tertiaryContainer
        else -> MaterialTheme.colorScheme.surfaceContainerHigh
    }
    Surface(
        color = tone,
        shape = RoundedCornerShape(50),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            Text(
                text = if (usage == null) "ctx —" else "ctx $percent%",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurface,
            )
            if (usage != null && usage.maxTokens > 0L) {
                Text(
                    text = "${formatTokens(usage.usedTokens)}/${formatTokens(usage.maxTokens)}",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun TerminalUserLine(
    message: ChatMessage,
    onContextRequest: (ChatMessage) -> Unit = {},
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        shape = RoundedCornerShape(6.dp),
        modifier = Modifier
            .fillMaxWidth()
            .combinedClickable(
                onClick = {},
                onLongClick = { onContextRequest(message) },
            ),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(IntrinsicSize.Min),
        ) {
            Box(
                modifier = Modifier
                    .width(3.dp)
                    .fillMaxHeight()
                    .background(MaterialTheme.colorScheme.primary),
            )
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 8.dp, vertical = 6.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = ">",
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    fontWeight = FontWeight.Bold,
                    color = MaterialTheme.colorScheme.primary,
                )
                SelectionContainer(modifier = Modifier.weight(1f)) {
                    Text(
                        text = message.text,
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun TerminalAssistantBlock(
    message: ChatMessage,
    onContextRequest: (ChatMessage) -> Unit = {},
) {
    var showThinking by rememberSaveable(message.id) { mutableStateOf(false) }
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(IntrinsicSize.Min)
            .combinedClickable(
                onClick = {},
                onLongClick = { onContextRequest(message) },
            )
            .padding(vertical = 2.dp),
    ) {
        Box(
            modifier = Modifier
                .width(2.dp)
                .fillMaxHeight()
                .background(MaterialTheme.colorScheme.outlineVariant),
        )
        Column(
            modifier = Modifier
                .weight(1f)
                .padding(start = 8.dp, end = 2.dp, top = 2.dp, bottom = 2.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = if (message.streaming) "agent …" else "agent:",
                    style = MaterialTheme.typography.labelSmall,
                    fontFamily = FontFamily.Monospace,
                    color = MaterialTheme.colorScheme.primary,
                )
                if (message.thinking.isNotEmpty()) {
                    Text(
                        text = if (showThinking) "[-think ${message.thinking.length}c]" else "[+think ${message.thinking.length}c]",
                        style = MaterialTheme.typography.labelSmall,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.clickable { showThinking = !showThinking },
                    )
                }
                Spacer(Modifier.weight(1f))
                if (message.text.isNotEmpty()) {
                    IconButton(
                        onClick = { clipboard.setText(AnnotatedString(message.text)) },
                        modifier = Modifier.size(22.dp),
                    ) {
                        Icon(
                            imageVector = AragentIcons.Outlined.ContentCopy,
                            contentDescription = "Copy response",
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(13.dp),
                        )
                    }
                }
                IconButton(
                    onClick = { onContextRequest(message) },
                    modifier = Modifier.size(22.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.MoreVert,
                        contentDescription = "Message actions",
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(14.dp),
                    )
                }
            }
            if (showThinking && message.thinking.isNotEmpty()) {
                SelectionContainer {
                    Text(
                        text = message.thinking,
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (message.text.isNotEmpty()) {
                SelectionContainer {
                    MarkdownText(
                        text = message.text,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        }
    }
}

@Composable
private fun TerminalToolLine(tool: ToolRun) {
    var expanded by rememberSaveable(tool.id) { mutableStateOf(false) }
    val statusColors = LocalStatusColors.current
    Surface(
        color = if (tool.isError) {
            MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.25f)
        } else {
            MaterialTheme.colorScheme.surfaceContainerLowest
        },
        shape = RoundedCornerShape(6.dp),
        modifier = Modifier
            .fillMaxWidth()
            .clickable { expanded = !expanded },
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = "$ ${tool.name}",
                    style = MaterialTheme.typography.labelSmall,
                    fontFamily = FontFamily.Monospace,
                    fontWeight = FontWeight.SemiBold,
                    color = if (tool.isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
                )
                Text(
                    text = tool.argsSummary,
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = when {
                        tool.running -> "…"
                        tool.isError -> "ERR"
                        else -> "OK"
                    },
                    style = MaterialTheme.typography.labelSmall,
                    fontFamily = FontFamily.Monospace,
                    color = when {
                        tool.running -> MaterialTheme.colorScheme.primary
                        tool.isError -> MaterialTheme.colorScheme.error
                        else -> statusColors.success
                    },
                )
            }
            AnimatedVisibility(visible = expanded) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    if (tool.args.isNotBlank()) {
                        CodeBlockCard(code = tool.args, language = "args")
                    }
                    if (tool.output.isNotBlank()) {
                        CodeBlockCard(
                            code = tool.output,
                            language = if (tool.isError) "stderr" else "output",
                        )
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun UserMessageBubble(
    message: ChatMessage,
    onContextRequest: (ChatMessage) -> Unit = {},
) {
    Box(modifier = Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
        Row(verticalAlignment = Alignment.Bottom) {
            Surface(
                color = MaterialTheme.colorScheme.primaryContainer,
                contentColor = MaterialTheme.colorScheme.onPrimaryContainer,
                shape = RoundedCornerShape(topStart = 18.dp, topEnd = 18.dp, bottomStart = 18.dp, bottomEnd = 4.dp),
                modifier = Modifier
                    .widthIn(max = 300.dp)
                    .combinedClickable(
                        onClick = {},
                        onLongClick = { onContextRequest(message) },
                    ),
            ) {
                SelectionContainer {
                    Text(
                        text = message.text,
                        style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                    )
                }
            }
            IconButton(
                onClick = { onContextRequest(message) },
                modifier = Modifier.size(28.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.MoreVert,
                    contentDescription = "Message actions",
                    modifier = Modifier.size(16.dp),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun AssistantMessageCard(
    message: ChatMessage,
    onCopyRequest: (ChatMessage) -> Unit = {},
    onContextRequest: (ChatMessage) -> Unit = {},
) {
    var showThinking by rememberSaveable(message.id) { mutableStateOf(false) }
    val isAdvisor = message.customType == "advisor"
    val accent = if (isAdvisor) {
        MaterialTheme.colorScheme.tertiary
    } else {
        MaterialTheme.colorScheme.primary
    }

    Surface(
        color = if (isAdvisor) {
            MaterialTheme.colorScheme.tertiaryContainer.copy(alpha = 0.45f)
        } else {
            MaterialTheme.colorScheme.surfaceContainerLow
        },
        shape = MaterialTheme.shapes.medium,
        modifier = Modifier
            .fillMaxWidth()
            .combinedClickable(
                onClick = {},
                onLongClick = { onContextRequest(message) },
            ),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(
                        imageVector = if (isAdvisor) {
                            AragentIcons.Outlined.AutoAwesome
                        } else {
                            AragentIcons.Outlined.SmartToy
                        },
                        contentDescription = null,
                        tint = accent,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = if (isAdvisor) {
                            "Advisor"
                        } else {
                            message.role.replaceFirstChar { it.uppercase() }
                        },
                        style = MaterialTheme.typography.labelLarge,
                        color = accent,
                    )
                    if (message.streaming) {
                        StatusPill(label = "Streaming", tone = StatusTone.Info, loading = true)
                    } else if (message.stopReason == "length") {
                        StatusPill(label = "Truncated", tone = StatusTone.Warning)
                    } else if (message.errorMessage != null || message.stopReason == "error") {
                        StatusPill(label = "Error", tone = StatusTone.Error)
                    }
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (message.text.isNotEmpty()) {
                        IconButton(
                            onClick = { onCopyRequest(message) },
                            modifier = Modifier.size(28.dp),
                        ) {
                            Icon(
                                imageVector = AragentIcons.Outlined.ContentCopy,
                                contentDescription = "Copy options",
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(15.dp),
                            )
                        }
                    }
                    IconButton(
                        onClick = { onContextRequest(message) },
                        modifier = Modifier.size(28.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.MoreVert,
                            contentDescription = "Message actions",
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
            }

            if (message.thinking.isNotEmpty()) {
                Surface(
                    color = MaterialTheme.colorScheme.surfaceContainer,
                    shape = MaterialTheme.shapes.small,
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { showThinking = !showThinking },
                ) {
                    Column(modifier = Modifier.padding(10.dp)) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Icon(
                                    imageVector = AragentIcons.Outlined.Psychology,
                                    contentDescription = null,
                                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                    modifier = Modifier.size(15.dp),
                                )
                                Text(
                                    text = "Thinking (${message.thinking.length} chars)",
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                            Icon(
                                imageVector = if (showThinking) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                        AnimatedVisibility(visible = showThinking) {
                            SelectionContainer {
                                Text(
                                    text = message.thinking,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    modifier = Modifier.padding(top = 6.dp),
                                )
                            }
                        }
                    }
                }
            }

            if (message.text.isNotEmpty()) {
                SelectionContainer {
                    MarkdownText(
                        text = message.text,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }

            AssistantMetricsFooter(message)
        }
    }
}

@Composable
private fun AssistantMetricsFooter(message: ChatMessage) {
    val parts = buildList {
        message.tokensIn?.let { add("in ${formatTokens(it)}") }
        message.tokensOut?.let { add("out ${formatTokens(it)}") }
        message.cacheRead?.takeIf { it > 0L }?.let { add("cache ${formatTokens(it)}") }
        message.cacheWrite?.takeIf { it > 0L }?.let { add("cache miss +${formatTokens(it)}") }
        message.durationMs?.takeIf { it > 0L }?.let {
            add(if (it < 1000L) "${it}ms" else formatDuration(it))
        }
        message.tokensPerSecond?.takeIf { it > 0.0 }?.let { add("%.1f tok/s".format(it)) }
    }
    if (parts.isEmpty()) return
    Text(
        text = parts.joinToString(" · "),
        style = MaterialTheme.typography.labelSmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
    )
}

@Composable
private fun ToolExecutionCard(tool: ToolRun) {
    var expanded by rememberSaveable(tool.id) { mutableStateOf(false) }
    val statusColors = LocalStatusColors.current
    val icon = toolIconFor(tool.name)
    val benign = tool.isBenignSkip()
    val failed = tool.isError && !benign

    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier
            .fillMaxWidth()
            .clickable { expanded = !expanded },
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = icon,
                    contentDescription = null,
                    tint = when {
                        failed -> MaterialTheme.colorScheme.error
                        benign -> MaterialTheme.colorScheme.onSurfaceVariant
                        else -> MaterialTheme.colorScheme.primary
                    },
                    modifier = Modifier.size(17.dp),
                )
                Text(
                    text = tool.name,
                    style = MaterialTheme.typography.labelLarge,
                    color = when {
                        failed -> MaterialTheme.colorScheme.error
                        benign -> MaterialTheme.colorScheme.onSurfaceVariant
                        else -> MaterialTheme.colorScheme.onSurface
                    },
                )
                if (tool.argsSummary.isNotBlank()) {
                    Text(
                        text = tool.argsSummary,
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                } else {
                    Spacer(Modifier.weight(1f))
                }
                when {
                    tool.running -> CircularProgressIndicator(
                        modifier = Modifier.size(15.dp),
                        strokeWidth = 2.dp,
                    )
                    failed -> Icon(
                        imageVector = AragentIcons.Outlined.ErrorOutline,
                        contentDescription = "Failed",
                        tint = MaterialTheme.colorScheme.error,
                        modifier = Modifier.size(16.dp),
                    )
                    benign -> Icon(
                        imageVector = Icons.Outlined.Info,
                        contentDescription = "Interrupted",
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(16.dp),
                    )
                    else -> Icon(
                        imageVector = Icons.Outlined.CheckCircle,
                        contentDescription = "Completed",
                        tint = statusColors.success,
                        modifier = Modifier.size(16.dp),
                    )
                }
                Icon(
                    imageVector = if (expanded) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(16.dp),
                )
            }

            AnimatedVisibility(visible = expanded) {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (tool.args.isNotBlank()) {
                        CodeBlockCard(code = tool.args, language = "args")
                    }
                    if (tool.output.isNotBlank()) {
                        CodeBlockCard(
                            code = tool.output,
                            language = when {
                                benign -> "interrupted"
                                tool.isError -> "stderr"
                                else -> "output"
                            },
                        )
                    }
                }
            }
        }
    }
}

private fun toolIconFor(name: String): ImageVector = when (name.lowercase()) {
    "bash", "shell" -> AragentIcons.Outlined.Terminal
    "read" -> AragentIcons.Outlined.Description
    "write", "edit" -> AragentIcons.Outlined.EditNote
    "grep", "glob", "web_search" -> Icons.Outlined.Search
    "eval" -> AragentIcons.Outlined.Code
    else -> Icons.Outlined.Build
}

@Composable
private fun SubagentsBar(
    subagents: List<SubagentItem>,
    onOpenTranscript: (String) -> Unit,
    onOpenHub: () -> Unit,
) {
    var expanded by rememberSaveable { mutableStateOf(false) }
    val running = subagents.count { it.running }
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        tonalElevation = 1.dp,
        modifier = Modifier
            .fillMaxWidth()
            .clickable { expanded = !expanded },
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(
                    imageVector = AragentIcons.Outlined.Groups,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(16.dp),
                )
                Text("Subagents", style = MaterialTheme.typography.labelLarge)
                Text(
                    text = if (running > 0) "$running running · ${subagents.size}" else "${subagents.size} tracked",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Spacer(Modifier.weight(1f))
                IconButton(
                    onClick = onOpenHub,
                    modifier = Modifier.size(28.dp),
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.Groups,
                        contentDescription = "All subagents",
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(16.dp),
                    )
                }
                Icon(
                    imageVector = if (expanded) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(16.dp),
                )
            }
            AnimatedVisibility(visible = expanded) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    subagents.forEach { subagent ->
                        SubagentRow(
                            subagent = subagent,
                            onOpenTranscript = onOpenTranscript,
                        )
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SubagentsHubSheet(
    subagents: List<SubagentItem>,
    onOpenTranscript: (String) -> Unit,
    onRefresh: () -> Unit,
    onDismiss: () -> Unit,
) {
    var filter by rememberSaveable { mutableStateOf("all") }
    val running = subagents.count { it.running }
    val done = subagents.size - running
    val filtered = remember(subagents, filter) {
        when (filter) {
            "running" -> subagents.filter { it.running }
            "finished" -> subagents.filterNot { it.running }
            else -> subagents
        }
    }
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text("Subagents", style = MaterialTheme.typography.titleMedium)
                Row(verticalAlignment = Alignment.CenterVertically) {
                    IconButton(onClick = onRefresh) {
                        Icon(Icons.Outlined.Refresh, contentDescription = "Refresh subagents")
                    }
                    IconButton(onClick = onDismiss) {
                        Icon(Icons.Outlined.Close, contentDescription = "Close subagents")
                    }
                }
            }
            Row(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                FilterChip(
                    selected = filter == "all",
                    onClick = { filter = "all" },
                    label = { Text("All ${subagents.size}") },
                )
                FilterChip(
                    selected = filter == "running",
                    onClick = { filter = "running" },
                    label = { Text("Running $running") },
                )
                FilterChip(
                    selected = filter == "finished",
                    onClick = { filter = "finished" },
                    label = { Text("Finished $done") },
                )
            }
            if (filtered.isEmpty()) {
                Text(
                    text = if (subagents.isEmpty()) {
                        "No subagents have been spawned in this session."
                    } else {
                        "No subagents match this filter."
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else {
                LazyColumn(
                    modifier = Modifier.heightIn(max = 420.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    items(filtered, key = { it.id }) { subagent ->
                        SubagentRow(
                            subagent = subagent,
                            onOpenTranscript = onOpenTranscript,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun SubagentRow(
    subagent: SubagentItem,
    onOpenTranscript: (String) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable { onOpenTranscript(subagent.id) }
            .padding(vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (subagent.running) {
            CircularProgressIndicator(
                modifier = Modifier.size(13.dp),
                strokeWidth = 2.dp,
            )
        } else {
            Icon(
                imageVector = if (subagent.status == "error") AragentIcons.Outlined.ErrorOutline else Icons.Outlined.CheckCircle,
                contentDescription = null,
                tint = if (subagent.status == "error") {
                    MaterialTheme.colorScheme.error
                } else {
                    LocalStatusColors.current.success
                },
                modifier = Modifier.size(14.dp),
            )
        }
        Text(
            text = subagent.name,
            style = MaterialTheme.typography.labelMedium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            text = subagent.status,
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (subagent.message.isNotBlank()) {
            Text(
                text = subagent.message,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
        } else {
            Spacer(Modifier.weight(1f))
        }
        Icon(
            imageVector = AragentIcons.Outlined.History,
            contentDescription = "Open transcript",
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(14.dp),
        )
    }
}

private data class SessionTreeRow(val entry: SessionTreeEntry, val depth: Int, val index: Int) {
    /** Stable across tree refreshes that only reorder siblings. */
    val rowKey: String get() = "$index:${entry.id}"
}

/** Flattens nested children so parent links can be rebuilt uniformly. */
private fun flattenTreeEntries(entries: List<SessionTreeEntry>): List<SessionTreeEntry> {
    val flat = mutableListOf<SessionTreeEntry>()
    fun visit(entry: SessionTreeEntry, parentId: String?) {
        flat += entry.copy(
            parentId = entry.parentId ?: parentId,
            children = emptyList(),
        )
        entry.children.forEach { child -> visit(child, entry.id) }
    }
    entries.forEach { visit(it, null) }
    return flat
}

/** Depth-first rows (entry + indentation depth) from flat or nested input. */
private fun buildSessionTreeRows(entries: List<SessionTreeEntry>): List<SessionTreeRow> {
    val roots = nestSessionTree(flattenTreeEntries(entries))
    val rows = mutableListOf<SessionTreeRow>()
    var index = 0
    fun visit(entry: SessionTreeEntry, depth: Int) {
        rows += SessionTreeRow(entry, depth, index++)
        entry.children.forEach { child -> visit(child, depth + 1) }
    }
    roots.forEach { visit(it, 0) }
    return rows
}

@OptIn(ExperimentalFoundationApi::class, ExperimentalMaterial3Api::class)
@Composable
private fun SessionTreeSheet(
    entries: List<SessionTreeEntry>,
    loading: Boolean,
    onBranch: (String) -> Unit,
    onFork: (String) -> Unit,
    onRefresh: () -> Unit,
    onDismiss: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var filter by rememberSaveable { mutableStateOf("all") }
    var query by rememberSaveable { mutableStateOf("") }
    val rows = remember(entries) { buildSessionTreeRows(entries) }
    val activeIds = remember(rows) {
        val byId = rows.associateBy { it.entry.id }
        val ids = mutableSetOf<String>()
        rows.filter { it.entry.active }.forEach { row ->
            var current: SessionTreeEntry? = row.entry
            var guard = 0
            while (current != null && guard < 64) {
                ids += current.id
                current = current.parentId?.let { byId[it]?.entry }
                guard += 1
            }
        }
        ids
    }
    val userCount = rows.count { it.entry.role.equals("user", ignoreCase = true) }
    val activeCount = activeIds.size
    val filtered = remember(rows, filter, query, activeIds) {
        val search = query.trim()
        rows.filter { row ->
            val matchesFilter = when (filter) {
                "active" -> row.entry.id in activeIds
                "user" -> row.entry.role.equals("user", ignoreCase = true)
                else -> true
            }
            val matchesQuery = search.isEmpty() ||
                row.entry.label.contains(search, ignoreCase = true) ||
                row.entry.preview.contains(search, ignoreCase = true) ||
                row.entry.id.contains(search, ignoreCase = true)
            matchesFilter && matchesQuery
        }
    }
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheetState) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text("Session tree", style = MaterialTheme.typography.titleMedium)
                Row(verticalAlignment = Alignment.CenterVertically) {
                    IconButton(onClick = onRefresh) {
                        Icon(Icons.Outlined.Refresh, contentDescription = "Refresh session tree")
                    }
                    IconButton(onClick = onDismiss) {
                        Icon(Icons.Outlined.Close, contentDescription = "Close session tree")
                    }
                }
            }
            Row(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                FilterChip(
                    selected = filter == "all",
                    onClick = { filter = "all" },
                    label = { Text("All ${rows.size}") },
                )
                FilterChip(
                    selected = filter == "active",
                    onClick = { filter = "active" },
                    label = { Text("Active $activeCount") },
                )
                FilterChip(
                    selected = filter == "user",
                    onClick = { filter = "user" },
                    label = { Text("User $userCount") },
                )
            }
            OutlinedTextField(
                value = query,
                onValueChange = { query = it },
                modifier = Modifier.fillMaxWidth(),
                singleLine = true,
                placeholder = { Text("Search entries…") },
                leadingIcon = {
                    Icon(
                        imageVector = Icons.Outlined.Search,
                        contentDescription = null,
                        modifier = Modifier.size(18.dp),
                    )
                },
            )
            if (loading) {
                LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
            }
            when {
                filtered.isEmpty() -> Text(
                    text = when {
                        loading -> "Loading branch tree…"
                        entries.isEmpty() -> "No branch tree available for this session."
                        else -> "No entries match this filter."
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                else -> LazyColumn(
                    modifier = Modifier.heightIn(max = 440.dp),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    items(filtered, key = { it.rowKey }) { row ->
                        SessionTreeRowItem(
                            row = row,
                            onBranch = onBranch,
                            onFork = onFork,
                        )
                    }
                }
            }
            Text(
                text = "Tap to branch · long-press to fork",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SessionTreeRowItem(
    row: SessionTreeRow,
    onBranch: (String) -> Unit,
    onFork: (String) -> Unit,
) {
    val entry = row.entry
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .combinedClickable(
                onClick = { onBranch(entry.id) },
                onLongClick = { onFork(entry.id) },
            )
            .padding(
                start = (row.depth * 14).dp,
                top = 6.dp,
                bottom = 6.dp,
                end = 4.dp,
            ),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Icon(
            imageVector = if (entry.children.isEmpty()) {
                AragentIcons.Outlined.Description
            } else {
                AragentIcons.Outlined.CallSplit
            },
            contentDescription = null,
            tint = if (entry.active) {
                MaterialTheme.colorScheme.primary
            } else {
                MaterialTheme.colorScheme.onSurfaceVariant
            },
            modifier = Modifier.size(14.dp),
        )
        Column(modifier = Modifier.weight(1f)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = entry.label.ifBlank { entry.id },
                    style = MaterialTheme.typography.labelMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                if (entry.active) {
                    TreeBadge("active")
                }
                if (entry.active && entry.children.isEmpty()) {
                    TreeBadge("leaf")
                }
            }
            if (entry.preview.isNotBlank() && entry.preview != entry.label) {
                Text(
                    text = entry.preview.replace('\n', ' '),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        Text(
            text = entry.role.orEmpty(),
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
        )
    }
}

@Composable
private fun TreeBadge(text: String) {
    Surface(
        color = MaterialTheme.colorScheme.primaryContainer,
        shape = RoundedCornerShape(4.dp),
    ) {
        Text(
            text = text,
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onPrimaryContainer,
            modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp),
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun TodoTrackerBanner(
    phases: List<RpcTodoPhase>,
    onUpdate: (List<RpcTodoPhase>) -> Unit = {},
) {
    var expanded by rememberSaveable { mutableStateOf(false) }
    var menuTarget by remember { mutableStateOf<Pair<Int, Int>?>(null) }
    var addTaskPhase by remember { mutableStateOf<Int?>(null) }
    var addTaskText by remember { mutableStateOf("") }
    val tasks = phases.flatMap { it.tasks }
    val completed = tasks.count { it.status == "completed" }
    val active = tasks.count { it.status == "in_progress" }
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        tonalElevation = 1.dp,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { expanded = !expanded },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(
                    imageVector = AragentIcons.Outlined.Checklist,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(16.dp),
                )
                Text("Todo", style = MaterialTheme.typography.labelLarge)
                Text(
                    text = buildString {
                        append("$completed/${tasks.size} done")
                        if (active > 0) append(" · $active active")
                        append(" · ${phases.size} phase${if (phases.size == 1) "" else "s"}")
                    },
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                val activeTask = tasks.firstOrNull { it.status == "in_progress" }
                if (!expanded && activeTask != null) {
                    Text(
                        text = activeTask.content,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                } else {
                    Spacer(Modifier.weight(1f))
                }
                Icon(
                    imageVector = if (expanded) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(16.dp),
                )
            }
            AnimatedVisibility(visible = expanded) {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    phases.forEachIndexed { phaseIndex, phase ->
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = phase.name,
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.primary,
                            )
                            TextButton(
                                onClick = {
                                    addTaskText = ""
                                    addTaskPhase = phaseIndex
                                },
                            ) { Text("Add task", style = MaterialTheme.typography.labelSmall) }
                        }
                        phase.tasks.forEachIndexed { taskIndex, task ->
                            TodoTaskRow(
                                task = task,
                                onLongPress = { menuTarget = phaseIndex to taskIndex },
                            )
                        }
                    }
                }
            }
        }
    }

    menuTarget?.let { (phaseIndex, taskIndex) ->
        val task = phases.getOrNull(phaseIndex)?.tasks?.getOrNull(taskIndex)
        if (task != null) {
            AlertDialog(
                onDismissRequest = { menuTarget = null },
                title = { Text("Update task") },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(task.content, style = MaterialTheme.typography.bodyMedium)
                        Text(
                            "Long-press a task to start, complete, drop or remove it.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                },
                confirmButton = {
                    TextButton(
                        onClick = {
                            onUpdate(
                                phases.mapIndexed { pIndex, phase ->
                                    if (pIndex != phaseIndex) {
                                        phase
                                    } else {
                                        phase.copy(
                                            tasks = phase.tasks.mapIndexed { tIndex, item ->
                                                if (tIndex == taskIndex) item.copy(status = "in_progress") else item
                                            },
                                        )
                                    }
                                },
                            )
                            menuTarget = null
                        },
                    ) { Text("Start") }
                },
                dismissButton = {
                    Row {
                        TextButton(
                            onClick = {
                                onUpdate(
                                    phases.mapIndexed { pIndex, phase ->
                                        if (pIndex != phaseIndex) {
                                            phase
                                        } else {
                                            phase.copy(
                                                tasks = phase.tasks.mapIndexed { tIndex, item ->
                                                    if (tIndex == taskIndex) item.copy(status = "completed") else item
                                                },
                                            )
                                        }
                                    },
                                )
                                menuTarget = null
                            },
                        ) { Text("Done") }
                        TextButton(
                            onClick = {
                                onUpdate(
                                    phases.mapIndexed { pIndex, phase ->
                                        if (pIndex != phaseIndex) {
                                            phase
                                        } else {
                                            phase.copy(
                                                tasks = phase.tasks.mapIndexed { tIndex, item ->
                                                    if (tIndex == taskIndex) item.copy(status = "abandoned") else item
                                                },
                                            )
                                        }
                                    },
                                )
                                menuTarget = null
                            },
                        ) { Text("Drop") }
                        TextButton(
                            onClick = {
                                onUpdate(
                                    phases.mapIndexed { pIndex, phase ->
                                        if (pIndex != phaseIndex) {
                                            phase
                                        } else {
                                            phase.copy(
                                                tasks = phase.tasks.filterIndexed { tIndex, _ -> tIndex != taskIndex },
                                            )
                                        }
                                    },
                                )
                                menuTarget = null
                            },
                        ) { Text("Remove") }
                    }
                },
            )
        }
    }

    addTaskPhase?.let { phaseIndex ->
        AlertDialog(
            onDismissRequest = { addTaskPhase = null },
            title = { Text("Add task") },
            text = {
                OutlinedTextField(
                    value = addTaskText,
                    onValueChange = { addTaskText = it },
                    singleLine = true,
                    label = { Text("Task") },
                    modifier = Modifier.fillMaxWidth(),
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        val content = addTaskText.trim()
                        if (content.isNotEmpty()) {
                            onUpdate(
                                phases.mapIndexed { pIndex, phase ->
                                    if (pIndex != phaseIndex) {
                                        phase
                                    } else {
                                        phase.copy(tasks = phase.tasks + RpcTodoItem(content = content))
                                    }
                                },
                            )
                        }
                        addTaskPhase = null
                    },
                    enabled = addTaskText.isNotBlank(),
                ) { Text("Add") }
            },
            dismissButton = {
                TextButton(onClick = { addTaskPhase = null }) { Text("Cancel") }
            },
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun TodoTaskRow(task: RpcTodoItem, onLongPress: () -> Unit = {}) {
    val statusColor = when (task.status) {
        "completed" -> LocalStatusColors.current.success
        "in_progress" -> MaterialTheme.colorScheme.primary
        "blocked" -> MaterialTheme.colorScheme.error
        "abandoned" -> MaterialTheme.colorScheme.onSurfaceVariant
        else -> MaterialTheme.colorScheme.onSurfaceVariant
    }
    Column(verticalArrangement = Arrangement.spacedBy(1.dp)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .combinedClickable(onClick = {}, onLongClick = onLongPress),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            when (task.status) {
                "in_progress" -> CircularProgressIndicator(
                    modifier = Modifier.size(12.dp),
                    strokeWidth = 2.dp,
                )
                "completed" -> Icon(
                    imageVector = Icons.Outlined.CheckCircle,
                    contentDescription = null,
                    tint = statusColor,
                    modifier = Modifier.size(14.dp),
                )
                "blocked" -> Icon(
                    imageVector = AragentIcons.Outlined.ErrorOutline,
                    contentDescription = null,
                    tint = statusColor,
                    modifier = Modifier.size(14.dp),
                )
                "abandoned" -> Icon(
                    imageVector = Icons.Outlined.Close,
                    contentDescription = null,
                    tint = statusColor,
                    modifier = Modifier.size(14.dp),
                )
                else -> Icon(
                    imageVector = Icons.Outlined.CheckCircle,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.35f),
                    modifier = Modifier.size(14.dp),
                )
            }
            Text(
                text = task.content,
                style = MaterialTheme.typography.bodySmall,
                color = if (task.status == "completed") {
                    MaterialTheme.colorScheme.onSurfaceVariant
                } else {
                    MaterialTheme.colorScheme.onSurface
                },
                modifier = Modifier.weight(1f),
            )
            Text(
                text = task.status.replace('_', ' '),
                style = MaterialTheme.typography.labelSmall,
                color = statusColor,
            )
        }
        task.blocker?.takeIf { it.isNotBlank() }?.let { blocker ->
            Text(
                text = "Blocked: $blocker",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.error,
                modifier = Modifier.padding(start = 20.dp),
            )
        }
    }
}

@Composable
private fun RetryBanner(state: ChatUiState, onAbortRetry: () -> Unit) {
    val attempt = state.retryAttempt
    val max = state.retryMaxAttempts
    val label = when {
        attempt == null -> "Waiting to retry"
        max != null -> "Retry attempt $attempt/$max"
        else -> "Retry attempt $attempt"
    }
    Surface(
        color = MaterialTheme.colorScheme.tertiaryContainer,
        contentColor = MaterialTheme.colorScheme.onTertiaryContainer,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.Refresh,
                contentDescription = null,
                modifier = Modifier.size(16.dp),
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(label, style = MaterialTheme.typography.labelLarge)
                state.retryError?.takeIf { it.isNotBlank() }?.let { error ->
                    Text(
                        text = error,
                        style = MaterialTheme.typography.bodySmall,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            TextButton(onClick = onAbortRetry) {
                Text("Abort retry")
            }
        }
    }
}

@Composable
private fun WelcomeInspectorChips(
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

@Composable
private fun AtFileAutocompleteBar(
    suggestions: List<String>,
    onSelect: (String) -> Unit,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        tonalElevation = 4.dp,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(vertical = 4.dp)) {
            suggestions.forEach { path ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { onSelect(path) }
                        .padding(horizontal = 14.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.Description,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.size(15.dp),
                    )
                    Text(
                        text = "@$path",
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@Composable
private fun SlashAutocompleteBar(
    suggestions: List<ChatSlashCommand>,
    onSelect: (ChatSlashCommand) -> Unit,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        tonalElevation = 4.dp,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(vertical = 4.dp)) {
            suggestions.take(5).forEach { command ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { onSelect(command) }
                        .padding(horizontal = 14.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = "/${command.name.removePrefix("/")}",
                        style = MaterialTheme.typography.labelLarge,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.primary,
                    )
                    if (command.description.isNotBlank()) {
                        Text(
                            text = command.description,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    } else {
                        Spacer(Modifier.weight(1f))
                    }
                    command.trailingHint?.takeIf { it.isNotBlank() }?.let { hint ->
                        Text(
                            text = hint,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.primary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.widthIn(max = 140.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun LoadMoreMessagesRow(
    loading: Boolean,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(enabled = enabled && !loading, onClick = onClick)
            .padding(vertical = 8.dp),
        horizontalArrangement = Arrangement.Center,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (loading) {
            CircularProgressIndicator(
                modifier = Modifier.size(14.dp),
                strokeWidth = 2.dp,
            )
            Spacer(Modifier.width(8.dp))
        }
        Text(
            text = if (loading) "Loading messages…" else "Load more messages",
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.primary,
        )
    }
}

@Composable
private fun BashResultCard(bash: ChatTimelineItem.BashResult) {
    var expanded by rememberSaveable(bash.id) { mutableStateOf(false) }
    val statusColors = LocalStatusColors.current
    Surface(
        color = if (bash.isError) {
            MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.25f)
        } else {
            MaterialTheme.colorScheme.surfaceContainer
        },
        shape = MaterialTheme.shapes.small,
        modifier = Modifier
            .fillMaxWidth()
            .clickable { expanded = !expanded },
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = AragentIcons.Outlined.Terminal,
                    contentDescription = null,
                    tint = if (bash.isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(17.dp),
                )
                Text(
                    text = bash.command,
                    style = MaterialTheme.typography.labelLarge,
                    fontFamily = FontFamily.Monospace,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    color = if (bash.isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.weight(1f),
                )
                BashContextBadge(excluded = bash.excludedFromContext)
                when {
                    bash.running -> CircularProgressIndicator(
                        modifier = Modifier.size(15.dp),
                        strokeWidth = 2.dp,
                    )
                    bash.isError -> Icon(
                        imageVector = AragentIcons.Outlined.ErrorOutline,
                        contentDescription = "Bash failed",
                        tint = MaterialTheme.colorScheme.error,
                        modifier = Modifier.size(16.dp),
                    )
                    else -> Icon(
                        imageVector = Icons.Outlined.CheckCircle,
                        contentDescription = "Bash completed",
                        tint = statusColors.success,
                        modifier = Modifier.size(16.dp),
                    )
                }
                bash.exitCode?.let { code ->
                    Text(
                        text = "exit $code",
                        style = MaterialTheme.typography.labelSmall,
                        fontFamily = FontFamily.Monospace,
                        color = if (code == 0) statusColors.success else MaterialTheme.colorScheme.error,
                    )
                }
                Icon(
                    imageVector = if (expanded) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(16.dp),
                )
            }
            AnimatedVisibility(visible = expanded) {
                if (bash.output.isBlank()) {
                    Text(
                        text = if (bash.running) "Running…" else "No output",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    CodeBlockCard(
                        code = bash.output,
                        language = if (bash.isError) "stderr" else "shell",
                    )
                }
            }
        }
    }
}

@Composable
private fun TerminalBashLine(bash: ChatTimelineItem.BashResult) {
    var expanded by rememberSaveable(bash.id) { mutableStateOf(false) }
    Surface(
        color = if (bash.isError) {
            MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.25f)
        } else {
            MaterialTheme.colorScheme.surfaceContainerLowest
        },
        shape = RoundedCornerShape(6.dp),
        modifier = Modifier
            .fillMaxWidth()
            .clickable { expanded = !expanded },
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = if (bash.excludedFromContext) "!!" else "!",
                    style = MaterialTheme.typography.labelSmall,
                    fontFamily = FontFamily.Monospace,
                    fontWeight = FontWeight.Bold,
                    color = if (bash.isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
                )
                Text(
                    text = bash.command,
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                BashContextBadge(excluded = bash.excludedFromContext)
                Text(
                    text = when {
                        bash.running -> "…"
                        bash.exitCode != null -> "exit ${bash.exitCode}"
                        bash.isError -> "ERR"
                        else -> "OK"
                    },
                    style = MaterialTheme.typography.labelSmall,
                    fontFamily = FontFamily.Monospace,
                    color = when {
                        bash.running -> MaterialTheme.colorScheme.primary
                        bash.isError -> MaterialTheme.colorScheme.error
                        else -> LocalStatusColors.current.success
                    },
                )
            }
            AnimatedVisibility(visible = expanded) {
                if (bash.output.isNotBlank()) {
                    CodeBlockCard(
                        code = bash.output,
                        language = if (bash.isError) "stderr" else "shell",
                    )
                }
            }
        }
    }
}

@Composable
private fun BashContextBadge(excluded: Boolean) {
    val colors = MaterialTheme.colorScheme
    Surface(
        color = if (excluded) {
            colors.surfaceContainerHighest.copy(alpha = 0.6f)
        } else {
            colors.primaryContainer.copy(alpha = 0.45f)
        },
        shape = RoundedCornerShape(4.dp),
    ) {
        Text(
            text = if (excluded) "excluded from context" else "in context",
            style = MaterialTheme.typography.labelSmall,
            color = if (excluded) {
                colors.onSurfaceVariant.copy(alpha = 0.6f)
            } else {
                colors.onPrimaryContainer
            },
            maxLines = 1,
            modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp),
        )
    }
}

@Composable
private fun ChatComposerDock(
    draft: String,
    streaming: Boolean,
    terminalMode: Boolean,
    pendingImages: List<PendingImage>,
    queuedCount: Int,
    bashRunning: Boolean,
    ultrathinkActive: Boolean,
    onToggleUltrathink: () -> Unit,
    onAppend32k: () -> Unit,
    onOpenHistory: () -> Unit,
    onInsertBtw: () -> Unit,
    onDraftChange: (String) -> Unit,
    onSend: () -> Unit,
    onSteer: () -> Unit,
    onFollowUp: () -> Unit,
    onAbort: () -> Unit,
    onReplace: () -> Unit,
    onAbortBash: () -> Unit,
    onPickImage: () -> Unit,
    onRemoveImage: (String) -> Unit,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        tonalElevation = 2.dp,
        modifier = Modifier.fillMaxWidth().imePadding(),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(
                    horizontal = if (terminalMode) 8.dp else 12.dp,
                    vertical = if (terminalMode) 5.dp else 8.dp,
                ),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (pendingImages.isNotEmpty()) {
                PendingImagesStrip(
                    images = pendingImages,
                    onRemove = onRemoveImage,
                )
            }
            OutlinedTextField(
                value = draft,
                onValueChange = onDraftChange,
                modifier = Modifier.fillMaxWidth(),
                textStyle = if (terminalMode) {
                    MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace)
                } else {
                    MaterialTheme.typography.bodyMedium
                },
                prefix = if (terminalMode) {
                    {
                        Text(
                            text = "> ",
                            fontFamily = FontFamily.Monospace,
                            color = MaterialTheme.colorScheme.primary,
                        )
                    }
                } else {
                    null
                },
                placeholder = {
                    Text(
                        text = when {
                            streaming -> "Steer running agent…"
                            terminalMode -> "command or prompt…"
                            else -> "Ask agent to inspect, edit, or run…"
                        },
                    )
                },
                shape = RoundedCornerShape(if (terminalMode) 10.dp else 24.dp),
                colors = OutlinedTextFieldDefaults.colors(
                    focusedContainerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
                    unfocusedContainerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
                    unfocusedBorderColor = Color.Transparent,
                ),
                maxLines = if (terminalMode) 4 else 5,
                trailingIcon = if (draft.isNotEmpty()) {
                    {
                        IconButton(onClick = { onDraftChange("") }) {
                            Icon(Icons.Outlined.Close, contentDescription = "Clear")
                        }
                    }
                } else {
                    null
                },
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Row(
                    modifier = Modifier
                        .weight(1f)
                        .horizontalScroll(rememberScrollState()),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    TextButton(
                        onClick = onPickImage,
                        contentPadding = PaddingValues(horizontal = 6.dp, vertical = 0.dp),
                    ) {
                        Icon(
                            imageVector = AragentIcons.Outlined.AddPhotoAlternate,
                            contentDescription = null,
                            modifier = Modifier.size(16.dp),
                        )
                        Spacer(Modifier.width(4.dp))
                        Text("Image", maxLines = 1)
                    }
                    FilterChip(
                        selected = ultrathinkActive,
                        onClick = onToggleUltrathink,
                        label = { Text("ultrathink", maxLines = 1) },
                        modifier = Modifier.height(32.dp),
                    )
                    AssistChip(
                        onClick = onAppend32k,
                        label = { Text("+32k", maxLines = 1) },
                        modifier = Modifier.height(32.dp),
                    )
                    AssistChip(
                        onClick = onOpenHistory,
                        label = { Text("History", maxLines = 1) },
                        modifier = Modifier.height(32.dp),
                    )
                    AssistChip(
                        onClick = onInsertBtw,
                        label = { Text("/btw", maxLines = 1) },
                        modifier = Modifier.height(32.dp),
                    )
                    if (bashRunning) {
                        IconButton(onClick = onAbortBash, modifier = Modifier.size(32.dp)) {
                            Icon(
                                AragentIcons.Outlined.Stop,
                                contentDescription = "Abort bash",
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                    if (streaming) {
                        BadgedBox(
                            badge = {
                                if (queuedCount > 0) {
                                    Badge { Text(queuedCount.toString()) }
                                }
                            },
                        ) {
                            IconButton(onClick = onFollowUp, modifier = Modifier.size(32.dp)) {
                                Icon(
                                    AragentIcons.Outlined.PlaylistAdd,
                                    contentDescription = if (draft.isBlank()) "View queue" else "Queue follow-up",
                                    modifier = Modifier.size(18.dp),
                                )
                            }
                        }
                        IconButton(onClick = onReplace, modifier = Modifier.size(32.dp)) {
                            Icon(
                                AragentIcons.Outlined.EditNote,
                                contentDescription = "Replace running turn",
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                }
                if (streaming) {
                    FilledTonalIconButton(
                        onClick = onSteer,
                        enabled = draft.isNotBlank(),
                        modifier = Modifier.size(40.dp),
                    ) {
                        Icon(Icons.AutoMirrored.Rounded.Send, contentDescription = "Steer")
                    }
                    FilledIconButton(
                        onClick = onAbort,
                        modifier = Modifier.size(40.dp),
                        colors = IconButtonDefaults.filledIconButtonColors(
                            containerColor = MaterialTheme.colorScheme.errorContainer,
                            contentColor = MaterialTheme.colorScheme.onErrorContainer,
                        ),
                    ) {
                        Icon(AragentIcons.Outlined.Stop, contentDescription = "Stop turn")
                    }
                } else {
                    FilledIconButton(
                        onClick = onSend,
                        enabled = draft.isNotBlank(),
                        modifier = Modifier.size(40.dp),
                    ) {
                        Icon(Icons.AutoMirrored.Rounded.Send, contentDescription = "Send")
                    }
                }
            }
        }
    }
}

@Composable
private fun PendingImagesStrip(
    images: List<PendingImage>,
    onRemove: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    Row(
        modifier = modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        images.forEach { image ->
            Surface(
                color = MaterialTheme.colorScheme.surfaceContainerHigh,
                shape = RoundedCornerShape(8.dp),
            ) {
                Row(
                    modifier = Modifier.padding(start = 4.dp, end = 2.dp, top = 2.dp, bottom = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    val thumbnail by produceState<ImageBitmap?>(initialValue = null, image.id) {
                        value = withContext(Dispatchers.Default) {
                            decodeThumbnail(image.dataUrl ?: image.uri)
                        }
                    }
                    val thumb = thumbnail
                    if (thumb != null) {
                        Image(
                            bitmap = thumb,
                            contentDescription = image.fileName ?: "Attached image",
                            contentScale = ContentScale.Crop,
                            modifier = Modifier
                                .size(34.dp)
                                .clip(RoundedCornerShape(5.dp)),
                        )
                    } else {
                        Icon(
                            imageVector = AragentIcons.Outlined.Image,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.primary,
                            modifier = Modifier
                                .padding(start = 4.dp)
                                .size(15.dp),
                        )
                    }
                    Text(
                        text = image.fileName ?: "image",
                        style = MaterialTheme.typography.labelSmall,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.widthIn(max = 120.dp),
                    )
                    IconButton(
                        onClick = { onRemove(image.id) },
                        modifier = Modifier.size(24.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Close,
                            contentDescription = "Remove image",
                            modifier = Modifier.size(14.dp),
                        )
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ModelPickerSheet(
    models: List<ChatModelOption>,
    currentModel: String?,
    onRefresh: () -> Unit,
    onSelect: (ChatModelOption) -> Unit,
    onOpenRouter: () -> Unit,
    onDismiss: () -> Unit,
) {
    var query by rememberSaveable { mutableStateOf("") }
    val filteredModels = remember(models, query) {
        val q = query.trim().lowercase()
        if (q.isEmpty()) {
            models
        } else {
            models.filter { model ->
                model.modelId.lowercase().contains(q) ||
                    model.provider.lowercase().contains(q)
            }
        }
    }

    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text("Select model", style = MaterialTheme.typography.titleMedium)
                Row(
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    IconButton(onClick = onRefresh) {
                        Icon(Icons.Outlined.Refresh, contentDescription = "Refresh models")
                    }
                    TextButton(onClick = onOpenRouter) {
                        Text("Router")
                    }
                }
            }
            if (models.isNotEmpty()) {
                OutlinedTextField(
                    value = query,
                    onValueChange = { query = it },
                    placeholder = { Text("Search model or provider…") },
                    singleLine = true,
                    leadingIcon = {
                        Icon(Icons.Outlined.Search, contentDescription = null, modifier = Modifier.size(18.dp))
                    },
                    trailingIcon = if (query.isNotEmpty()) {
                        {
                            IconButton(onClick = { query = "" }) {
                                Icon(Icons.Outlined.Close, contentDescription = "Clear search")
                            }
                        }
                    } else {
                        null
                    },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            if (models.isEmpty()) {
                Text(
                    text = "No models advertised yet. Ensure the router is running and providers are signed in.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                FilledTonalButton(onClick = onOpenRouter) {
                    Text("Open Router panel")
                }
            } else if (filteredModels.isEmpty()) {
                Text(
                    text = "No matching models.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else {
                LazyColumn(
                    modifier = Modifier.heightIn(max = 360.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    items(filteredModels, key = { it.label }) { model ->
                        val selected = model.label == currentModel
                        Surface(
                            color = if (selected) {
                                MaterialTheme.colorScheme.secondaryContainer
                            } else {
                                MaterialTheme.colorScheme.surfaceContainerLow
                            },
                            shape = MaterialTheme.shapes.small,
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable { onSelect(model) },
                        ) {
                            ListItem(
                                headlineContent = { Text(model.modelId) },
                                supportingContent = { Text(model.provider) },
                                trailingContent = if (selected) {
                                    {
                                        Icon(
                                            imageVector = Icons.Outlined.CheckCircle,
                                            contentDescription = "Active",
                                            tint = MaterialTheme.colorScheme.primary,
                                        )
                                    }
                                } else {
                                    null
                                },
                            )
                        }
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ThinkingLevelSheet(
    current: String?,
    onSelect: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val levels = listOf("off", "minimal", "low", "medium", "high")
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text("Thinking level", style = MaterialTheme.typography.titleMedium)
            Text(
                text = "Controls how much reasoning the model spends before answering.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            levels.forEach { level ->
                FilterChip(
                    selected = current == level,
                    onClick = { onSelect(level) },
                    label = { Text(level.replaceFirstChar { it.uppercase() }) },
                    leadingIcon = if (current == level) {
                        {
                            Icon(
                                imageVector = Icons.Outlined.CheckCircle,
                                contentDescription = null,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    } else {
                        null
                    },
                )
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun StatsSheet(
    state: ChatUiState,
    onRefresh: () -> Unit,
    onCompactNow: (String?) -> Unit,
    onExportHtml: () -> Unit,
    onLoadNextMessagesPage: () -> Unit,
    onLoadFirstMessagesPage: () -> Unit,
    onLoadContextBreakdown: () -> Unit = {},
    onDismiss: () -> Unit,
) {
    val usage = state.contextUsage
    val stats = state.sessionStats
    val messageCount = stats?.totalMessages ?: state.totalMessagesCount
    LaunchedEffect(Unit) { onLoadContextBreakdown() }
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text("Stats & compaction", style = MaterialTheme.typography.titleMedium)
                IconButton(onClick = onRefresh) {
                    Icon(Icons.Outlined.Refresh, contentDescription = "Refresh stats")
                }
            }

            Text("Context usage", style = MaterialTheme.typography.labelLarge)
            if (usage != null) {
                val percent = (usage.fraction * 100f).coerceIn(0f, 100f).toInt()
                Text(
                    text = "${formatTokens(usage.usedTokens)} of ${formatTokens(usage.maxTokens)} tokens ($percent%)",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                LinearProgressIndicator(
                    progress = { usage.fraction },
                    modifier = Modifier.fillMaxWidth(),
                )
                if (usage.message.isNotBlank()) {
                    Text(
                        text = usage.message,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            } else {
                Text(
                    text = "Context usage is not reported by the runtime.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            ContextThresholdBar(
                fraction = usage?.fraction ?: ((state.contextBreakdown?.percent ?: 0f) / 100f),
                tokens = state.contextBreakdown?.totalTokens ?: usage?.usedTokens ?: 0L,
            )

            state.contextBreakdown?.let { breakdown ->
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = "${formatTokens(breakdown.totalTokens)} / " +
                            "${formatTokens(breakdown.contextWindow)} tokens",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Text(
                        text = "${formatTokens(breakdown.freeTokens)} free · " +
                            "${formatTokens(breakdown.autoCompactBuffer)} buffer",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                breakdown.categories.forEach { category ->
                    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = category.label,
                                style = MaterialTheme.typography.labelMedium,
                            )
                            Text(
                                text = "${formatTokens(category.tokens)} · " +
                                    "%.0f%%".format(category.percent),
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        LinearProgressIndicator(
                            progress = { (category.percent / 100f).coerceIn(0f, 1f) },
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }
            }

            if (stats != null) {
                StatRow("Messages", "${stats.totalMessages} (${stats.userMessages} user / ${stats.assistantMessages} assistant)")
                StatRow("Tool calls", stats.toolCalls.toString())
                StatRow("Tokens", "${formatTokens(stats.tokensIn)} in / ${formatTokens(stats.tokensOut)} out")
                StatRow("Cost", formatCost(stats.costUsd))
                StatRow("Duration", formatDuration(stats.durationMs))
            } else {
                Text(
                    text = "No session statistics loaded yet.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            if (state.messagesNextCursor != null || messageCount > 100) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text("Message paging", style = MaterialTheme.typography.labelLarge)
                        Text(
                            text = when {
                                state.streaming || state.compacting ->
                                    "Paging is paused while the agent is running."
                                state.messagesNextCursor != null -> "Browsing paged history."
                                else -> "Load the conversation from the oldest message."
                            },
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    val pagingEnabled =
                        !state.loadingMessagesPage && !state.streaming && !state.compacting
                    if (state.messagesNextCursor != null) {
                        FilledTonalButton(
                            onClick = onLoadNextMessagesPage,
                            enabled = pagingEnabled,
                        ) {
                            Text(if (state.loadingMessagesPage) "Loading…" else "Load next page")
                        }
                    } else {
                        FilledTonalButton(
                            onClick = onLoadFirstMessagesPage,
                            enabled = pagingEnabled,
                        ) {
                            Text(
                                if (state.loadingMessagesPage) {
                                    "Loading…"
                                } else {
                                    "Browse from start (paged)"
                                },
                            )
                        }
                    }
                }
            }

            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))

            FilledTonalButton(
                onClick = { onCompactNow(null) },
                enabled = !state.compacting,
            ) {
                if (state.compacting) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(16.dp),
                        strokeWidth = 2.dp,
                    )
                    Spacer(Modifier.width(8.dp))
                    Text("Compacting…")
                } else {
                    Text("Compact now")
                }
            }

            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                FilledTonalButton(onClick = onExportHtml) {
                    Text("Export HTML")
                }
            }
            state.exportedHtmlPath?.let { path ->
                Text(
                    text = "Saved: $path",
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@Composable
private fun ModeChipRow(
    title: String,
    options: List<String>,
    current: String?,
    onSelect: (String) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(
            text = title,
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            options.forEach { option ->
                FilterChip(
                    selected = current == option,
                    onClick = { onSelect(option) },
                    label = { Text(option) },
                )
            }
        }
    }
}

@Composable
private fun StatRow(label: String, value: String) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Text(
            text = value,
            style = MaterialTheme.typography.bodySmall,
            fontFamily = FontFamily.Monospace,
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun BranchPickerSheet(
    messages: List<BranchMessage>,
    onSelect: (String) -> Unit,
    onRefresh: () -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text("Branch from a message", style = MaterialTheme.typography.titleMedium)
                IconButton(onClick = onRefresh) {
                    Icon(Icons.Outlined.Refresh, contentDescription = "Refresh branch points")
                }
            }
            Text(
                text = "Select a user message to rewind the conversation to that point.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (messages.isEmpty()) {
                Text(
                    text = "No branch points loaded. Tap refresh to load them.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else {
                LazyColumn(
                    modifier = Modifier.heightIn(max = 420.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    items(messages, key = { it.entryId }) { entry ->
                        Surface(
                            color = MaterialTheme.colorScheme.surfaceContainerLow,
                            shape = MaterialTheme.shapes.small,
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable { onSelect(entry.entryId) },
                        ) {
                            ListItem(
                                headlineContent = {
                                    Text(
                                        text = entry.text.ifBlank { "(empty message)" },
                                        maxLines = 2,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                },
                                supportingContent = {
                                    Text(
                                        text = entry.entryId,
                                        style = MaterialTheme.typography.labelSmall,
                                        fontFamily = FontFamily.Monospace,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                },
                            )
                        }
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SubagentTranscriptSheet(
    transcript: SubagentTranscript?,
    loading: Boolean,
    onClose: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onClose) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text("Subagent transcript", style = MaterialTheme.typography.titleMedium)
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    if (loading) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(16.dp),
                            strokeWidth = 2.dp,
                        )
                    }
                    IconButton(onClick = onClose) {
                        Icon(Icons.Outlined.Close, contentDescription = "Close transcript")
                    }
                }
            }
            transcript?.let { item ->
                val label = item.subagentId?.takeIf { it.isNotBlank() }
                    ?: item.sessionFile.takeIf { it.isNotBlank() }
                label?.let {
                    Text(
                        text = it,
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (item.messages.isEmpty()) {
                    Text(
                        text = "No messages in this transcript yet.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    LazyColumn(
                        modifier = Modifier.heightIn(max = 420.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        items(item.messages) { message ->
                            TranscriptMessageRow(message)
                        }
                    }
                }
            }
            if (transcript == null && loading) {
                Text(
                    text = "Loading transcript…",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun TranscriptMessageRow(message: ChatMessage) {
    val advisor = message.customType == "advisor"
    Surface(
        color = if (advisor) {
            MaterialTheme.colorScheme.tertiaryContainer.copy(alpha = 0.4f)
        } else {
            MaterialTheme.colorScheme.surfaceContainerLow
        },
        shape = MaterialTheme.shapes.small,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(10.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = when {
                    advisor -> "Advisor"
                    message.role == "user" -> "User"
                    message.role == "assistant" -> "Assistant"
                    else -> message.role.replaceFirstChar { it.uppercase() }
                },
                style = MaterialTheme.typography.labelSmall,
                color = if (advisor) {
                    MaterialTheme.colorScheme.tertiary
                } else {
                    MaterialTheme.colorScheme.primary
                },
            )
            if (message.thinking.isNotBlank()) {
                Text(
                    text = "Thinking (${message.thinking.length} chars)",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (message.text.isNotBlank()) {
                SelectionContainer {
                    MarkdownText(
                        text = message.text,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        }
    }
}

@Composable
private fun PendingOpenUrlDialog(url: String, onDismiss: () -> Unit) {
    val context = LocalContext.current
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val safeUrl = url.trim()
    if (!isSafeHttpsUrl(safeUrl)) {
        LaunchedEffect(safeUrl) { onDismiss() }
        return
    }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Open external link") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = "The runtime wants to open this URL:",
                    style = MaterialTheme.typography.bodyMedium,
                )
                SelectionContainer {
                    Text(
                        text = safeUrl,
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                    )
                }
            }
        },
        confirmButton = {
            TextButton(
                onClick = {
                    launchCustomTabUrl(context, safeUrl)
                    onDismiss()
                },
            ) {
                Icon(
                    imageVector = AragentIcons.AutoMirrored.Outlined.OpenInNew,
                    contentDescription = null,
                    modifier = Modifier.size(16.dp),
                )
                Spacer(Modifier.width(6.dp))
                Text("Open")
            }
        },
        dismissButton = {
            Row {
                TextButton(
                    onClick = { clipboard.setText(AnnotatedString(safeUrl)) },
                ) {
                    Text("Copy")
                }
                TextButton(onClick = onDismiss) {
                    Text("Close")
                }
            }
        },
    )
}

@Composable
private fun DialogPrompt(
    dialog: ExtensionUiRequest,
    onAnswerConfirmed: (Boolean) -> Unit,
    onAnswerValue: (String) -> Unit,
    onCancel: () -> Unit,
) {
    var input by remember(dialog.id) {
        mutableStateOf(dialog.prefill ?: dialog.default ?: "")
    }
    var selected by remember(dialog.id) {
        mutableStateOf(
            dialog.default?.takeIf { dialog.method == "select" && it in dialog.options },
        )
    }
    val otherOption = dialog.options.firstOrNull { it.startsWith("Other (type your own)") }
    var otherMode by remember(dialog.id) {
        mutableStateOf(selected != null && selected == otherOption)
    }
    var otherInput by remember(dialog.id) {
        mutableStateOf(dialog.prefill.orEmpty())
    }

    val confirm: () -> Unit = {
        when (dialog.method) {
            "confirm" -> onAnswerConfirmed(true)
            "select" -> if (otherMode) {
                otherInput.trim().takeIf { it.isNotEmpty() }?.let(onAnswerValue)
            } else {
                selected?.let(onAnswerValue)
            }
            else -> onAnswerValue(input)
        }
    }
    val canConfirm = when (dialog.method) {
        "select" -> if (otherMode) otherInput.isNotBlank() else selected != null
        "input", "editor" -> input.isNotBlank()
        else -> true
    }

    AlertDialog(
        onDismissRequest = onCancel,
        title = { Text(dialog.title ?: "Agent needs input") },
        text = {
            Column(
                modifier = Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                dialog.message?.let { Text(it, style = MaterialTheme.typography.bodyMedium) }
                when (dialog.method) {
                    "select" -> {
                    dialog.options.forEachIndexed { index, option ->
                        val recommended = option.contains("recommended", ignoreCase = true)
                        val description = optionDescription(dialog.optionDetails.getOrNull(index))
                        val isOther = option == otherOption
                        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            FilterChip(
                                selected = if (isOther) otherMode else selected == option,
                                onClick = {
                                    if (isOther) {
                                        otherMode = true
                                    } else {
                                        otherMode = false
                                        selected = option
                                    }
                                },
                                label = {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                                    ) {
                                        Text(option)
                                        if (recommended) {
                                            Text(
                                                text = "Recommended",
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.primary,
                                            )
                                        }
                                    }
                                },
                            )
                            description?.takeIf { it.isNotBlank() }?.let { hint ->
                                Text(
                                    text = hint,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    modifier = Modifier.padding(start = 8.dp),
                                )
                            }
                        }
                    }
                    if (dialog.method == "select" && otherMode) {
                        OutlinedTextField(
                            value = otherInput,
                            onValueChange = { otherInput = it },
                            modifier = Modifier.fillMaxWidth(),
                            label = { Text("Your answer") },
                            singleLine = true,
                        )
                    }
                    }
                    "input", "editor" -> OutlinedTextField(
                        value = input,
                        onValueChange = { input = it },
                        modifier = Modifier.fillMaxWidth(),
                        label = { Text(if (dialog.method == "editor") "Editor" else "Response") },
                        placeholder = dialog.placeholder?.let { hint ->
                            { Text(hint, style = MaterialTheme.typography.bodySmall) }
                        },
                        minLines = if (dialog.method == "editor") 4 else 1,
                        maxLines = if (dialog.method == "editor") 12 else 4,
                    )
                }
            }
        },
        confirmButton = {
            TextButton(onClick = confirm, enabled = canConfirm) { Text("Confirm") }
        },
        dismissButton = {
            TextButton(onClick = onCancel) { Text("Cancel") }
        },
    )
}

private fun optionDescription(element: JsonElement?): String? =
    (element as? JsonObject)?.get("description")?.jsonPrimitive?.contentOrNull

private fun formatTokens(tokens: Long): String = when {
    tokens >= 1_000_000 -> "%.1fM".format(tokens / 1_000_000.0)
    tokens >= 1_000 -> "%.1fk".format(tokens / 1_000.0)
    else -> tokens.toString()
}

private fun formatCost(cost: Double): String =
    if (cost <= 0.0) "—" else "$" + "%.4f".format(cost)

private fun formatDuration(durationMs: Long): String {
    val seconds = durationMs / 1000
    return if (seconds < 60) "${seconds}s" else "${seconds / 60}m ${seconds % 60}s"
}

private sealed interface ChatRow {
    val key: String

    data class Item(val item: ChatTimelineItem) : ChatRow {
        override val key: String get() = item.key
    }

    data class ReadGroup(val tools: List<ToolRun>) : ChatRow {
        override val key: String get() = "read-group-${tools.first().id}"
    }
}

private fun buildChatRows(timeline: List<ChatTimelineItem>, terminalMode: Boolean): List<ChatRow> {
    if (terminalMode) return timeline.map { ChatRow.Item(it) }
    val rows = mutableListOf<ChatRow>()
    val reads = mutableListOf<ToolRun>()

    fun flush() {
        if (reads.size > 1) {
            rows += ChatRow.ReadGroup(reads.toList())
        } else {
            reads.forEach { rows += ChatRow.Item(ChatTimelineItem.Tool(it)) }
        }
        reads.clear()
    }

    timeline.forEach { item ->
        val tool = (item as? ChatTimelineItem.Tool)?.tool
        if (tool != null && tool.name.equals("read", ignoreCase = true)) {
            reads += tool
        } else {
            flush()
            rows += ChatRow.Item(item)
        }
    }
    flush()
    return rows
}

@Composable
private fun ReadToolGroupCard(tools: List<ToolRun>) {
    var expanded by rememberSaveable(tools.first().id) { mutableStateOf(false) }
    val running = tools.any { it.running }
    val failed = tools.count { it.isError && !it.isBenignSkip() }
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier
            .fillMaxWidth()
            .clickable { expanded = !expanded },
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = AragentIcons.Outlined.Description,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(17.dp),
                )
                Text(
                    text = "Read (${tools.size} files)",
                    style = MaterialTheme.typography.labelLarge,
                )
                Spacer(Modifier.weight(1f))
                if (running) {
                    CircularProgressIndicator(modifier = Modifier.size(15.dp), strokeWidth = 2.dp)
                } else if (failed > 0) {
                    StatusPill(label = "$failed failed", tone = StatusTone.Error)
                } else {
                    Icon(
                        imageVector = Icons.Outlined.CheckCircle,
                        contentDescription = "Completed",
                        tint = LocalStatusColors.current.success,
                        modifier = Modifier.size(16.dp),
                    )
                }
                Icon(
                    imageVector = if (expanded) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(16.dp),
                )
            }
            AnimatedVisibility(visible = expanded) {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    tools.forEach { tool ->
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(
                                text = tool.argsSummary.ifBlank { tool.name },
                                style = MaterialTheme.typography.bodySmall,
                                fontFamily = FontFamily.Monospace,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                            if (tool.output.isNotBlank()) {
                                CodeBlockCard(code = tool.output, language = "output")
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun CompactionDividerCard(card: CompactionCard) {
    var expanded by rememberSaveable(card.tokensBefore, card.pending) { mutableStateOf(false) }
    Surface(
        color = MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.5f),
        shape = MaterialTheme.shapes.small,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clickable(enabled = card.summary != null) { expanded = !expanded }
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (card.pending) {
                    CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp)
                } else {
                    Icon(
                        imageVector = AragentIcons.Outlined.BarChart,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.secondary,
                        modifier = Modifier.size(16.dp),
                    )
                }
                Text(
                    text = if (card.pending) {
                        "Compacting context (${card.action})…"
                    } else {
                        "Context compacted (${card.action})"
                    },
                    style = MaterialTheme.typography.labelMedium,
                )
                Spacer(Modifier.weight(1f))
                if (card.tokensBefore > 0L && !card.pending) {
                    Text(
                        text = "${formatTokens(card.tokensBefore)} → …",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (card.summary != null) {
                    Icon(
                        imageVector = if (expanded) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
            card.error?.let { error ->
                Text(
                    text = error,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }
            AnimatedVisibility(visible = expanded) {
                card.summary?.let { summary ->
                    Text(
                        text = summary,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
    }
}

@Composable
private fun TurnErrorBanner(
    message: ChatMessage,
    onRetry: () -> Unit,
    onDismiss: () -> Unit,
) {
    Surface(
        color = MaterialTheme.colorScheme.errorContainer,
        contentColor = MaterialTheme.colorScheme.onErrorContainer,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                imageVector = AragentIcons.Outlined.ErrorOutline,
                contentDescription = null,
                modifier = Modifier.size(18.dp),
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = when (message.stopReason) {
                        "length" -> "Response truncated"
                        null, "" -> "Turn failed"
                        else -> "Turn ended: ${message.stopReason}"
                    },
                    style = MaterialTheme.typography.labelMedium,
                )
                message.errorMessage?.takeIf { it.isNotBlank() }?.let { error ->
                    Text(
                        text = error,
                        style = MaterialTheme.typography.bodySmall,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            TextButton(onClick = onRetry) { Text("Retry") }
            IconButton(onClick = onDismiss, modifier = Modifier.size(28.dp)) {
                Icon(Icons.Outlined.Close, contentDescription = "Dismiss error", modifier = Modifier.size(16.dp))
            }
        }
    }
}

@Composable
private fun TodoReminderCard(text: String, onDismiss: () -> Unit) {
    Surface(
        color = MaterialTheme.colorScheme.tertiaryContainer,
        contentColor = MaterialTheme.colorScheme.onTertiaryContainer,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(AragentIcons.Outlined.Checklist, contentDescription = null, modifier = Modifier.size(16.dp))
            Text(text = text, style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(1f))
            TextButton(onClick = onDismiss) { Text("Dismiss") }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun QueueSheet(
    steering: List<String>,
    followUp: List<String>,
    onRemoveQueued: (String, Int) -> Unit,
    onRefresh: () -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text("Queued messages", style = MaterialTheme.typography.titleMedium)
                IconButton(onClick = onRefresh) {
                    Icon(Icons.Outlined.Refresh, contentDescription = "Refresh queue")
                }
            }
            if (steering.isEmpty() && followUp.isEmpty()) {
                Text(
                    text = "No queued messages. Use `-> text` to steer or `=> text` to queue a follow-up.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (steering.isNotEmpty()) {
                Text("Steering", style = MaterialTheme.typography.labelLarge)
                steering.forEachIndexed { index, entry ->
                    QueueRow(entry = entry, onRemove = { onRemoveQueued("steering", index) })
                }
            }
            if (followUp.isNotEmpty()) {
                Text("Follow-up", style = MaterialTheme.typography.labelLarge)
                followUp.forEachIndexed { index, entry ->
                    QueueRow(entry = entry, onRemove = { onRemoveQueued("followUp", index) })
                }
            }
        }
    }
}

@Composable
private fun QueueRow(entry: String, onRemove: () -> Unit) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = entry,
                style = MaterialTheme.typography.bodySmall,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            TextButton(onClick = onRemove) { Text("Remove") }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PromptHistorySheet(
    history: List<String>,
    onPick: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    var query by remember { mutableStateOf("") }
    val filtered = remember(history, query) {
        val needle = query.trim()
        if (needle.isEmpty()) history else history.filter { it.contains(needle, ignoreCase = true) }
    }
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text("Prompt history", style = MaterialTheme.typography.titleMedium)
            OutlinedTextField(
                value = query,
                onValueChange = { query = it },
                singleLine = true,
                label = { Text("Search prompts") },
                modifier = Modifier.fillMaxWidth(),
            )
            LazyColumn(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = 360.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                items(filtered, key = { it }) { prompt ->
                    Surface(
                        color = MaterialTheme.colorScheme.surfaceContainer,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { onPick(prompt) },
                    ) {
                        Text(
                            text = prompt,
                            style = MaterialTheme.typography.bodySmall,
                            maxLines = 3,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                        )
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun CopySheet(
    message: ChatMessage,
    allMessages: List<ChatMessage>,
    bashOutput: String?,
    onDismiss: () -> Unit,
) {
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val options = remember(message, allMessages, bashOutput) {
        buildCopyOptions(message, allMessages, bashOutput)
    }
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text("Copy…", style = MaterialTheme.typography.titleMedium)
            options.forEach { option ->
                TextButton(
                    onClick = {
                        clipboard.setText(AnnotatedString(option.text))
                        onDismiss()
                    },
                    enabled = option.text.isNotBlank(),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(option.label, modifier = Modifier.fillMaxWidth())
                }
            }
        }
    }
}

private data class CopyOption(val label: String, val text: String)

private fun buildCopyOptions(
    message: ChatMessage,
    allMessages: List<ChatMessage>,
    bashOutput: String?,
): List<CopyOption> {
    val codeBlocks = Regex("```[^\\n]*\\n([\\s\\S]*?)```")
        .findAll(message.text)
        .joinToString("\n\n") { it.groupValues[1].trimEnd() }
    val quotes = message.text.lines()
        .filter { it.trimStart().startsWith(">") }
        .joinToString("\n") { it.trimStart().removePrefix(">").trim() }
    val transcript = allMessages.joinToString("\n\n") { "${it.role}: ${it.text}" }
    return listOf(
        CopyOption("Full response", message.text),
        CopyOption("Code blocks", codeBlocks),
        CopyOption("Quotes", quotes),
        CopyOption("Whole conversation", transcript),
        CopyOption("Last bash output", bashOutput.orEmpty()),
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun BtwSheet(
    ask: BtwAsk,
    onAsk: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    var question by remember(ask.question) { mutableStateOf(ask.question) }
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text("Side question", style = MaterialTheme.typography.titleMedium)
            Text(
                text = "Uses the current session context without adding to the transcript.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            OutlinedTextField(
                value = question,
                onValueChange = { question = it },
                label = { Text("Question") },
                minLines = 2,
                maxLines = 5,
                modifier = Modifier.fillMaxWidth(),
            )
            FilledTonalButton(
                onClick = { onAsk(question) },
                enabled = question.isNotBlank() && !ask.loading,
            ) {
                Text(if (ask.loading) "Asking…" else "Ask")
            }
            ask.error?.let { error ->
                ErrorBannerCard(errorText = error, onDismiss = {})
            }
            ask.answer?.let { answer ->
                SelectionContainer {
                    Text(answer, style = MaterialTheme.typography.bodyMedium)
                }
            }
            ask.usage?.takeIf { it.isNotBlank() }?.let { usage ->
                Text(
                    text = usage,
                    style = MaterialTheme.typography.labelSmall,
                    fontFamily = FontFamily.Monospace,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun ContextThresholdBar(fraction: Float, tokens: Long) {
    val clamped = fraction.coerceIn(0f, 1f)
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        LinearProgressIndicator(
            progress = { clamped },
            modifier = Modifier.fillMaxWidth(),
        )
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            listOf(
                Triple(50, 150_000L, "50% / 150k"),
                Triple(70, 270_000L, "70% / 270k"),
                Triple(90, 500_000L, "90% / 500k"),
            ).forEach { (percent, tokenLimit, label) ->
                val reached = clamped * 100f >= percent || tokens >= tokenLimit
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelSmall,
                    color = if (reached) {
                        MaterialTheme.colorScheme.error
                    } else {
                        MaterialTheme.colorScheme.onSurfaceVariant
                    },
                )
            }
        }
    }
}

private const val MAX_IMAGE_BYTES = 2 * 1024 * 1024

private data class ImagePayload(
    val mimeType: String,
    val fileName: String?,
    val dataUrl: String,
)

private fun readImagePayload(context: Context, uri: Uri): Result<ImagePayload> = runCatching {
    val resolver = context.contentResolver
    val mimeType = resolver.getType(uri) ?: "image/jpeg"
    val fileName = runCatching {
        resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) cursor.getString(0) else null
        }
    }.getOrNull()
    val bytes = resolver.openInputStream(uri)?.use { input ->
        readAtMost(input, MAX_IMAGE_BYTES + 1)
    } ?: error("Unable to open image")
    if (bytes.isEmpty()) error("Image is empty")
    if (bytes.size > MAX_IMAGE_BYTES) error("Image exceeds the 2 MB limit")
    val encoded = Base64.encodeToString(bytes, Base64.NO_WRAP)
    ImagePayload(
        mimeType = mimeType,
        fileName = fileName,
        dataUrl = "data:$mimeType;base64,$encoded",
    )
}

private fun readAtMost(input: InputStream, maxBytes: Int): ByteArray {
    val output = ByteArrayOutputStream()
    val buffer = ByteArray(8 * 1024)
    var total = 0
    while (total < maxBytes) {
        val read = input.read(buffer)
        if (read < 0) break
        val toWrite = minOf(read, maxBytes - total)
        output.write(buffer, 0, toWrite)
        total += toWrite
    }
    return output.toByteArray()
}

private fun decodeThumbnail(dataUrl: String): ImageBitmap? = runCatching {
    val encoded = dataUrl.substringAfter("base64,", dataUrl)
    val bytes = Base64.decode(encoded, Base64.DEFAULT)
    if (bytes.isEmpty()) return@runCatching null
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    var sample = 1
    while (bounds.outWidth / sample > 96 || bounds.outHeight / sample > 96) {
        sample *= 2
    }
    val options = BitmapFactory.Options().apply { inSampleSize = sample }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)?.asImageBitmap()
}.getOrNull()
