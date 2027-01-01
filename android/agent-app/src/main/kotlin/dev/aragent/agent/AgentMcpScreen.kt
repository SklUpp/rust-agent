@file:Suppress("TooManyFunctions")

package dev.aragent.agent

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LeftStripe
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.StatusPill
import dev.aragent.core.ui.StatusTone
import dev.aragent.core.ui.stripeAwareShape

/**
 * MCP servers screen (ATT-45 8.3): server list (or empty state) with
 * per-server status, enable Switch, refresh/trust actions, warning
 * banners and the exposed tool roster. All state lives in
 * [McpUiState]; actions delegate to the ViewModel, which never trusts
 * without the exact expected hash and never sets permission config.
 */
@Composable
@Suppress("FunctionNaming", "LongParameterList")
internal fun AgentMcpScreen(
    state: McpUiState,
    onRefresh: () -> Unit,
    onRefreshServer: (String?) -> Unit,
    onSetEnabled: (String, Boolean) -> Unit,
    onTrust: (String, String?) -> Unit,
    modifier: Modifier = Modifier,
) {
    // Single fetch trigger: composition entry (also covers
    // process-death restore, where openMcp never runs).
    LaunchedEffect(Unit) { onRefresh() }
    val spacing = LocalAragentSpacingTokens.current
    Column(
        modifier = modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = spacing.lg, vertical = spacing.sm),
        verticalArrangement = Arrangement.spacedBy(spacing.md),
    ) {
        McpHeader(onRefresh = { onRefreshServer(null) }, loading = state.loading)
        val error = state.error
        if (error != null) {
            McpWarningBanner(
                text = error,
                onActionLabel = stringResource(R.string.mcp_retry),
                onAction = { onRefreshServer(null) },
            )
        }
        McpBody(
            state = state,
            onRefreshServer = onRefreshServer,
            onSetEnabled = onSetEnabled,
            onTrust = onTrust,
        )
    }
}

@Composable
@Suppress("FunctionNaming")
private fun McpHeader(onRefresh: () -> Unit, loading: Boolean) {
    // The destination chrome in AgentChatScreen already renders the
    // title; this row is only the global refresh action.
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.End,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(
            onClick = onRefresh,
            enabled = !loading,
            modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
        ) {
            Icon(
                imageVector = AragentIcons.Outlined.Refresh,
                contentDescription = stringResource(R.string.mcp_refresh),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconButton),
            )
        }
    }
}

@Composable
@Suppress("FunctionNaming", "LongParameterList")
private fun McpBody(
    state: McpUiState,
    onRefreshServer: (String?) -> Unit,
    onSetEnabled: (String, Boolean) -> Unit,
    onTrust: (String, String?) -> Unit,
) {
    if (state.loading && state.servers.isEmpty()) {
        Box(
            modifier = Modifier.fillMaxWidth().heightIn(min = LocalAragentDimensTokens.current.touchTarget),
            contentAlignment = Alignment.Center,
        ) {
            CircularProgressIndicator(
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconLg),
            )
        }
    } else if (state.servers.isEmpty()) {
        McpEmptyText()
    } else {
        state.servers.forEach { server ->
            McpServerCard(
                server = server,
                busy = server.id in state.busyServerIds,
                onRefreshServer = onRefreshServer,
                onSetEnabled = onSetEnabled,
                onTrust = onTrust,
            )
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun McpEmptyText() {
    Text(
        text = stringResource(R.string.mcp_empty),
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = LocalAragentSpacingTokens.current.md),
    )
}

@Composable
@Suppress("FunctionNaming", "LongParameterList")
private fun McpServerCard(
    server: McpServerView,
    busy: Boolean,
    onRefreshServer: (String?) -> Unit,
    onSetEnabled: (String, Boolean) -> Unit,
    onTrust: (String, String?) -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        shape = MaterialTheme.shapes.medium,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(spacing.md),
            verticalArrangement = Arrangement.spacedBy(spacing.sm),
        ) {
            McpServerHeader(server = server, busy = busy, onSetEnabled = onSetEnabled)
            McpServerStatus(server)
            McpServerWarnings(server)
            McpToolList(server)
            McpServerActions(
                server = server,
                busy = busy,
                onRefreshServer = onRefreshServer,
                onTrust = onTrust,
            )
        }
    }
}

