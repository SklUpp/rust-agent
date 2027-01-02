package dev.aragent.core.ui
import android.content.ClipData

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedContentTransitionScope
import androidx.compose.animation.ContentTransform
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Dialog open fade duration (ms); zero under Reduce Motion. */
private const val FULL_SCREEN_OPEN_FADE_MS = 100

/** Copy-to-check glyph swap duration (ms); zero under Reduce Motion. */
private const val COPY_GLYPH_SWAP_MS = 120

/** Full-screen dialog shell: title row (weight-1 title, optional subtitle,
 *  [headerActions], close) over a divider, with [content] filling the rest
 *  of the column (it gets [ColumnScope], so it can `Modifier.weight(1f)`). */
@Composable
@Suppress("LongParameterList", "LongMethod", "FunctionNaming")
fun FullScreenDialog(
    title: String,
    closeDescription: String,
    onDismiss: () -> Unit,
    subtitle: String? = null,
    headerMeta: (@Composable RowScope.() -> Unit)? = null,
    headerActions: @Composable RowScope.() -> Unit = {},
    wrapTitle: Boolean = false,
    showHeaderDivider: Boolean = true,
    content: @Composable ColumnScope.() -> Unit,
) {
    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        // Brief fade-in on open (100ms); Reduce Motion keeps it static.
        val reduceMotion = rememberReduceMotion()
        val openAlpha = remember { Animatable(if (reduceMotion) 1f else 0f) }
        LaunchedEffect(Unit) {
            if (reduceMotion) {
                openAlpha.snapTo(1f)
            } else {
                openAlpha.animateTo(1f, tween(FULL_SCREEN_OPEN_FADE_MS))
            }
        }
        Surface(
            color = MaterialTheme.colorScheme.background,
            modifier = Modifier
                .fillMaxSize()
                .graphicsLayer { alpha = openAlpha.value },
        ) {
            Column(modifier = Modifier.fillMaxSize()) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(
                            horizontal = LocalAragentSpacingTokens.current.sm,
                            vertical = 0.dp,
                        ),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                ) {
                    Text(
                        text = title,
                        style = MaterialTheme.typography.titleSmall,
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = if (wrapTitle) Int.MAX_VALUE else 1,
                        overflow = if (wrapTitle) TextOverflow.Clip else TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    if (subtitle != null) {
                        Text(
                            text = subtitle,
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    headerMeta?.invoke(this)
                    headerActions()
                    IconButton(
                        onClick = onDismiss,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Close,
                            contentDescription = closeDescription,
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                        )
                    }
                }
                if (showHeaderDivider) {
                    HorizontalDivider(
                        color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50),
                    )
                }
                content()
            }
        }
    }
}

/** Ephemeral "just copied" feedback state for [rememberCopiedState]:
 *  [markCopied] shows the feedback and restarts the reset timer, so a
 *  re-click extends it instead of letting the first timer clear it. */
class CopiedState internal constructor(
    internal val resetDelayMs: Long,
) {
    var copied by mutableStateOf(false)
        private set

    internal var generation by mutableIntStateOf(0)
        private set

    fun markCopied() {
        copied = true
        generation++
    }

    internal fun resetIfCurrent(gen: Int) {
        if (generation == gen) copied = false
    }
}

/** Remembered copied-feedback, reset after [resetDelayMs] (2000ms default)
 *  and reset when [text] changes. Drive it with [CopiedState.markCopied]. */
@Composable
fun rememberCopiedState(
    text: String? = null,
    resetDelayMs: Long = 2_000L,
): CopiedState {
    val state = remember(text, resetDelayMs) { CopiedState(resetDelayMs) }
    LaunchedEffect(state, state.generation) {
        if (state.copied && state.resetDelayMs > 0) {
            val gen = state.generation
            delay(state.resetDelayMs)
            state.resetIfCurrent(gen)
        }
    }
    return state
}

/** Clipboard writer shared by every copy site: launches
 *  the suspend clipboard write on the composition scope and runs
 *  [afterCopy] only after the write completes, preserving each former
 *  inline site's order (write, then feedback/menu dismissal). */
@Composable
fun rememberClipboardCopy(): (text: String, afterCopy: suspend () -> Unit) -> Unit {
    val clipboard = LocalClipboard.current
    val coroutineScope = rememberCoroutineScope()
    return remember(clipboard) {
        { text: String, afterCopy: suspend () -> Unit ->
            coroutineScope.launch {
                clipboard.setClipEntry(ClipEntry(ClipData.newPlainText(null, text)))
                afterCopy()
            }
        }
    }
}

