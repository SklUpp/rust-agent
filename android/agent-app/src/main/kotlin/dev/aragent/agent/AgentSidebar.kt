package dev.aragent.agent

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.ActionRow
import dev.aragent.core.ui.AragentAlpha
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.ListRowItem
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.formatRelativeAge
import dev.aragent.core.ui.normalizedFontWeight
import dev.aragent.core.ui.systemFontWeightAdjustment

/** Cap for the nested recent-sessions container under the Sessions row. */
private const val MAX_RECENT_SIDEBAR_SESSIONS = 3

/**
 * Side navigation menu replacing the old three-dot status-bar menu.
 *
 * Content: Sessions (with a trailing new-session button), Providers,
 * MCP servers and Diagnostics. (Turn cancel lives on the composer Stop button only; it is
 * not duplicated in this menu.) Session info lives in the sessions sheet
 * row menu; models refresh from the model picker sheet. The two-mode
 * theme switch is pinned to the bottom of the drawer.
 */
@Composable
@Suppress("FunctionNaming", "LongParameterList", "LongMethod")
internal fun AgentSidebar(
    state: AgentChatUiState,
    canMutateSession: Boolean,
    onSessions: () -> Unit,
    onProviders: () -> Unit,
    onDiagnostics: () -> Unit,
    onFiles: () -> Unit = {},
    onMcp: () -> Unit = {},
    onNewSession: () -> Unit = {},
    onOpenRecentSession: (UiSession) -> Unit = {},
    onOpenSessionInfo: (UiSession) -> Unit = {},
    themeMode: String = "dark",
    onThemeModeChange: (String) -> Unit = {},
) {
    val recentSessions = remember(state.sessions) {
        state.sessions
            .sortedByDescending { it.lastActivityAt ?: it.createdAt }
            .take(MAX_RECENT_SIDEBAR_SESSIONS)
    }
    ModalDrawerSheet(
        modifier = Modifier.widthIn(max = 320.dp),
        drawerContainerColor = MaterialTheme.colorScheme.background,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .fillMaxHeight()
                .padding(top = LocalAragentSpacingTokens.current.md),
        ) {
            Column(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState()),
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(
                            horizontal = LocalAragentSpacingTokens.current.lg,
                            vertical = LocalAragentSpacingTokens.current.sm,
                        ),
                    verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xxs),
                ) {
                    Text(
                        text = stringResource(R.string.app_title),
                        style = MaterialTheme.typography.titleLarge,
                        fontWeight = normalizedFontWeight(FontWeight.SemiBold, systemFontWeightAdjustment()),
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    Text(
                        text = sessionContextLabel(state),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                HorizontalDivider(
                    modifier = Modifier.padding(vertical = LocalAragentSpacingTokens.current.sm),
                    color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha60),
                )
                Row(verticalAlignment = Alignment.CenterVertically) {
                    ActionRow(
                        label = stringResource(R.string.menu_sessions),
                        icon = AragentIcons.Outlined.History,
                        enabled = canMutateSession,
                        onClick = onSessions,
                        modifier = Modifier.weight(1f),
                    )
                    IconButton(
                        onClick = onNewSession,
                        enabled = canMutateSession,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        Icon(
                            imageVector = AragentIcons.Outlined.Plus,
                            contentDescription = stringResource(R.string.menu_new_session),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(LocalAragentDimensTokens.current.iconButton),
                        )
                    }
                }
                if (recentSessions.isNotEmpty()) {
                    Surface(
                        color = MaterialTheme.colorScheme.surfaceContainer,
                        shape = MaterialTheme.shapes.medium,
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(
                                horizontal = LocalAragentSpacingTokens.current.lg,
                                vertical = LocalAragentSpacingTokens.current.xs,
                            )
                            .clip(MaterialTheme.shapes.medium),
                    ) {
                        Column {
                            recentSessions.forEach { session ->
                                RecentSessionRow(
                                    session = session,
                                    isCurrent = session.id == state.sessionId,
                                    enabled = session.id == state.sessionId || canMutateSession,
                                    onClick = { onOpenRecentSession(session) },
                                    onInfo = { onOpenSessionInfo(session) },
                                )
                            }
                        }
                    }
                }
                ActionRow(
                    label = stringResource(R.string.providers_title),
                    icon = AragentIcons.Outlined.Router,
                    enabled = canMutateSession,
                    onClick = onProviders,
                )
                ActionRow(
                    label = stringResource(R.string.mcp_title),
                    icon = AragentIcons.Outlined.ServerStack,
                    enabled = canMutateSession,
                    onClick = onMcp,
                )
                ActionRow(
                    label = stringResource(R.string.files_title),
                    icon = AragentIcons.Outlined.FolderOpen,
                    enabled = true,
                    onClick = onFiles,
                )
                ActionRow(
                    label = stringResource(R.string.diagnostics_title),
                    icon = AragentIcons.Outlined.Diagnostics,
                    enabled = true,
                    onClick = onDiagnostics,
                )
            }
            HorizontalDivider(
                modifier = Modifier.padding(vertical = LocalAragentSpacingTokens.current.sm),
                color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha60),
            )
            // Two-mode theme switch pinned to the bottom: one clickable
            // menu row sharing the ActionRow icon/text axis; the icon
            // shows the active mode and tapping flips to the other one.
            val light = themeMode == "light"
            ActionRow(
                label = stringResource(if (light) R.string.theme_light else R.string.theme_dark),
                icon = if (light) AragentIcons.Outlined.LightMode else AragentIcons.Outlined.DarkMode,
                onClick = { onThemeModeChange(if (light) "dark" else "light") },
            )
        }
    }
}

/** `workspace · time` meta; blank parts drop out. */
internal fun recentSessionMeta(workspaceLabel: String, ageLabel: String): String =
    listOf(workspaceLabel.trim(), ageLabel.trim())
        .filter { it.isNotEmpty() }
        .joinToString(" · ")

/** Minimal recent-session row inside the sidebar container: title and
 *  age only, with the session-info action at the right end of the same
 *  row. Selection is the shared tone + stripe from [ListRowItem]. */
@Composable
@Suppress("FunctionNaming")
private fun RecentSessionRow(
    session: UiSession,
    isCurrent: Boolean,
    enabled: Boolean,
    onClick: () -> Unit,
    onInfo: () -> Unit,
) {
    val workspace = session.workspace.trim()
    val workspaceLabel = workspaceDisplayName(workspace)
    val title = session.title.trim().ifBlank {
        workspaceLabel.ifBlank { shortSessionId(session.id) }
    }
    ListRowItem(
        title = title,
        meta = recentSessionMeta(
            workspaceLabel = if (title == workspaceLabel) "" else workspaceLabel,
            ageLabel = formatRelativeAge(
                LocalContext.current.resources,
                session.lastActivityAt ?: session.createdAt,
            ).orEmpty(),
        ),
        selected = isCurrent,
        enabled = enabled,
        onClick = onClick,
        trailing = {
            IconButton(
                onClick = onInfo,
                modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Info,
                    contentDescription = stringResource(R.string.session_info_title),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha55),
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconButton),
                )
            }
        },
    )
}
