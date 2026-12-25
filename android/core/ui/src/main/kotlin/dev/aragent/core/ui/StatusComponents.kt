package dev.aragent.core.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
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
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

enum class StatusTone {
    Success,
    Warning,
    Error,
    Info,
    Neutral,
}

@Composable
fun StatusPill(
    label: String,
    tone: StatusTone,
    modifier: Modifier = Modifier,
    leadingDot: Boolean = true,
    loading: Boolean = false,
) {
    val statusColors = LocalStatusColors.current
    val dot = when (tone) {
        StatusTone.Success -> statusColors.success
        StatusTone.Warning -> statusColors.warning
        StatusTone.Error -> MaterialTheme.colorScheme.error
        StatusTone.Info -> statusColors.info
        StatusTone.Neutral -> MaterialTheme.colorScheme.onSurfaceVariant
    }
    val container = if (tone == StatusTone.Neutral) {
        MaterialTheme.colorScheme.surfaceContainerHighest
    } else {
        MaterialTheme.colorScheme.surfaceContainerHigh
    }
    val content = MaterialTheme.colorScheme.onSurfaceVariant
    AragentPill(
        text = label,
        modifier = modifier,
        container = container,
        contentColor = content,
        textStyle = MaterialTheme.typography.labelSmall,
        contentPadding = PaddingValues(
            horizontal = 10.dp,
            vertical = LocalAragentSpacingTokens.current.xxs,
        ),
        contentSpacing = LocalAragentSpacingTokens.current.dense,
        leading = {
            if (loading) {
                CircularProgressIndicator(
                    modifier = Modifier.size(10.dp),
                    strokeWidth = 1.8.dp,
                    color = dot,
                )
            } else if (leadingDot) {
                Box(
                    modifier = Modifier
                        .size(7.dp)
                        .clip(CircleShape)
                        .background(dot),
                )
            }
        },
    )
}

data class SummarizedError(
    val title: String,
    val summary: String,
    val hasDetails: Boolean,
)

private val httpStatusRegex = Regex("""HTTP status (\d{3})""")

private val modelFieldRegex = Regex(""""?model"?\s*:\s*"?([a-zA-Z0-9._:/-]+)"?""")

