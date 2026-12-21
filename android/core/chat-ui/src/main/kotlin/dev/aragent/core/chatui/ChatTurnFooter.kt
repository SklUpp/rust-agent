package dev.aragent.core.chatui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.formatElapsed
import dev.aragent.core.ui.formatTokens

/**
 * Aggregate metadata for one conversation turn (a user prompt plus all
 * assistant/tool activity until the next user prompt).
 */
data class ChatTurnSummary(
    val startedAt: Long? = null,
    val finishedAt: Long? = null,
    val hasAssistant: Boolean = false,
    val tokensIn: Long? = null,
    val tokensOut: Long? = null,
    val cacheRead: Long? = null,
    val cacheWrite: Long? = null,
)

/**
 * Compact turn-level footer: local start time and wall-clock duration on the
 * left, aggregated token usage on the right. Message cards carry no per-message
 * time/token footer.
 */
@Composable
fun ChatTurnFooter(
    summary: ChatTurnSummary,
    modifier: Modifier = Modifier,
) {
    val startedAt = summary.startedAt
    val finishedAt = summary.finishedAt
    val time = remember(startedAt, finishedAt) {
        formatChatTime(startedAt ?: finishedAt)
    }
    val durationMs = if (startedAt != null && finishedAt != null) {
        finishedAt - startedAt
    } else {
        null
    }
    val timeParts = ArrayList<String>(2)
    time?.let { timeParts += it }
    durationMs?.takeIf { it > 0L }?.let { elapsed ->
        timeParts += if (elapsed < 1000L) "${elapsed}ms" else formatElapsed(elapsed)
    }
    val timeLabel = timeParts.joinToString(" · ")
    val metrics = turnMetricsText(summary)
    if (timeLabel.isEmpty() && metrics.isEmpty()) return
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 4.dp)
            .padding(top = 4.dp, bottom = 6.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.45f))
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.Top,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (timeLabel.isNotEmpty()) {
                Text(
                    text = timeLabel,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                )
            }
            if (metrics.isNotEmpty()) {
                Text(
                    text = metrics,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.End,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
            }
        }
    }
}

@Composable
private fun turnMetricsText(summary: ChatTurnSummary): String {
    if (!summary.hasAssistant) return ""
    val placeholder = stringResource(R.string.chat_metrics_placeholder)
    val parts = ArrayList<String>(4)
    parts += stringResource(
        R.string.chat_metrics_in,
        summary.tokensIn?.let { formatTokens(it) } ?: placeholder,
    )
    parts += stringResource(
        R.string.chat_metrics_out,
        summary.tokensOut?.let { formatTokens(it) } ?: placeholder,
    )
    val cacheRead = summary.cacheRead
    val cacheWrite = summary.cacheWrite
    if (cacheRead == null && cacheWrite == null) {
        parts += stringResource(R.string.chat_metrics_cache, placeholder)
    } else {
        cacheRead?.let { parts += stringResource(R.string.chat_metrics_cache_read, formatTokens(it)) }
        cacheWrite?.let { parts += stringResource(R.string.chat_metrics_cache_write, formatTokens(it)) }
    }
    return parts.joinToString(" · ")
}
