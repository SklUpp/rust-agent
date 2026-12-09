package dev.aragent.app

import dev.aragent.core.data.rpc.InspectorSection
import dev.aragent.core.ui.AragentIcons

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.remember
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import java.io.File
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.navigation.NavDestination.Companion.hierarchy
import androidx.navigation.NavGraph.Companion.findStartDestination
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.feature.chat.ChatScreen
import dev.aragent.feature.chat.ChatViewModel
import dev.aragent.feature.projects.ProjectsScreen
import dev.aragent.feature.projects.ProjectsViewModel
import dev.aragent.feature.router.RouterScreen
import dev.aragent.feature.router.RouterViewModel
import dev.aragent.feature.sessions.SessionsScreen
import dev.aragent.feature.sessions.SessionsViewModel

sealed class Route(
    val route: String,
    val label: String,
    val selectedIcon: ImageVector,
    val unselectedIcon: ImageVector,
) {
    data object Chat : Route("chat", "Chat", AragentIcons.AutoMirrored.Filled.Chat, AragentIcons.AutoMirrored.Outlined.Chat)
    data object Projects : Route("projects", "Projects", AragentIcons.Filled.Folder, AragentIcons.Outlined.Folder)
    data object Sessions : Route("sessions", "Sessions", AragentIcons.Filled.History, AragentIcons.Outlined.History)
    data object Router : Route("router", "Router", AragentIcons.Filled.Router, AragentIcons.Outlined.Router)
}

