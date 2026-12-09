package dev.aragent.feature.chat

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.ErrorBannerCard

@Composable
internal fun RetryBanner(state: ChatUiState, onAbortRetry: () -> Unit) {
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
internal fun TodoReminderCard(text: String, onDismiss: () -> Unit) {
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

/**
 * Runtime or provider failure banner. Quota/provider errors offer switching
 * model; every other failure opens the router panel.
 */
@Composable
internal fun ChatErrorBanner(
    message: String,
    onDismiss: () -> Unit,
    onSwitchModel: () -> Unit,
    onOpenRouter: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val isQuotaOrProvider = message.contains("429") ||
        message.contains("provider", ignoreCase = true)
    ErrorBannerCard(
        errorText = message,
        onDismiss = onDismiss,
        actionLabel = if (isQuotaOrProvider) "Switch model" else "Open Router",
        onAction = if (isQuotaOrProvider) onSwitchModel else onOpenRouter,
        modifier = modifier,
    )
}