@Composable
@Suppress("FunctionNaming", "LongParameterList")
private fun McpServerHeader(
    server: McpServerView,
    busy: Boolean,
    onSetEnabled: (String, Boolean) -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.sm),
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = server.id,
                style = MaterialTheme.typography.titleSmall,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            val endpoint = server.url?.takeIf { it.isNotBlank() }
                ?: server.command?.takeIf { it.isNotBlank() }
            if (endpoint != null) {
                Text(
                    text = endpoint,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Text(
                text = server.transport,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Switch(
            checked = server.enabled,
            onCheckedChange = { enabled -> onSetEnabled(server.id, enabled) },
            enabled = !busy,
        )
    }
}

@Composable
@Suppress("FunctionNaming")
private fun McpServerStatus(server: McpServerView) {
    val spacing = LocalAragentSpacingTokens.current
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        StatusPill(
            label = mcpStatusLabel(server),
            tone = mcpStatusTone(server),
        )
        if (!server.error.isNullOrBlank()) {
            Text(
                text = server.error,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.error,
                modifier = Modifier.weight(1f),
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun McpServerWarnings(server: McpServerView) {
    mcpWarningKinds(server).forEach { kind ->
        McpWarningBanner(text = mcpWarningText(server, kind))
    }
}

@Composable
@Suppress("FunctionNaming", "LongParameterList")
private fun McpServerActions(
    server: McpServerView,
    busy: Boolean,
    onRefreshServer: (String?) -> Unit,
    onTrust: (String, String?) -> Unit,
) {
    val expectedHash = expectedMcpTrustHash(server)
    Row(
        modifier = Modifier.fillMaxWidth().heightIn(min = LocalAragentDimensTokens.current.touchTarget),
        horizontalArrangement = Arrangement.End,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (busy) {
            CircularProgressIndicator(
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                strokeWidth = LocalAragentSpacingTokens.current.xxs,
            )
        }
        TextButton(
            onClick = { onRefreshServer(server.id) },
            enabled = !busy,
            modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
        ) {
            Text(text = stringResource(R.string.mcp_refresh))
        }
        TextButton(
            onClick = { onTrust(server.id, expectedHash) },
            enabled = !busy && expectedHash != null,
            modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
        ) {
            Text(text = stringResource(R.string.mcp_trust))
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun McpToolList(server: McpServerView) {
    if (server.tools.isEmpty()) return
    val spacing = LocalAragentSpacingTokens.current
    Column(verticalArrangement = Arrangement.spacedBy(spacing.xxs)) {
        server.tools.forEach { tool ->
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(spacing.xs),
            ) {
                Text(
                    text = tool.exposedName,
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.weight(1f),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                when {
                    tool.denied -> Text(
                        text = stringResource(R.string.mcp_tool_denied),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                    !tool.enabled -> Text(
                        text = stringResource(R.string.mcp_tool_disabled),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (tool.description.isNotBlank()) {
                Text(
                    text = tool.description,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun McpWarningBanner(
    text: String,
    onActionLabel: String? = null,
    onAction: (() -> Unit)? = null,
) {
    val spacing = LocalAragentSpacingTokens.current
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        contentColor = MaterialTheme.colorScheme.onSurface,
        shape = stripeAwareShape(active = true),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Box(modifier = Modifier.fillMaxWidth()) {
            LeftStripe(
                color = LocalStatusColors.current.warning,
                modifier = Modifier.align(Alignment.CenterStart),
            )
            Row(
                modifier = Modifier.padding(
                    start = spacing.md,
                    end = spacing.xs,
                    top = spacing.sm,
                    bottom = spacing.sm,
                ),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(spacing.sm),
            ) {
                Icon(
                    imageVector = AragentIcons.Outlined.Warning,
                    contentDescription = null,
                    tint = LocalStatusColors.current.warning,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                )
                Text(
                    text = text,
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.weight(1f),
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
                if (onActionLabel != null && onAction != null) {
                    TextButton(
                        onClick = onAction,
                        modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        Text(text = onActionLabel)
                    }
                }
            }
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun mcpStatusLabel(server: McpServerView): String = when (mcpStatusKey(server)) {
    "disabled" -> stringResource(R.string.mcp_status_disabled)
    "untrusted" -> stringResource(R.string.mcp_status_untrusted)
    "ready" -> stringResource(R.string.mcp_status_ready)
    "error" -> stringResource(R.string.mcp_status_error)
    "pending_restart" -> stringResource(R.string.mcp_status_pending_restart)
    else -> server.status
}

@Composable
@Suppress("FunctionNaming")
private fun mcpStatusTone(server: McpServerView): StatusTone = when (mcpStatusKey(server)) {
    "ready" -> StatusTone.Success
    "error" -> StatusTone.Error
    "untrusted" -> StatusTone.Warning
    "pending_restart" -> StatusTone.Info
    else -> StatusTone.Neutral
}

@Composable
@Suppress("FunctionNaming")
private fun mcpWarningText(server: McpServerView, kind: McpWarningKind): String {
    val fromServer = server.warnings.firstOrNull { warning ->
        when (kind) {
            McpWarningKind.UNTRUSTED -> warning.code.equals("mcp_untrusted", ignoreCase = true)
            McpWarningKind.RUG_PULL -> warning.code.equals("mcp_rug_pull", ignoreCase = true)
            McpWarningKind.OTHER -> !warning.code.equals("mcp_untrusted", ignoreCase = true) &&
                !warning.code.equals("mcp_rug_pull", ignoreCase = true)
        }
    }?.message?.trim()?.takeIf { it.isNotEmpty() }
    return fromServer ?: when (kind) {
        McpWarningKind.UNTRUSTED -> stringResource(R.string.mcp_warning_untrusted)
        McpWarningKind.RUG_PULL -> stringResource(R.string.mcp_warning_rug_pull)
        McpWarningKind.OTHER -> stringResource(R.string.mcp_warning_other)
    }
}
