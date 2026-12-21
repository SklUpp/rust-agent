package dev.aragent.core.chatui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentDimensTokens
import dev.aragent.core.ui.formatTokens

/**
 * Compact under-composer status bar: status accent, clickable model pill,
 * truncated session label, aggregate token totals and a trailing slot.
 */
@Composable
fun ChatStatusBar(
    status: String,
    active: Boolean,
    model: String,
    session: String,
    tokensIn: Long? = null,
    tokensOut: Long? = null,
    cacheRead: Long? = null,
    cacheWrite: Long? = null,
    onModelClick: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
    trailing: @Composable () -> Unit = {},
) {
    val statusColor = if (active) {
        MaterialTheme.colorScheme.primary
    } else {
        MaterialTheme.colorScheme.onSurfaceVariant
    }
    val modelDescription = stringResource(R.string.chat_status_model_description, model)
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Box(
            modifier = Modifier
                .size(8.dp)
                .background(statusColor, CircleShape),
        )
        Text(
            text = status,
            style = MaterialTheme.typography.labelSmall,
            color = statusColor,
            maxLines = 1,
        )
        if (model.isNotBlank()) {
            Box(
                modifier = Modifier
                    .heightIn(min = AragentDimensTokens.touchTarget)
                    .clickable(enabled = onModelClick != null) { onModelClick?.invoke() }
                    .semantics { contentDescription = modelDescription },
                contentAlignment = Alignment.Center,
            ) {
                Surface(
                    color = MaterialTheme.colorScheme.surfaceContainerHigh,
                    contentColor = MaterialTheme.colorScheme.onSurface,
                    shape = RoundedCornerShape(50),
                ) {
                    Text(
                        text = model,
                        style = MaterialTheme.typography.labelSmall,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier
                            .widthIn(max = 180.dp)
                            .padding(horizontal = 8.dp, vertical = 4.dp),
                    )
                }
            }
        }
        if (session.isNotBlank()) {
            Text(
                text = session,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
        } else {
            Box(modifier = Modifier.weight(1f))
        }
        val tokens = statusTokensText(tokensIn, tokensOut, cacheRead, cacheWrite)
        if (tokens.isNotEmpty()) {
            Text(
                text = tokens,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        trailing()
    }
}

@Composable
private fun statusTokensText(
    tokensIn: Long?,
    tokensOut: Long?,
    cacheRead: Long?,
    cacheWrite: Long?,
): String {
    val parts = ArrayList<String>(4)
    tokensIn?.let { parts += stringResource(R.string.chat_metrics_in, formatTokens(it)) }
    tokensOut?.let { parts += stringResource(R.string.chat_metrics_out, formatTokens(it)) }
    cacheRead?.let { parts += stringResource(R.string.chat_metrics_cache_read, formatTokens(it)) }
    cacheWrite?.let { parts += stringResource(R.string.chat_metrics_cache_write, formatTokens(it)) }
    return parts.joinToString(" · ")
}
