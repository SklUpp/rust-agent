package dev.aragent.app

import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.adaptive.currentWindowAdaptiveInfoV2
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteScaffold
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteScaffoldDefaults
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteType
import androidx.compose.material3.adaptive.navigationsuite.rememberNavigationSuiteScaffoldState
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.navigation.NavDestination.Companion.hierarchy
import androidx.navigation.NavGraph.Companion.findStartDestination
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import androidx.navigation.navDeepLink
import dev.aragent.core.chatui.ChatModelOption
import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.data.rpc.InspectorSection
import dev.aragent.core.data.rpc.envelopeError
import dev.aragent.core.data.rpc.isErrorEnvelope
import dev.aragent.core.routerui.RouterScreen
import dev.aragent.core.ui.ActionRow
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.AragentSpacingTokens
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.ListRowItem
import dev.aragent.core.ui.LocalAragentColors
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.StatusDot
import dev.aragent.feature.chat.ChatScreen
import dev.aragent.feature.chat.ChatViewModel
import dev.aragent.feature.projects.ProjectsScreen
import dev.aragent.feature.projects.ProjectsViewModel
import dev.aragent.feature.router.RouterViewModel
import dev.aragent.feature.sessions.SessionsScreen
import dev.aragent.feature.sessions.SessionsViewModel
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement

sealed class Route(
    val route: String,
    val labelRes: Int,
    val selectedIcon: ImageVector,
    val unselectedIcon: ImageVector,
) {
    data object Chat : Route("chat", R.string.route_chat, AragentIcons.AutoMirrored.Filled.Chat, AragentIcons.AutoMirrored.Outlined.Chat)
    data object Projects : Route("projects", R.string.route_projects, AragentIcons.Filled.Folder, AragentIcons.Outlined.Folder)
    data object Sessions : Route("sessions", R.string.route_sessions, AragentIcons.Filled.History, AragentIcons.Outlined.History)
    data object Router : Route("router", R.string.route_router, AragentIcons.Filled.Router, AragentIcons.Outlined.Router)
}

