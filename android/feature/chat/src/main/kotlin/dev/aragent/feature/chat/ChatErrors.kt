package dev.aragent.feature.chat

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.ui.AragentDimensTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.AragentSpacingTokens
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.formatElapsed

@Composable
internal fun RetryBanner(state: ChatUiState, onAbortRetry: () -> Unit) {
    val attempt = state.retryAttempt
    val max = state.retryMaxAttempts
    val label = when {
        attempt == null -> stringResource(R.string.retry_banner_waiting)
        max != null -> stringResource(R.string.retry_banner_attempt_of, attempt, max)
        else -> stringResource(R.string.retry_banner_attempt, attempt)
    }
    Surface(
        color = MaterialTheme.colorScheme.tertiaryContainer,
        contentColor = MaterialTheme.colorScheme.onTertiaryContainer,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(
                horizontal = AragentSpacingTokens.md,
                vertical = AragentSpacingTokens.xs,
            ),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
        ) {
            Icon(
                imageVector = Icons.Outlined.Refresh,
                contentDescription = null,
                modifier = Modifier.size(AragentSpacingTokens.lg),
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
                Text(stringResource(R.string.retry_banner_abort))
            }
        }
    }
}

@Composable
internal fun TurnErrorBanner(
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
            modifier = Modifier.padding(
                horizontal = AragentSpacingTokens.md,
                vertical = AragentSpacingTokens.xs,
            ),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
        ) {
            Icon(
                imageVector = AragentIcons.Outlined.ErrorOutline,
                contentDescription = null,
                modifier = Modifier.size(AragentSpacingTokens.lg),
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
            TextButton(onClick = onRetry) { Text(stringResource(R.string.retry)) }
            IconButton(
                onClick = onDismiss,
                modifier = Modifier.size(AragentDimensTokens.touchTarget),
            ) {
                Icon(
                    Icons.Outlined.Close,
                    contentDescription = stringResource(R.string.provider_error_dismiss),
                    modifier = Modifier.size(AragentSpacingTokens.lg),
                )
            }
        }
    }
}

@Composable
internal fun TodoReminderCard(text: String, onDismiss: () -> Unit) {
    Surface(
        color = MaterialTheme.colorScheme.tertiaryContainer,
        contentColor = MaterialTheme.colorScheme.onTertiaryContainer,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(
                horizontal = AragentSpacingTokens.md,
                vertical = AragentSpacingTokens.xs,
            ),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
        ) {
            Icon(
                AragentIcons.Outlined.Checklist,
                contentDescription = null,
                modifier = Modifier.size(AragentSpacingTokens.lg),
            )
            Text(text = text, style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(1f))
            TextButton(onClick = onDismiss) { Text(stringResource(R.string.dismiss)) }
        }
    }
}

/**
 * Structured 429/quota/cooldown failure. The title and reset hint are friendly;
 * the provider payload stays behind Details so the transcript is not a log dump.
 */