private val routes = listOf(Route.Chat, Route.Projects, Route.Sessions, Route.Router)

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun AppNavHost(
    connection: AgentConnection,
    factory: AppViewModelFactory,
) {
    val navController = rememberNavController()
    val backStack by navController.currentBackStackEntryAsState()
    val destination = backStack?.destination
    val currentRoute = routes.firstOrNull { route ->
        destination?.hierarchy?.any { it.route == route.route } == true
    } ?: Route.Chat

    val bootstrapError by connection.bootstrapError.collectAsState()
    val activeWorkspace by connection.activeWorkspace.collectAsState()
    val serviceConnected by connection.serviceConnected.collectAsState()
    val approvalMode by connection.approvalMode.collectAsState()
    var showSettings by remember { mutableStateOf(false) }
    var settingsInitialTab by remember { mutableStateOf<String?>(null) }
    var settingsInspectorSection by remember { mutableStateOf<InspectorSection?>(null) }
    var showTitlePicker by remember { mutableStateOf(false) }
    var settingsCatalog by remember { mutableStateOf<JsonElement?>(null) }
    var settingsLoading by remember { mutableStateOf(false) }
    var catalogGeneration by remember { mutableStateOf(0L) }
    var catalogLoadJob by remember { mutableStateOf<Job?>(null) }
    var blobGcResult by remember { mutableStateOf<JsonElement?>(null) }
    var blobGcLoading by remember { mutableStateOf(false) }
    val settingsScope = rememberCoroutineScope()
    val configDirPath = connection.sessionsDir.parentFile?.absolutePath.orEmpty()

    val chatVm: ChatViewModel = viewModel(factory = factory)
    val projectsVm: ProjectsViewModel = viewModel(factory = factory)
    val sessionsVm: SessionsViewModel = viewModel(factory = factory)
    val routerVm: RouterViewModel = viewModel(factory = factory)

    val chatState by chatVm.state.collectAsState()
    val projectsState by projectsVm.state.collectAsState()
    val routerState by routerVm.state.collectAsState()
    val themeMode by connection.themeMode.collectAsState()

    LaunchedEffect(activeWorkspace.absolutePath) {
        chatVm.loadInspector()
    }

    LaunchedEffect(sessionsVm, chatVm, navController) {
        sessionsVm.onSessionActivated = { cwd: String? ->
            val target = cwd?.trim()?.takeIf { it.isNotEmpty() }?.let { raw ->
                runCatching { File(raw).canonicalFile }.getOrNull()
                    ?.takeIf { it.isDirectory && it.canRead() }
            }
            val current = connection.activeWorkspace.value
            val sameWorkspace = target != null && runCatching {
                target.canonicalPath == current.canonicalPath
            }.getOrDefault(false)
            val sessionId = sessionsVm.state.value.sessionFile
                ?.let { path -> File(path).name.removeSuffix(".jsonl") }
                ?.takeIf { it.isNotBlank() }
            connection.attributeSession(
                sessionId,
                target?.absolutePath ?: current.absolutePath,
            )
            if (target != null && !sameWorkspace) {
                connection.switchWorkspace(
                    target,
                    sessionId = sessionId,
                    recordPreviousSession = false,
                )
            }
            chatVm.refresh()
            navController.navigate(Route.Chat.route) {
                popUpTo(navController.graph.findStartDestination().id) { saveState = true }
                launchSingleTop = true
                restoreState = true
            }
        }
    }

    fun navigateTo(route: Route) {
        navController.navigate(route.route) {
            popUpTo(navController.graph.findStartDestination().id) { saveState = true }
            launchSingleTop = true
            restoreState = true
        }
    }

    fun reloadSettingsCatalog() {
        catalogGeneration += 1L
        val generation = catalogGeneration
        val workspace = activeWorkspace.absolutePath
        catalogLoadJob?.cancel()
        settingsLoading = true
        catalogLoadJob = settingsScope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching {
                    Json.parseToJsonElement(connection.getSettingsCatalog(workspace, configDirPath))
                }
            }
            if (generation != catalogGeneration ||
                workspace != activeWorkspace.absolutePath
            ) {
                return@launch
            }
            settingsLoading = false
            result.getOrNull()?.let { settingsCatalog = it }
        }
    }

    LaunchedEffect(activeWorkspace.absolutePath) {
        catalogGeneration += 1L
        catalogLoadJob?.cancel()
        catalogLoadJob = null
        settingsCatalog = null
        if (showSettings) {
            reloadSettingsCatalog()
        } else {
            settingsLoading = false
        }
    }

    fun applySetting(path: String, valueJson: String) {
        settingsScope.launch {
            val workspace = activeWorkspace.absolutePath
            withContext(Dispatchers.IO) {
                connection.setSetting(workspace, configDirPath, path, valueJson)
            }
            reloadSettingsCatalog()
        }
    }

    fun runBlobGc(apply: Boolean) {
        blobGcLoading = true
        settingsScope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching {
                    Json.parseToJsonElement(
                        connection.runBlobGc(connection.sessionsDir.absolutePath, apply),
                    )
                }
            }
            blobGcResult = result.getOrNull()
            blobGcLoading = false
        }
    }

    BoxWithConstraints(modifier = Modifier.fillMaxSize()) {
        val imeVisible = WindowInsets.ime.getBottom(LocalDensity.current) > 0
        val compact = maxWidth < 600.dp
        Scaffold(
            topBar = {
                TopAppBar(
                    colors = TopAppBarDefaults.topAppBarColors(
                        containerColor = MaterialTheme.colorScheme.surfaceContainer,
                    ),
                    title = {
                        Column(verticalArrangement = Arrangement.spacedBy(1.dp)) {
                            Text(
                                text = currentRoute.label,
                                style = MaterialTheme.typography.titleLarge,
                            )
                            Text(
                                text = buildString {
                                    append(activeWorkspace.name)
                                    chatState.currentModel?.let {
                                        append(" · ")
                                        append(it.substringAfter('/'))
                                    }
                                },
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.clickable { showTitlePicker = true },
                            )
                        }
                    },
                    actions = {
                        IconButton(onClick = {
                            settingsInitialTab = null
                            settingsInspectorSection = null
                            showSettings = true
                            if (settingsCatalog == null) reloadSettingsCatalog()
                        }) {
                            Icon(
                                imageVector = AragentIcons.Outlined.Tune,
                                contentDescription = "Agent settings",
                            )
                        }
                        if (currentRoute != Route.Router) {
                        FilledTonalButton(
                            onClick = {
                                if (serviceConnected) connection.stopAgent() else connection.startOrRestartAgent()
                            },
                            contentPadding = PaddingValues(horizontal = 10.dp, vertical = 0.dp),
                            modifier = Modifier
                                .padding(end = 8.dp)
                                .heightIn(min = 34.dp),
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(8.dp)
                                    .clip(CircleShape)
                                    .background(
                                        if (serviceConnected) {
                                            MaterialTheme.colorScheme.tertiary
                                        } else {
                                            MaterialTheme.colorScheme.outline
                                        },
                                    ),
                            )
                            Spacer(Modifier.width(6.dp))
                            Icon(
                                imageVector = if (serviceConnected) AragentIcons.Outlined.Stop else Icons.Outlined.PlayArrow,
                                contentDescription = null,
                                modifier = Modifier.size(15.dp),
                            )
                            Spacer(Modifier.width(4.dp))
                            Text(if (serviceConnected) "Stop" else "Start")
                        }
                        }
                    },
                )
            },
            bottomBar = {
                if (compact && !imeVisible) {
                    NavigationBar {
                        routes.forEach { route ->
                            val selected = currentRoute == route
                            NavigationBarItem(
                                selected = selected,
                                onClick = { navigateTo(route) },
                                icon = {
                                    RouteNavIcon(
                                        route = route,
                                        selected = selected,
                                        chatStreaming = chatState.streaming,
                                        routerRunning = routerState.running,
                                        routerError = routerState.error != null,
                                    )
                                },
                                label = { Text(route.label) },
                            )
                        }
                    }
                }
            },
        ) { padding ->
            Row(modifier = Modifier.padding(padding).consumeWindowInsets(padding).fillMaxSize()) {
                if (!compact) {
                    NavigationRail(modifier = Modifier.fillMaxHeight()) {
                        routes.forEach { route ->
                            val selected = currentRoute == route
                            NavigationRailItem(
                                selected = selected,
                                onClick = { navigateTo(route) },
                                icon = {
                                    RouteNavIcon(
                                        route = route,
                                        selected = selected,
                                        chatStreaming = chatState.streaming,
                                        routerRunning = routerState.running,
                                        routerError = routerState.error != null,
                                    )
                                },
                                label = { Text(route.label) },
                            )
                        }
                    }
                }
                Column(modifier = Modifier.weight(1f).fillMaxSize()) {
                    bootstrapError?.let { error ->
                        ErrorBannerCard(
                            errorText = error,
                            onDismiss = { connection.dismissBootstrapError() },
                            actionLabel = "Open Router",
                            onAction = { navigateTo(Route.Router) },
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                        )
                    }
                    NavHost(
                        navController = navController,
                        startDestination = Route.Chat.route,
                        modifier = Modifier.weight(1f),
                    ) {
                        composable(Route.Chat.route) {
                            ChatScreen(
                                state = chatState,
                                workspaceName = activeWorkspace.name,
                                onSend = chatVm::submit,
                                onSteer = chatVm::steer,
                                onAbort = chatVm::abort,
                                onSelectModel = chatVm::selectModel,
                                onRefreshModels = chatVm::loadModels,
                                onOpenProjects = { navigateTo(Route.Projects) },
                                onOpenRouter = { navigateTo(Route.Router) },
                                onAnswerConfirmed = chatVm::answerDialog,
                                onAnswerValue = chatVm::answerDialogValue,
                                onCancelDialog = chatVm::cancelDialog,
                                onDismissError = chatVm::dismissError,
                                onDismissNotice = chatVm::dismissNotice,
                                onFollowUp = chatVm::followUp,
                                onOpenSettings = {
                                    settingsInitialTab = null
                                    settingsInspectorSection = null
                                    showSettings = true
                                },
                                onOpenInspector = { section ->
                                    settingsInitialTab = "inspector"
                                    settingsInspectorSection = section
                                    showSettings = true
                                },
                                onForkSession = { sessionsVm.forkActiveSession() },
                                onForkEntry = { entryId -> chatVm.forkSession(entryId) },
                                onAttachImage = { uri, mime, name, dataUrl ->
                                    chatVm.attachImage(uri, mime, name, dataUrl)
                                },
                                onRemoveImage = chatVm::removeImage,
                                onAbortBash = chatVm::abortBash,
                                onSetThinkingLevel = chatVm::setThinkingLevel,
                                onToggleAutoCompaction = chatVm::toggleAutoCompaction,
                                onCompactNow = { instructions -> chatVm.compactNow(instructions) },
                                onLoadStats = chatVm::loadStats,
                                onExportHtml = { chatVm.exportHtml() },
                                onClearStats = chatVm::clearStats,
                                onSetSubagentSubscription = chatVm::setSubagentSubscription,
                                onSetFastMode = chatVm::setFastMode,
                                onSetAutoRetry = chatVm::setAutoRetry,
                                onAbortRetry = chatVm::abortRetry,
                                onSetSteeringMode = chatVm::setSteeringMode,
                                onSetFollowUpMode = chatVm::setFollowUpMode,
                                onSetInterruptMode = chatVm::setInterruptMode,
                                onLoadAdvisorStatus = chatVm::loadAdvisorStatus,
                                onLoadBranchMessages = chatVm::loadBranchMessages,
                                onBranchTo = chatVm::branchTo,
                                onBranchFromMessage = chatVm::branchFromMessage,
                                onConsumePendingComposerAppend = chatVm::consumePendingComposerAppend,
                                onConsumeBranchPickerRequest = chatVm::consumeBranchPickerRequest,
                                onOpenSubagentTranscript = chatVm::openSubagentTranscript,
                                onCloseSubagentTranscript = chatVm::closeSubagentTranscript,
                                onDismissOpenUrl = chatVm::dismissOpenUrl,
                                onAbortAndPrompt = chatVm::abortAndPrompt,
                                onLoadNextMessagesPage = { chatVm.loadNextMessagesPage() },
                                onLoadFirstMessagesPage = { chatVm.loadMessagesPage() },
                                onOpenModelPicker = { if (chatState.availableModels.isEmpty()) chatVm.loadModels() },
                                onRetryTurn = chatVm::retryLastTurn,
                                onDismissTurnError = chatVm::dismissTurnError,
                                onUpdateTodos = chatVm::setTodos,
                                onDismissTodoReminder = chatVm::dismissTodoReminder,
                                onRemoveQueued = chatVm::removeQueued,
                                onLoadQueue = chatVm::refreshQueue,
                                onLoadContextBreakdown = chatVm::loadContextBreakdown,
                                onAskBtw = chatVm::askBtw,
                                onDismissBtw = chatVm::dismissBtw,
                                onRefreshSubagents = chatVm::loadSubagents,
                                onLoadSessionTree = chatVm::loadSessionTree,
                                onConsumeTreeSheetRequest = chatVm::consumeSessionTreeRequest,
                                onConsumeInspectorRequest = chatVm::consumeInspectorRequest,
                                onConsumeStatsSheetRequest = chatVm::consumeStatsSheetRequest,
                                workspaceRoot = activeWorkspace.absolutePath,
                            )
                        }
                        composable(Route.Projects.route) {
                            ProjectsScreen(
                                state = projectsState,
                                activeWorkspace = activeWorkspace,
                                onImport = projectsVm::importTree,
                                onCreateWorkspace = projectsVm::createWorkspace,
                                onOpenLocalPath = projectsVm::openLocalPath,
                                onSelect = projectsVm::select,
                                onOpenFile = projectsVm::openFile,
                                onClearPreview = projectsVm::clearPreview,
                                onExport = projectsVm::exportPreview,
                                onRefresh = projectsVm::refresh,
                                onOpenChat = { navigateTo(Route.Chat) },
                                onDismissError = projectsVm::dismissError,
                                onDismissStatus = projectsVm::dismissStatus,
                                onAskAboutPath = { path ->
                                    chatVm.insertComposerText("@$path ")
                                    navigateTo(Route.Chat)
                                },
                            )
                        }
                        composable(Route.Sessions.route) {
                            val sessionsState by sessionsVm.state.collectAsState()
                            androidx.compose.runtime.LaunchedEffect(activeWorkspace.absolutePath) {
                                sessionsVm.setActiveWorkspacePath(activeWorkspace.absolutePath)
                            }
                            SessionsScreen(
                                state = sessionsState,
                                onNewSession = sessionsVm::newSession,
                                onSwitchSession = sessionsVm::switchSession,
                                onSetModel = sessionsVm::setModel,
                                onBranch = sessionsVm::branch,
                                onRefresh = sessionsVm::refresh,
                                onLoadModels = sessionsVm::loadModels,
                                onSelectSession = sessionsVm::selectSession,
                                onResumeSelected = sessionsVm::resumeSelectedSession,
                                onForkSelected = sessionsVm::forkSelectedSession,
                                onOpenChat = {
                                    chatVm.refresh()
                                    navigateTo(Route.Chat)
                                },
                                onDismissError = sessionsVm::dismissError,
                                onDismissStatus = sessionsVm::dismissStatus,
                                onRenameSession = sessionsVm::renameSession,
                                onDeleteSession = sessionsVm::deleteSession,
                                onExportHtml = { sessionsVm.exportHtml() },
                                onCompactSession = { sessionsVm.compactSession() },
                                onToggleWorkspaceFilter = sessionsVm::setFilterByWorkspace,
                                onHandoff = { instructions -> sessionsVm.handoff(instructions) },
                                onSearchQueryChange = sessionsVm::setSearchQuery,
                                onTogglePin = sessionsVm::togglePin,
                                onMoveSession = sessionsVm::moveActiveSession,
                                onExportZip = sessionsVm::exportZip,
                            )
                        }
                        composable(Route.Router.route) {
                            val managementKey = remember { connection.managementSecret() }
                            RouterScreen(
                                state = routerState,
                                managementKey = managementKey,
                                onStart = { routerVm.start(connection.routerConfigJson()) },
                                onStop = routerVm::stop,
                                onRefresh = routerVm::refresh,
                                onDismissError = routerVm::dismissError,
                            )
                        }
                    }
                }
            }
        }
    }
    if (showTitlePicker) {
        ModalBottomSheet(onDismissRequest = { showTitlePicker = false }) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = 520.dp)
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 16.dp)
                    .padding(bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text("Workspace", style = MaterialTheme.typography.titleSmall)
                Text(
                    text = activeWorkspace.absolutePath,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                projectsState.projects.forEach { project ->
                    TextButton(
                        onClick = {
                            showTitlePicker = false
                            connection.switchWorkspace(project)
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(
                            text = if (project.absolutePath == activeWorkspace.absolutePath) {
                                "${project.name} (active)"
                            } else {
                                project.name
                            },
                            modifier = Modifier.fillMaxWidth(),
                            maxLines = 1,
                        )
                    }
                }
                TextButton(
                    onClick = {
                        showTitlePicker = false
                        navigateTo(Route.Projects)
                    },
                    modifier = Modifier.fillMaxWidth(),
                ) { Text("Manage workspaces…", modifier = Modifier.fillMaxWidth()) }

                Text(
                    text = "Model",
                    style = MaterialTheme.typography.titleSmall,
                    modifier = Modifier.padding(top = 10.dp),
                )
                chatState.availableModels.forEach { option ->
                    TextButton(
                        onClick = {
                            showTitlePicker = false
                            chatVm.selectModel(option.provider, option.modelId)
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(
                            text = if (option.label == chatState.currentModel) {
                                "${option.label} (active)"
                            } else {
                                option.label
                            },
                            modifier = Modifier.fillMaxWidth(),
                            maxLines = 1,
                        )
                    }
                }
                if (chatState.availableModels.isEmpty()) {
                    TextButton(
                        onClick = {
                            showTitlePicker = false
                            chatVm.loadModels()
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) { Text("Load models…", modifier = Modifier.fillMaxWidth()) }
                }
            }
        }
    }

    if (showSettings) {
        AgentSettingsSheet(
            approvalMode = approvalMode,
            serviceConnected = serviceConnected,
            diagnosticsProvider = connection::runtimeDiagnostics,
            onSelectApprovalMode = connection::setApprovalMode,
            onRestartAgent = {
                showSettings = false
                settingsInitialTab = null
                settingsInspectorSection = null
                connection.startOrRestartAgent()
            },
            onDismiss = {
                showSettings = false
                settingsInitialTab = null
                settingsInspectorSection = null
            },
            fastModeEnabled = chatState.fastModeEnabled,
            autoRetryEnabled = chatState.autoRetry,
            autoCompactionEnabled = chatState.autoCompaction,
            steeringMode = chatState.steeringMode ?: "one-at-a-time",
            followUpMode = chatState.followUpMode ?: "one-at-a-time",
            interruptMode = chatState.interruptMode ?: "wait",
            subagentSubscription = chatState.subagentSubscription ?: "progress",
            onSetSubagentSubscription = chatVm::setSubagentSubscription,
            onToggleFastMode = chatVm::setFastMode,
            onToggleAutoRetry = chatVm::setAutoRetry,
            onToggleAutoCompaction = chatVm::toggleAutoCompaction,
            onSetSteeringMode = chatVm::setSteeringMode,
            onSetFollowUpMode = chatVm::setFollowUpMode,
            onSetInterruptMode = chatVm::setInterruptMode,
            advisorConfigured = chatState.advisorConfigured,
            advisorStatus = chatState.advisorStatus,
            onLoadAdvisorStatus = chatVm::loadAdvisorStatus,
            themeMode = themeMode,
            onSelectThemeMode = connection::setThemeMode,
            settingsCatalog = settingsCatalog,
            settingsLoading = settingsLoading,
            onLoadSettings = { reloadSettingsCatalog() },
            onSetSetting = { path, value -> applySetting(path, value) },
            blobGcResult = blobGcResult,
            blobGcLoading = blobGcLoading,
            onRunBlobGc = { apply -> runBlobGc(apply) },
            initialTab = settingsInitialTab,
            initialInspectorSection = settingsInspectorSection,
            inspector = chatState.inspector,
            mcpBusyServers = chatState.mcpBusyServers,
            mcpErrors = chatState.mcpErrors,
            onRefreshInspector = chatVm::loadInspector,
            onMcpLogin = chatVm::mcpLogin,
            onMcpLogout = chatVm::mcpLogout,
        )
    }
}

@Composable
private fun RouteNavIcon(
    route: Route,
    selected: Boolean,
    chatStreaming: Boolean,
    routerRunning: Boolean,
    routerError: Boolean,
) {
    val icon = if (selected) route.selectedIcon else route.unselectedIcon
    val showBadge = when (route) {
        Route.Chat -> chatStreaming
        Route.Router -> routerError || routerRunning
        else -> false
    }
    if (showBadge) {
        BadgedBox(
            badge = {
                Badge(
                    containerColor = when {
                        route == Route.Router && routerError -> MaterialTheme.colorScheme.error
                        else -> MaterialTheme.colorScheme.primary
                    },
                )
            },
        ) {
            Icon(imageVector = icon, contentDescription = route.label)
        }
    } else {
        Icon(imageVector = icon, contentDescription = route.label)
    }
}
