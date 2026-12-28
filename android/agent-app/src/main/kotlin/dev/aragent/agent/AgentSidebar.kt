package dev.aragent.agent

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.ActionRow
import dev.aragent.core.ui.AragentAlpha
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.normalizedFontWeight
import dev.aragent.core.ui.systemFontWeightAdjustment

/**
 * Side navigation menu replacing the old three-dot status-bar menu.
 *
 * Content: Sessions, Providers and Diagnostics. (Turn cancel lives on the composer
 * Stop button only; it is not duplicated in this menu.)
 * New session / Session info / Refresh models were removed from this menu;
 * New session and Session info live in the Sessions sheet, and models can be
 * refreshed from the model picker sheet.
 */
@Composable
@Suppress("FunctionNaming", "LongParameterList", "LongMethod")
internal fun AgentSidebar(
    state: AgentChatUiState,
    canMutateSession: Boolean,
    onSessions: () -> Unit,
    onProviders: () -> Unit,
    onDiagnostics: () -> Unit,
    themeMode: String = "system",
    onThemeModeChange: (String) -> Unit = {},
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
            ActionRow(
                label = stringResource(R.string.menu_sessions),
                icon = AragentIcons.Outlined.History,
                enabled = canMutateSession,
                onClick = onSessions,
            )
            ActionRow(
                label = stringResource(R.string.providers_title),
                icon = AragentIcons.Outlined.Router,
                enabled = canMutateSession,
                onClick = onProviders,
            )
            ActionRow(
                label = stringResource(R.string.diagnostics_title),
                icon = AragentIcons.Outlined.Info,
                enabled = true,
                onClick = onDiagnostics,
            )
            HorizontalDivider(
                modifier = Modifier.padding(vertical = LocalAragentSpacingTokens.current.sm),
                color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha60),
            )
            Text(
                text = stringResource(R.string.appearance_title),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(
                    horizontal = LocalAragentSpacingTokens.current.lg,
                    vertical = LocalAragentSpacingTokens.current.xs,
                ),
            )
            ThemeModeRow(
                label = stringResource(R.string.theme_system),
                selected = themeMode == "system",
                onClick = { onThemeModeChange("system") },
            )
            ThemeModeRow(
                label = stringResource(R.string.theme_dark),
                selected = themeMode == "dark",
                onClick = { onThemeModeChange("dark") },
            )
            ThemeModeRow(
                label = stringResource(R.string.theme_graphite),
                selected = themeMode == "graphite",
                onClick = { onThemeModeChange("graphite") },
            )
            ThemeModeRow(
                label = stringResource(R.string.theme_light),
                selected = themeMode == "light",
                onClick = { onThemeModeChange("light") },
            )
            ThemeModeRow(
                label = stringResource(R.string.theme_dynamic),
                selected = themeMode == "dynamic",
                onClick = { onThemeModeChange("dynamic") },
            )
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun ThemeModeRow(label: String, selected: Boolean, onClick: () -> Unit) {
    val spacing = LocalAragentSpacingTokens.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            .padding(horizontal = spacing.lg, vertical = spacing.sm),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.bodyMedium,
            color = if (selected) {
                MaterialTheme.colorScheme.onSurface
            } else {
                MaterialTheme.colorScheme.onSurfaceVariant
            },
        )
        if (selected) {
            Icon(
                imageVector = AragentIcons.Outlined.Check,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.primary,
                modifier = Modifier.size(spacing.lg),
            )
        }
    }
}
