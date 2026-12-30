package dev.aragent.core.chatui

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import dev.aragent.core.ui.LocalAragentSpacingTokens

/** Four-state indicator mapping from the chat status kind. */
internal fun composerIndicatorState(statusKind: ChatStatusKind): ComposerIndicatorState = when (statusKind) {
    ChatStatusKind.Ready, ChatStatusKind.Stopped -> ComposerIndicatorState.Idle
    ChatStatusKind.Working -> ComposerIndicatorState.Working
    ChatStatusKind.Paused -> ComposerIndicatorState.Waiting
    ChatStatusKind.Unreachable -> ComposerIndicatorState.Error
}

/** One-word permission-mode label key for the compact composer row. */
internal fun permissionModeShortLabelKey(mode: String): String? = permissionModeLabelKey(mode)

/** One-word permission-mode label (YOLO/Auto/Ask/Read; localized);
 *  unknown wire values render verbatim. */
@Composable
internal fun permissionModeShortLabel(mode: String): String = when (permissionModeShortLabelKey(mode)) {
    "yolo" -> stringResource(R.string.permission_mode_short_yolo)
    "accept" -> stringResource(R.string.permission_mode_short_accept)
    "prompt" -> stringResource(R.string.permission_mode_short_prompt)
    "readonly" -> stringResource(R.string.permission_mode_short_readonly)
    else -> mode
}

/**
 * Unified two-row composer window: the editor row ([ChatComposerCore])
 * above the status row ([ChatStatusBar]) inside one outlined frame.
 *
 * The frame owns the fill, border, and IME inset for both rows, and
 * animates the window height so inline growth (up to 280dp) and the
 * fullscreen toggle transition without replacing the text field.
 */
@Composable
@Suppress("FunctionNaming")
fun ComposerPanel(
    modifier: Modifier = Modifier,
    applyImePadding: Boolean = true,
    statusRow: @Composable () -> Unit,
    editorRow: @Composable () -> Unit,
) {
    Surface(
        modifier = modifier
            .fillMaxWidth()
            .navigationBarsPadding()
            .then(if (applyImePadding) Modifier.imePadding() else Modifier),
        shape = MaterialTheme.shapes.large,
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        border = BorderStroke(
            LocalAragentSpacingTokens.current.hairline,
            MaterialTheme.colorScheme.outlineVariant,
        ),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .animateContentSize(),
        ) {
            editorRow()
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
            statusRow()
        }
    }
}
