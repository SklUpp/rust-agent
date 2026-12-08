package dev.aragent.app

import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Chat
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.List
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import dev.aragent.feature.chat.ChatScreen
import dev.aragent.feature.chat.ChatViewModel
import dev.aragent.feature.projects.ProjectsScreen
import dev.aragent.feature.projects.ProjectsViewModel
import dev.aragent.feature.router.RouterScreen
import dev.aragent.feature.router.RouterViewModel
import dev.aragent.feature.sessions.SessionsScreen
import dev.aragent.feature.sessions.SessionsViewModel

private object Routes {
    const val CHAT = "chat"
    const val PROJECTS = "projects"
    const val SESSIONS = "sessions"
    const val ROUTER = "router"
}

private data class Destination(val route: String, val label: String, val icon: ImageVector)

private val destinations = listOf(
    Destination(Routes.CHAT, "Chat", Icons.Default.Chat),
    Destination(Routes.PROJECTS, "Projects", Icons.Default.Folder),
    Destination(Routes.SESSIONS, "Sessions", Icons.Default.List),
    Destination(Routes.ROUTER, "Router", Icons.Default.Settings),
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AppNavHost(
    connection: AgentConnection,
    factory: AppViewModelFactory,
) {
    val navController = rememberNavController()
    val backStackEntry by navController.currentBackStackEntryAsState()
    val currentRoute = backStackEntry?.destination?.route ?: Routes.CHAT
    val bootstrapError by connection.bootstrapError.collectAsStateWithLifecycle()
    val managementKey = remember { connection.managementSecret() }

    fun navigateTo(route: String) {
        navController.navigate(route) {
            launchSingleTop = true
            restoreState = true
            popUpTo(Routes.CHAT) { saveState = true }
        }
    }

    BoxWithConstraints(modifier = Modifier.fillMaxSize()) {
        val expanded = maxWidth >= 600.dp
        Scaffold(
            topBar = {
                TopAppBar(
                    title = { Text("Aragent") },
                    actions = {
                        TextButton(onClick = connection::stopAgent) { Text("Stop agent") }
                    },
                )
            },
            bottomBar = {
                if (!expanded) {
                    NavigationBar {
                        destinations.forEach { destination ->
                            NavigationBarItem(
                                selected = currentRoute == destination.route,
                                onClick = { navigateTo(destination.route) },
                                icon = { Icon(destination.icon, contentDescription = destination.label) },
                                label = { Text(destination.label) },
                            )
                        }
                    }
                }
            },
        ) { padding ->
            Column(modifier = Modifier.padding(padding).fillMaxSize()) {
                bootstrapError?.let { message ->
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = androidx.compose.foundation.layout.Arrangement.SpaceBetween,
                    ) {
                        Text(
                            text = message,
                            color = androidx.compose.material3.MaterialTheme.colorScheme.error,
                            style = androidx.compose.material3.MaterialTheme.typography.bodySmall,
                            modifier = Modifier.weight(1f).padding(horizontal = 12.dp),
                        )
                        TextButton(onClick = connection::dismissBootstrapError) { Text("Dismiss") }
                    }
                }
                Row(modifier = Modifier.weight(1f).fillMaxSize()) {
                if (expanded) {
                    NavigationRail {
                        destinations.forEach { destination ->
                            NavigationRailItem(
                                selected = currentRoute == destination.route,
                                onClick = { navigateTo(destination.route) },
                                icon = { Icon(destination.icon, contentDescription = destination.label) },
                                label = { Text(destination.label) },
                            )
                        }
                    }
                }
                NavHost(
                    navController = navController,
                    startDestination = Routes.CHAT,
                    modifier = Modifier.weight(1f),
                ) {
                    composable(Routes.CHAT) {
                        val viewModel: ChatViewModel = viewModel(factory = factory)
                        val state by viewModel.state.collectAsStateWithLifecycle()
                        ChatScreen(
                            state = state,
                            onSend = viewModel::sendPrompt,
                            onSteer = viewModel::steer,
                            onAbort = viewModel::abort,
                            onAnswerConfirmed = viewModel::answerDialog,
                            onAnswerValue = viewModel::answerDialogValue,
                            onCancelDialog = viewModel::cancelDialog,
                            onDismissError = viewModel::dismissError,
                            onDismissNotice = viewModel::dismissNotice,
                        )
                    }
                    composable(Routes.PROJECTS) {
                        val viewModel: ProjectsViewModel = viewModel(factory = factory)
                        val state by viewModel.state.collectAsStateWithLifecycle()
                        ProjectsScreen(
                            state = state,
                            onImport = viewModel::importTree,
                            onSelect = viewModel::select,
                            onOpenFile = viewModel::openFile,
                            onExport = viewModel::exportPreview,
                            onRefresh = viewModel::refresh,
                            onDismissError = viewModel::dismissError,
                        )
                    }
                    composable(Routes.SESSIONS) {
                        val viewModel: SessionsViewModel = viewModel(factory = factory)
                        val state by viewModel.state.collectAsStateWithLifecycle()
                        SessionsScreen(
                            state = state,
                            onNewSession = viewModel::newSession,
                            onSwitchSession = viewModel::switchSession,
                            onSetModel = viewModel::setModel,
                            onBranch = viewModel::branch,
                            onRefresh = viewModel::refresh,
                            onLoadModels = viewModel::loadModels,
                            onSelectSession = viewModel::selectSession,
                            onResumeSelected = viewModel::resumeSelectedSession,
                            onForkSelected = viewModel::forkSelectedSession,
                            onDismissError = viewModel::dismissError,
                        )
                    }
                    composable(Routes.ROUTER) {
                        val viewModel: RouterViewModel = viewModel(factory = factory)
                        val state by viewModel.state.collectAsStateWithLifecycle()
                        RouterScreen(
                            state = state,
                            managementKey = managementKey,
                            onStart = { viewModel.start(connection.routerConfigJson()) },
                            onStop = viewModel::stop,
                            onRefresh = viewModel::refresh,
                            onDismissError = viewModel::dismissError,
                        )
                    }
                }
                }
            }
        }
    }
}