private val routes = listOf(Route.Chat, Route.Projects, Route.Sessions, Route.Router)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AppNavHost(
    connection: AgentConnection,
    factory: AppViewModelFactory,
    deepLink: AragentDeepLink? = null,
    deepLinkDelivery: Long = 0L,
) {
    val navController = rememberNavController()
    val backStack by navController.currentBackStackEntryAsState()
    var selectedRouteId by rememberSaveable { mutableStateOf(Route.Chat.route) }
    val backStackRoute = routes.firstOrNull { route ->
        backStack?.destination?.hierarchy?.any { it.route == route.route } == true
    }
    LaunchedEffect(backStackRoute) {
        backStackRoute?.let { selectedRouteId = it.route }
    }
    val currentRoute = routes.firstOrNull { it.route == selectedRouteId } ?: Route.Chat

    val bootstrapError by connection.bootstrapError.collectAsState()
    val activeWorkspace by connection.activeWorkspace.collectAsState()
    val serviceConnected by connection.serviceConnected.collectAsState()
    val approvalMode by connection.approvalMode.collectAsState()
    val themeMode by connection.themeMode.collectAsState()

    val unknownError = stringResource(R.string.settings_error_unknown)
    var showSettings by remember { mutableStateOf(false) }
    var settingsInitialTab by remember { mutableStateOf<String?>(null) }
    var settingsInspectorSection by remember { mutableStateOf<InspectorSection?>(null) }
    var showTitlePicker by remember { mutableStateOf(false) }
    var settingsCatalog by remember { mutableStateOf<JsonElement?>(null) }
    var settingsLoading by remember { mutableStateOf(false) }
    var settingsError by remember { mutableStateOf<String?>(null) }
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

    // Chrome only observes narrow slices; destinations collect their full state.
    val chatStreaming by remember(chatVm) {
        chatVm.state.map { it.streaming }.distinctUntilChanged()
    }.collectAsState(initial = false)
    val currentModel by remember(chatVm) {
        chatVm.state.map { it.currentModel }.distinctUntilChanged()
    }.collectAsState(initial = null)
    val routerRunning by remember(routerVm) {
        routerVm.state.map { it.running }.distinctUntilChanged()
    }.collectAsState(initial = false)
    val routerError by remember(routerVm) {
        routerVm.state.map { it.error != null }.distinctUntilChanged()
    }.collectAsState(initial = false)

    fun navigateTo(route: Route) {
        selectedRouteId = route.route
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
        settingsError = null
        catalogLoadJob = settingsScope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching {
                    val element = Json.parseToJsonElement(
                        connection.getSettingsCatalog(workspace, configDirPath),
                    )
                    if (element.isErrorEnvelope()) {
                        error(
                            element.envelopeError()?.takeIf { it.isNotBlank() }
                                ?: unknownError,
                        )
                    }
                    element
                }
            }
            if (generation != catalogGeneration ||
                workspace != activeWorkspace.absolutePath
            ) {
                return@launch
            }
            settingsLoading = false
            result.fold(
                onSuccess = { catalog ->
                    settingsCatalog = catalog
                    settingsError = null
                },
                onFailure = { error ->
                    settingsError = AragentErrors.message(error, unknownError)
                },
            )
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

    LaunchedEffect(activeWorkspace.absolutePath) {
        catalogGeneration += 1L
        catalogLoadJob?.cancel()
        catalogLoadJob = null
        settingsCatalog = null
        settingsError = null
        if (showSettings) {
            reloadSettingsCatalog()
        } else {
            settingsLoading = false
        }
    }

    LaunchedEffect(deepLinkDelivery, deepLink) {
        val link = deepLink ?: return@LaunchedEffect
        when (link) {
            is AragentDeepLink.Destination -> {
                navigateTo(routes.firstOrNull { it.route == link.route } ?: Route.Chat)
            }

            is AragentDeepLink.Settings -> {
                settingsInitialTab = link.tab
                settingsInspectorSection = null
                showSettings = true
                reloadSettingsCatalog()
            }

            is AragentDeepLink.Session -> {
                // Session targeting needs the session handle; deferred this wave.
                AragentLog.w(
                    AragentLog.TAG_APP,
                    "deep link aragent://session/${link.sessionId} routed to Sessions (deferred)",
                )
                navigateTo(Route.Sessions)
            }
        }
    }

    val layoutType = NavigationSuiteScaffoldDefaults.navigationSuiteType(currentWindowAdaptiveInfoV2())

    AppNavigationSuite(
        currentRoute = currentRoute,
        chatStreaming = chatStreaming,
        routerRunning = routerRunning,
        routerError = routerError,
        layoutType = layoutType,
        onNavigate = { route -> navigateTo(route) },
    ) {
        Scaffold(
            topBar = {
                AragentTopBar(
                    route = currentRoute,
                    workspaceName = activeWorkspace.name,
                    modelLabel = currentModel?.substringAfter('/'),
                    showServiceAction = currentRoute != Route.Router,
                    serviceConnected = serviceConnected,
                    onOpenPicker = { showTitlePicker = true },
                    onToggleService = {
                        if (serviceConnected) connection.stopAgent() else connection.startOrRestartAgent()
                    },
                    onOpenSettings = {
                        settingsInitialTab = null
                        settingsInspectorSection = null
                        showSettings = true
                        if (settingsCatalog == null) reloadSettingsCatalog()
                    },
                )
            },
            // Modern suite types do not consume insets for content, so the
            // shell omits exactly the side the bar/rail already pads.
            contentWindowInsets = layoutType.suiteContentInsets(),
        ) { padding ->
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(padding)
                    .consumeWindowInsets(padding),
            ) {
                bootstrapError?.let { error ->
                    ErrorBannerCard(
                        errorText = error,
                        onDismiss = { connection.dismissBootstrapError() },
                        actionLabel = stringResource(R.string.shell_open_router),
                        onAction = { navigateTo(Route.Router) },
                        modifier = Modifier.padding(
                            horizontal = AragentSpacingTokens.md,
                            vertical = AragentSpacingTokens.sm,
                        ),
                    )
                }
                NavHost(
                    navController = navController,
                    startDestination = Route.Chat.route,
                    modifier = Modifier.weight(1f),
                    enterTransition = {
                        fadeIn(tween(180)) + slideInHorizontally(tween(180)) { it / 24 }
                    },
                    exitTransition = { fadeOut(tween(120)) },
                    popEnterTransition = { fadeIn(tween(180)) },
                    popExitTransition = {
                        fadeOut(tween(120)) + slideOutHorizontally(tween(180)) { it / 24 }
                    },
                ) {
                    composable(
                        route = Route.Chat.route,
                        deepLinks = listOf(navDeepLink { uriPattern = "aragent://${Route.Chat.route}" }),
                    ) {
                        val chatState by chatVm.state.collectAsState()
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
                    composable(
                        route = Route.Projects.route,
                        deepLinks = listOf(navDeepLink { uriPattern = "aragent://${Route.Projects.route}" }),
                    ) {
                        val projectsState by projectsVm.state.collectAsState()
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
                    composable(
                        route = Route.Sessions.route,
                        deepLinks = listOf(navDeepLink { uriPattern = "aragent://${Route.Sessions.route}" }),
                    ) {
                        val sessionsState by sessionsVm.state.collectAsState()
                        LaunchedEffect(activeWorkspace.absolutePath) {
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
                    composable(
                        route = Route.Router.route,
                        deepLinks = listOf(navDeepLink { uriPattern = "aragent://${Route.Router.route}" }),
                    ) {
                        val routerState by routerVm.state.collectAsState()
                        val connectionPhase by connection.phase.collectAsState()
                        val managementKey = remember(connectionPhase) { connection.managementSecret() }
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

    WorkspaceModelPickerOverlay(
        visible = showTitlePicker,
        projectsVm = projectsVm,
        chatVm = chatVm,
        activeWorkspace = activeWorkspace,
        onDismiss = { showTitlePicker = false },
        onSelectWorkspace = { project ->
            showTitlePicker = false
            connection.switchWorkspace(project)
        },
        onManageWorkspaces = {
            showTitlePicker = false
            navigateTo(Route.Projects)
        },
        onSelectModel = { option ->
            showTitlePicker = false
            chatVm.selectModel(option.provider, option.modelId)
        },
        onLoadModels = {
            showTitlePicker = false
            chatVm.loadModels()
        },
    )

    SettingsSheetOverlay(
        visible = showSettings,
        chatVm = chatVm,
        approvalMode = approvalMode,
        serviceConnected = serviceConnected,
        themeMode = themeMode,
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
        onSelectThemeMode = connection::setThemeMode,
        settingsCatalog = settingsCatalog,
        settingsLoading = settingsLoading,
        settingsError = settingsError,
        onLoadSettings = { reloadSettingsCatalog() },
        onSetSetting = { path, value -> applySetting(path, value) },
        blobGcResult = blobGcResult,
        blobGcLoading = blobGcLoading,
        onRunBlobGc = { apply -> runBlobGc(apply) },
        initialTab = settingsInitialTab,
        initialInspectorSection = settingsInspectorSection,
    )
}

/**
 * Overlays collect their own state so streaming chat updates recompose only the
 * overlay, never the shell chrome (top bar, navigation suite, NavHost).
 */
@Composable
private fun WorkspaceModelPickerOverlay(
    visible: Boolean,
    projectsVm: ProjectsViewModel,
    chatVm: ChatViewModel,
    activeWorkspace: File,
    onDismiss: () -> Unit,
    onSelectWorkspace: (File) -> Unit,
    onManageWorkspaces: () -> Unit,
    onSelectModel: (ChatModelOption) -> Unit,
    onLoadModels: () -> Unit,
) {
    if (!visible) return
    val projectsState by projectsVm.state.collectAsState()
    val chatState by chatVm.state.collectAsState()
    WorkspaceModelPickerSheet(
        activeWorkspace = activeWorkspace,
        projects = projectsState.projects,
        currentModel = chatState.currentModel,
        availableModels = chatState.availableModels,
        onDismiss = onDismiss,
        onSelectWorkspace = onSelectWorkspace,
        onManageWorkspaces = onManageWorkspaces,
        onSelectModel = onSelectModel,
        onLoadModels = onLoadModels,
    )
}

@Composable
private fun SettingsSheetOverlay(
    visible: Boolean,
    chatVm: ChatViewModel,
    approvalMode: String,
    serviceConnected: Boolean,
    themeMode: String,
    diagnosticsProvider: () -> Map<String, String>,
    onSelectApprovalMode: (String) -> Unit,
    onRestartAgent: () -> Unit,
    onDismiss: () -> Unit,
    onSelectThemeMode: (String) -> Unit,
    settingsCatalog: JsonElement?,
    settingsLoading: Boolean,
    settingsError: String?,
    onLoadSettings: () -> Unit,
    onSetSetting: (String, String) -> Unit,
    blobGcResult: JsonElement?,
    blobGcLoading: Boolean,
    onRunBlobGc: (Boolean) -> Unit,
    initialTab: String?,
    initialInspectorSection: InspectorSection?,
) {
    if (!visible) return
    val chatState by chatVm.state.collectAsState()
    var inspectorLoading by remember { mutableStateOf(false) }
    var inspectorError by remember { mutableStateOf<String?>(null) }
    val inspectorTimeout = stringResource(R.string.inspector_timeout)
    val inspectorSnapshot = chatState.inspector
    val lastInspectorSnapshot = remember { mutableStateOf(inspectorSnapshot) }
    // The RPC is fire-and-forget: a response replaces the snapshot instance,
    // so identity change is the only completion signal available.
    SideEffect {
        if (inspectorSnapshot !== lastInspectorSnapshot.value) {
            lastInspectorSnapshot.value = inspectorSnapshot
            inspectorLoading = false
            inspectorError = null
        }
    }
    LaunchedEffect(inspectorLoading) {
        if (!inspectorLoading) return@LaunchedEffect
        delay(INSPECTOR_TIMEOUT_MS)
        if (inspectorLoading) {
            inspectorLoading = false
            inspectorError = inspectorTimeout
        }
    }
    AgentSettingsSheet(
        approvalMode = approvalMode,
        serviceConnected = serviceConnected,
        diagnosticsProvider = diagnosticsProvider,
        onSelectApprovalMode = onSelectApprovalMode,
        onRestartAgent = onRestartAgent,
        onDismiss = onDismiss,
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
        onSelectThemeMode = onSelectThemeMode,
        settingsCatalog = settingsCatalog,
        settingsLoading = settingsLoading,
        settingsError = settingsError,
        onLoadSettings = onLoadSettings,
        onSetSetting = onSetSetting,
        blobGcResult = blobGcResult,
        blobGcLoading = blobGcLoading,
        onRunBlobGc = onRunBlobGc,
        initialTab = initialTab,
        initialInspectorSection = initialInspectorSection,
        inspector = chatState.inspector,
        inspectorLoading = inspectorLoading,
        inspectorError = inspectorError,
        mcpBusyServers = chatState.mcpBusyServers,
        mcpErrors = chatState.mcpErrors,
        onRefreshInspector = {
            inspectorError = null
            inspectorLoading = true
            chatVm.loadInspector()
        },
        onMcpLogin = chatVm::mcpLogin,
        onMcpLogout = chatVm::mcpLogout,
    )
}

/**
 * Navigation suite plus the IME-aware container: the suite hides itself while
 * the keyboard is visible so the composer keeps the full height.
 */
@Composable
private fun AppNavigationSuite(
    currentRoute: Route,
    chatStreaming: Boolean,
    routerRunning: Boolean,
    routerError: Boolean,
    layoutType: NavigationSuiteType,
    onNavigate: (Route) -> Unit,
    content: @Composable () -> Unit,
) {
    val suiteState = rememberNavigationSuiteScaffoldState()
    val imeVisible = WindowInsets.isImeVisible
    LaunchedEffect(imeVisible) {
        if (imeVisible) suiteState.hide() else suiteState.show()
    }
    NavigationSuiteScaffold(
        navigationSuiteItems = {
            routes.forEach { route ->
                item(
                    selected = currentRoute == route,
                    onClick = { onNavigate(route) },
                    icon = {
                        RouteNavIcon(
                            route = route,
                            selected = currentRoute == route,
                            chatStreaming = chatStreaming,
                            routerRunning = routerRunning,
                            routerError = routerError,
                        )
                    },
                    label = { Text(stringResource(route.labelRes)) },
                )
            }
        },
        layoutType = layoutType,
        state = suiteState,
    ) {
        content()
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun AragentTopBar(
    route: Route,
    workspaceName: String,
    modelLabel: String?,
    showServiceAction: Boolean,
    serviceConnected: Boolean,
    onOpenPicker: () -> Unit,
    onToggleService: () -> Unit,
    onOpenSettings: () -> Unit,
) {
    val extended = LocalAragentColors.current
    val statusText = modelLabel
        ?.let { stringResource(R.string.shell_workspace_and_model, workspaceName, it) }
        ?: workspaceName
    TopAppBar(
        colors = TopAppBarDefaults.topAppBarColors(
            containerColor = MaterialTheme.colorScheme.surfaceContainer,
        ),
        title = {
            Row(
                modifier = Modifier
                    .minimumInteractiveComponentSize()
                    .clip(MaterialTheme.shapes.small)
                    .clickable(
                        role = Role.Button,
                        onClickLabel = stringResource(R.string.shell_switch_workspace_model),
                        onClick = onOpenPicker,
                    )
                    .padding(
                        horizontal = AragentSpacingTokens.sm,
                        vertical = AragentSpacingTokens.xxs,
                    ),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
            ) {
                Column(modifier = Modifier.weight(1f, fill = false)) {
                    Text(
                        text = stringResource(route.labelRes),
                        style = MaterialTheme.typography.titleLarge,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xs),
                    ) {
                        StatusDot(
                            color = if (serviceConnected) {
                                LocalStatusColors.current.success
                            } else {
                                extended.dim
                            },
                            description = stringResource(
                                if (serviceConnected) {
                                    R.string.shell_service_running
                                } else {
                                    R.string.shell_service_stopped
                                },
                            ),
                        )
                        Text(
                            text = statusText,
                            style = AragentMono.label,
                            color = extended.statusLineModel,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                Icon(
                    imageVector = AragentIcons.Outlined.ExpandMore,
                    contentDescription = null,
                    tint = extended.dim,
                    modifier = Modifier.size(18.dp),
                )
            }
        },
        actions = {
            IconButton(onClick = onOpenSettings) {
                Icon(
                    imageVector = AragentIcons.Outlined.Tune,
                    contentDescription = stringResource(R.string.shell_settings),
                )
            }
            if (showServiceAction) {
                FilledTonalButton(
                    onClick = onToggleService,
                    contentPadding = PaddingValues(
                        horizontal = AragentSpacingTokens.md,
                        vertical = 0.dp,
                    ),
                    modifier = Modifier
                        .padding(end = AragentSpacingTokens.sm)
                        .minimumInteractiveComponentSize(),
                ) {
                    Icon(
                        imageVector = if (serviceConnected) {
                            AragentIcons.Outlined.Stop
                        } else {
                            Icons.Outlined.PlayArrow
                        },
                        contentDescription = null,
                        modifier = Modifier.size(18.dp),
                    )
                    Spacer(Modifier.width(AragentSpacingTokens.xs))
                    Text(
                        stringResource(
                            if (serviceConnected) R.string.shell_stop else R.string.shell_start,
                        ),
                    )
                }
            }
        },
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun WorkspaceModelPickerSheet(
    activeWorkspace: File,
    projects: List<File>,
    currentModel: String?,
    availableModels: List<ChatModelOption>,
    onDismiss: () -> Unit,
    onSelectWorkspace: (File) -> Unit,
    onManageWorkspaces: () -> Unit,
    onSelectModel: (ChatModelOption) -> Unit,
    onLoadModels: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(max = 520.dp)
                .verticalScroll(rememberScrollState())
                .padding(bottom = AragentSpacingTokens.xl),
        ) {
            Text(
                text = stringResource(R.string.shell_workspace),
                style = MaterialTheme.typography.titleSmall,
                color = MaterialTheme.colorScheme.primary,
                modifier = Modifier.padding(
                    horizontal = AragentSpacingTokens.lg,
                    vertical = AragentSpacingTokens.sm,
                ),
            )
            projects.forEach { project ->
                val active = project.absolutePath == activeWorkspace.absolutePath
                ListRowItem(
                    title = project.name,
                    subtitle = project.absolutePath,
                    meta = if (active) stringResource(R.string.shell_active) else null,
                    selected = active,
                    onClick = { onSelectWorkspace(project) },
                )
            }
            ActionRow(
                icon = AragentIcons.Outlined.FolderOpen,
                label = stringResource(R.string.shell_manage_workspaces),
                onClick = onManageWorkspaces,
            )
            Text(
                text = stringResource(R.string.shell_model),
                style = MaterialTheme.typography.titleSmall,
                color = MaterialTheme.colorScheme.primary,
                modifier = Modifier.padding(
                    horizontal = AragentSpacingTokens.lg,
                    vertical = AragentSpacingTokens.sm,
                ),
            )
            availableModels.forEach { option ->
                val active = option.label == currentModel
                ListRowItem(
                    title = option.label,
                    meta = if (active) stringResource(R.string.shell_active) else null,
                    selected = active,
                    onClick = { onSelectModel(option) },
                )
            }
            if (availableModels.isEmpty()) {
                ActionRow(
                    icon = Icons.Outlined.Refresh,
                    label = stringResource(R.string.shell_load_models),
                    onClick = onLoadModels,
                )
            }
        }
    }
}

@Composable
private fun NavigationSuiteType.suiteContentInsets(): WindowInsets = when (this) {
    NavigationSuiteType.ShortNavigationBarCompact,
    NavigationSuiteType.ShortNavigationBarMedium,
    NavigationSuiteType.NavigationBar,
    -> WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal)

    NavigationSuiteType.WideNavigationRailCollapsed,
    NavigationSuiteType.WideNavigationRailExpanded,
    NavigationSuiteType.NavigationRail,
    -> WindowInsets.safeDrawing.only(
        WindowInsetsSides.Top + WindowInsetsSides.Bottom + WindowInsetsSides.End,
    )

    else -> WindowInsets.safeDrawing
}

private const val INSPECTOR_TIMEOUT_MS = 10_000L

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
            Icon(imageVector = icon, contentDescription = stringResource(route.labelRes))
        }
    } else {
        Icon(imageVector = icon, contentDescription = stringResource(route.labelRes))
    }
}