@Composable
internal fun ProviderErrorCard(
    info: ProviderErrorInfo,
    retryEnabled: Boolean,
    onRetry: () -> Unit,
    onSwitchModel: () -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var expanded by rememberSaveable(info.raw) { mutableStateOf(false) }
    val title = when (info.kind) {
        ProviderErrorKind.QUOTA -> stringResource(R.string.provider_error_quota_title)
        ProviderErrorKind.RATE_LIMIT -> stringResource(R.string.provider_error_rate_limit_title)
        ProviderErrorKind.MODEL_COOLDOWN -> stringResource(R.string.provider_error_cooldown_title)
    }
    val body = when (info.kind) {
        ProviderErrorKind.QUOTA -> stringResource(R.string.provider_error_quota_body)
        ProviderErrorKind.RATE_LIMIT -> stringResource(R.string.provider_error_rate_limit_body)
        ProviderErrorKind.MODEL_COOLDOWN -> stringResource(R.string.provider_error_cooldown_body)
    }
    val modelLabel = when {
        info.provider != null && info.model != null -> "${info.provider}/${info.model}"
        info.model != null -> info.model
        else -> info.provider
    }
    val resetLabel = when {
        info.retryAfterSeconds != null -> {
            val seconds = info.retryAfterSeconds.coerceAtLeast(1L)
            stringResource(R.string.provider_error_reset_in, formatElapsed(seconds * 1000L))
        }
        info.resetAt != null -> stringResource(R.string.provider_error_resets_at, info.resetAt)
        else -> null
    }
    val modelLine = if (modelLabel != null) {
        stringResource(R.string.provider_error_model_line, modelLabel)
    } else {
        null
    }
    val meta = listOfNotNull(modelLine, resetLabel).joinToString(" · ")

    Surface(
        color = MaterialTheme.colorScheme.errorContainer,
        contentColor = MaterialTheme.colorScheme.onErrorContainer,
        shape = MaterialTheme.shapes.medium,
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(AragentSpacingTokens.md),
            verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
            ) {
                Icon(
                    imageVector = AragentIcons.Outlined.ErrorOutline,
                    contentDescription = null,
                    modifier = Modifier
                        .padding(top = AragentSpacingTokens.xxs)
                        .size(AragentSpacingTokens.lg),
                )
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xxs),
                ) {
                    Text(text = title, style = MaterialTheme.typography.titleSmall)
                    Text(text = body, style = MaterialTheme.typography.bodySmall)
                    if (meta.isNotEmpty()) {
                        Text(
                            text = meta,
                            style = MaterialTheme.typography.labelSmall,
                        )
                    }
                    info.detail?.let { detail ->
                        Text(
                            text = detail,
                            style = MaterialTheme.typography.bodySmall,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                IconButton(
                    onClick = onDismiss,
                    modifier = Modifier.size(AragentDimensTokens.touchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = stringResource(R.string.provider_error_dismiss),
                        modifier = Modifier.size(AragentSpacingTokens.lg),
                    )
                }
            }

            AnimatedVisibility(visible = expanded) {
                Surface(
                    color = MaterialTheme.colorScheme.surface.copy(alpha = 0.55f),
                    shape = MaterialTheme.shapes.small,
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 160.dp),
                ) {
                    SelectionContainer {
                        Text(
                            text = info.raw,
                            style = AragentMono.body,
                            modifier = Modifier
                                .verticalScroll(rememberScrollState())
                                .horizontalScroll(rememberScrollState())
                                .padding(AragentSpacingTokens.sm),
                        )
                    }
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xs),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                TextButton(
                    onClick = { expanded = !expanded },
                    colors = ButtonDefaults.textButtonColors(
                        contentColor = MaterialTheme.colorScheme.onErrorContainer,
                    ),
                ) {
                    Icon(
                        imageVector = if (expanded) {
                            AragentIcons.Outlined.ExpandLess
                        } else {
                            AragentIcons.Outlined.ExpandMore
                        },
                        contentDescription = null,
                        modifier = Modifier.size(AragentSpacingTokens.lg),
                    )
                    Spacer(Modifier.width(AragentSpacingTokens.xxs))
                    Text(
                        if (expanded) {
                            stringResource(R.string.provider_error_hide_details)
                        } else {
                            stringResource(R.string.provider_error_details)
                        },
                    )
                }
                Spacer(Modifier.weight(1f))
                TextButton(
                    onClick = onSwitchModel,
                    enabled = retryEnabled,
                    colors = ButtonDefaults.textButtonColors(
                        contentColor = MaterialTheme.colorScheme.onErrorContainer,
                    ),
                ) {
                    Text(stringResource(R.string.provider_error_switch_model))
                }
                FilledTonalButton(onClick = onRetry, enabled = retryEnabled) {
                    Text(stringResource(R.string.provider_error_retry))
                }
            }
        }
    }
}

/**
 * Generic runtime failure banner. Provider payloads use [ProviderErrorCard]
 * instead; this keeps the router action for everything else.
 */
@Composable
internal fun ChatErrorBanner(
    message: String,
    onDismiss: () -> Unit,
    onOpenRouter: () -> Unit,
    modifier: Modifier = Modifier,
) {
    ErrorBannerCard(
        errorText = message,
        onDismiss = onDismiss,
        actionLabel = "Open Router",
        onAction = onOpenRouter,
        modifier = modifier,
    )
}
