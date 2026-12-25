package dev.aragent.agent

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.ActionRow
import dev.aragent.core.ui.AragentAlpha
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentSpacingTokens

/**
 * Side navigation menu replacing the old three-dot status-bar menu.
 *
 * Content: Sessions, Providers, and Cancel turn while a turn is running.
 * New session / Session info / Refresh models were removed from this menu;
 * New session and Session info live in the Sessions sheet, and models can be
 * refreshed from the model picker sheet.
 */
@Composable
internal fun AgentSidebar(
    state: AgentChatUiState,
    canMutateSession: Boolean,
    onSessions: () -> Unit,
    onProviders: () -> Unit,
    onCancelTurn: () -> Unit,
) {
    ModalDrawerSheet(modifier = Modifier.widthIn(max = 320.dp)) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(top = LocalAragentSpacingTokens.current.md),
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
                    fontWeight = FontWeight.SemiBold,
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
            SidebarMenuItem(
                label = stringResource(R.string.menu_sessions),
                icon = AragentIcons.Outlined.History,
                enabled = canMutateSession,
                onClick = onSessions,
            )
            SidebarMenuItem(
                label = stringResource(R.string.providers_title),
                icon = AragentIcons.Outlined.Router,
                enabled = canMutateSession,
                onClick = onProviders,
            )
            if (state.running) {
                SidebarMenuItem(
                    label = stringResource(R.string.menu_cancel_turn),
                    icon = AragentIcons.Outlined.Stop,
                    enabled = !state.cancelling,
                    onClick = onCancelTurn,
                    destructive = true,
                )
            }
        }
    }
}

/** Drawer row: rendering delegates to the shared [ActionRow] sheet row. */
@Composable
private fun SidebarMenuItem(
    label: String,
    icon: ImageVector,
    enabled: Boolean,
    onClick: () -> Unit,
    destructive: Boolean = false,
) {
    ActionRow(
        icon = icon,
        label = label,
        onClick = onClick,
        enabled = enabled,
        destructive = destructive,
    )
}