enum class AragentCopyButtonVariant { Icon, Text }

/** The one copy button: copies [text] and swaps the copy glyph/label for a
 *  check/"Copied" for [resetDelayMs] (see [rememberCopiedState]).
 *  [AragentCopyButtonVariant.Icon] is an icon-only [IconButton] (touch
 *  target, descriptions default to the copy/copied strings);
 *  [AragentCopyButtonVariant.Text] is a [TextButton] with icon + label,
 *  where the icon description defaults to null (the label carries it)
 *  unless [contentDescription] is given. Empty [text] still renders —
 *  callers that must hide on empty guard at the call site. */
@Composable
fun AragentCopyButton(
    text: String,
    modifier: Modifier = Modifier,
    variant: AragentCopyButtonVariant = AragentCopyButtonVariant.Icon,
    contentDescription: String? = null,
    copiedDescription: String? = null,
    enabled: Boolean = true,
    tint: Color? = null,
    contentColor: Color? = null,
    labelStyle: TextStyle? = null,
    resetDelayMs: Long = 2_000L,
) {
    val copiedState = rememberCopiedState(text, resetDelayMs)
    val copyText = rememberClipboardCopy()
    val hapticFeedback = LocalHapticFeedback.current
    val reduceMotion = rememberReduceMotion()
    val swapMs = if (reduceMotion) 0 else COPY_GLYPH_SWAP_MS
    val copyDescription = contentDescription ?: stringResource(R.string.copy)
    val copiedDesc = copiedDescription ?: stringResource(R.string.copied)
    val onCopy = {
        copyText(text) {
            copiedState.markCopied()
            hapticFeedback.performHapticFeedback(HapticFeedbackType.Confirm)
        }
    }
    val copySwapTransition: AnimatedContentTransitionScope<Boolean>.() -> ContentTransform = {
        (fadeIn(tween(swapMs, easing = AragentMotion.standard)) +
            scaleIn(tween(swapMs, easing = AragentMotion.standard), initialScale = 0.88f))
            .togetherWith(
                fadeOut(tween(swapMs, easing = AragentMotion.standard)) +
                    scaleOut(tween(swapMs, easing = AragentMotion.standard), targetScale = 0.88f),
            )
    }
    when (variant) {
        AragentCopyButtonVariant.Icon -> IconButton(
            onClick = onCopy,
            enabled = enabled,
            modifier = modifier.size(LocalAragentDimensTokens.current.touchTarget),
        ) {
            AnimatedContent(
                targetState = copiedState.copied,
                transitionSpec = copySwapTransition,
                label = "copyGlyph",
            ) { copied ->
                Icon(
                    imageVector = if (copied) {
                        AragentIcons.Outlined.Check
                    } else {
                        AragentIcons.Outlined.ContentCopy
                    },
                    contentDescription = if (copied) copiedDesc else copyDescription,
                    // Unspecified while disabled so IconButton's disabled
                    // content color still dims the glyph.
                    tint = when {
                        tint != null -> tint
                        enabled -> MaterialTheme.colorScheme.onSurfaceVariant
                        else -> Color.Unspecified
                    },
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                )
            }
        }
        AragentCopyButtonVariant.Text -> TextButton(
            onClick = onCopy,
            enabled = enabled,
            colors = if (contentColor != null) {
                ButtonDefaults.textButtonColors(contentColor = contentColor)
            } else {
                ButtonDefaults.textButtonColors()
            },
            modifier = modifier,
        ) {
            AnimatedContent(
                targetState = copiedState.copied,
                transitionSpec = copySwapTransition,
                label = "copyGlyph",
            ) { copied ->
                Icon(
                    imageVector = if (copied) {
                        AragentIcons.Outlined.Check
                    } else {
                        AragentIcons.Outlined.ContentCopy
                    },
                    contentDescription = if (copied) {
                        copiedDescription
                    } else {
                        contentDescription
                    },
                    tint = tint ?: Color.Unspecified,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                )
            }
            Spacer(Modifier.width(LocalAragentSpacingTokens.current.xs))
            Text(
                text = if (copiedState.copied) {
                    stringResource(R.string.copied)
                } else {
                    stringResource(R.string.copy)
                },
                style = labelStyle ?: MaterialTheme.typography.labelLarge,
            )
        }
    }
}