private val messageFieldRegex = Regex(""""message"\s*:\s*"((?:[^"\\]|\\.)*)"""")

fun summarizeError(raw: String): SummarizedError {
    val trimmed = raw.trim()
    val httpMatch = httpStatusRegex.find(trimmed)
    val modelMatch = modelFieldRegex.find(trimmed)
    val msgMatch = messageFieldRegex.find(trimmed)
    val decodedMsg = msgMatch?.groupValues?.get(1)
        ?.replace("\\n", " ")
        ?.replace("\\\"", "\"")
        ?.trim()

    val title = when {
        httpMatch?.groupValues?.get(1) == "429" -> "Rate limit exceeded (HTTP 429)"
        httpMatch != null -> "Provider error (HTTP ${httpMatch.groupValues[1]})"
        trimmed.contains("disconnected", ignoreCase = true) -> "Service disconnected"
        trimmed.contains("did not become ready", ignoreCase = true) -> "Router failed to start"
        else -> "Error"
    }

    val summary = when {
        !decodedMsg.isNullOrBlank() -> {
            val firstSentence = decodedMsg.lineSequence().firstOrNull().orEmpty().take(160)
            val modelSuffix = modelMatch?.groupValues?.get(1)?.let { " ($it)" }.orEmpty()
            "$firstSentence$modelSuffix"
        }
        trimmed.length > 160 -> trimmed.lineSequence().firstOrNull().orEmpty().take(160) + "…"
        else -> trimmed
    }

    val hasDetails = trimmed.length > summary.length + 12 || trimmed.contains('\n') || trimmed.contains('{')
    return SummarizedError(title = title, summary = summary, hasDetails = hasDetails)
}

/** Localized display title for the plain-English kernel titles produced by
 *  [summarizeError] (kept as the tested non-composable API); unknown
 *  titles pass through unchanged. */
@Composable
private fun localizedErrorTitle(title: String): String = when {
    title == "Rate limit exceeded (HTTP 429)" -> stringResource(R.string.error_title_rate_limit)
    title.startsWith("Provider error (HTTP ") -> stringResource(
        R.string.error_title_provider,
        title.removePrefix("Provider error (HTTP ").removeSuffix(")"),
    )
    title == "Service disconnected" -> stringResource(R.string.error_title_disconnected)
    title == "Router failed to start" -> stringResource(R.string.error_title_router_failed)
    title == "Error" -> stringResource(R.string.error_title_generic)
    else -> title
}

@Composable
fun ErrorBannerCard(
    errorText: String,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
    actionLabel: String? = null,
    onAction: (() -> Unit)? = null,
) {
    val parsed = remember(errorText) { summarizeError(errorText) }
    var expanded by rememberSaveable(errorText) { mutableStateOf(false) }

    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        contentColor = MaterialTheme.colorScheme.onSurface,
        shape = MaterialTheme.shapes.medium,
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(LocalAragentSpacingTokens.current.md),
            verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
            ) {
                Icon(
                    imageVector = AragentIcons.Outlined.ErrorOutline,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.error,
                    modifier = Modifier.padding(top = LocalAragentSpacingTokens.current.xxs).size(LocalAragentDimensTokens.current.iconMd),
                )
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xxs)) {
                    Text(
                        text = localizedErrorTitle(parsed.title),
                        style = MaterialTheme.typography.titleSmall,
                    )
                    Text(
                        text = parsed.summary,
                        style = MaterialTheme.typography.bodySmall,
                        maxLines = 3,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                IconButton(
                    onClick = onDismiss,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = stringResource(R.string.dismiss_error),
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconSmMd),
                    )
                }
            }

            AnimatedVisibility(visible = expanded) {
                Surface(
                    color = MaterialTheme.colorScheme.surfaceContainerHigh,
                    shape = MaterialTheme.shapes.small,
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 180.dp),
                ) {
                    SelectionContainer {
                        Text(
                            text = errorText,
                            style = AragentMono.body,
                            modifier = Modifier
                                .verticalScroll(rememberScrollState())
                                .horizontalScroll(rememberScrollState())
                                .padding(10.dp),
                        )
                    }
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (parsed.hasDetails) {
                    TextButton(
                        onClick = { expanded = !expanded },
                        colors = ButtonDefaults.textButtonColors(
                            contentColor = MaterialTheme.colorScheme.error,
                        ),
                    ) {
                        Icon(
                            imageVector = if (expanded) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                            contentDescription = null,
                            modifier = Modifier.size(LocalAragentDimensTokens.current.iconSmMd),
                        )
                        Spacer(Modifier.width(LocalAragentSpacingTokens.current.xs))
                        Text(stringResource(if (expanded) R.string.hide_details else R.string.details))
                    }
                }
                AragentCopyButton(
                    text = errorText,
                    variant = AragentCopyButtonVariant.Text,
                    contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Spacer(Modifier.weight(1f))
                if (actionLabel != null && onAction != null) {
                    FilledTonalButton(onClick = onAction) {
                        Text(actionLabel)
                    }
                }
            }
        }
    }
}

@Composable
fun NoticeBanner(
    text: String,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        contentColor = MaterialTheme.colorScheme.onSurface,
        shape = MaterialTheme.shapes.small,
        modifier = modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = LocalAragentSpacingTokens.current.md, vertical = LocalAragentSpacingTokens.current.sm),
            verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
        ) {
            Icon(
                imageVector = Icons.Outlined.Info,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconSmMd),
            )
            Text(
                text = text,
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.weight(1f),
            )
            IconButton(
                onClick = onDismiss,
                modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Close,
                    contentDescription = stringResource(R.string.dismiss),
                    modifier = Modifier.size(15.dp),
                )
            }
        }
    }
}

@Composable
fun EmptyStateCard(
    icon: ImageVector,
    title: String,
    subtitle: String,
    modifier: Modifier = Modifier,
    actionLabel: String? = null,
    onAction: (() -> Unit)? = null,
    content: (@Composable ColumnScope.() -> Unit)? = null,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = MaterialTheme.shapes.large,
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(LocalAragentSpacingTokens.current.xl),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Surface(
                color = MaterialTheme.colorScheme.surfaceContainerHigh,
                contentColor = MaterialTheme.colorScheme.onSurface,
                shape = CircleShape,
                modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
            ) {
                Box(contentAlignment = Alignment.Center) {
                    Icon(
                        imageVector = icon,
                        contentDescription = null,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconLg),
                    )
                }
            }
            Text(
                text = title,
                style = MaterialTheme.typography.titleMedium,
            )
            Text(
                text = subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (actionLabel != null && onAction != null) {
                Button(
                    onClick = onAction,
                    modifier = Modifier.padding(top = LocalAragentSpacingTokens.current.xs),
                ) {
                    Text(actionLabel)
                }
            }
            content?.invoke(this)
        }
    }
}
