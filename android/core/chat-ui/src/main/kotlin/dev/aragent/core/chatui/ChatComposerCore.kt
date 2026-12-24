package dev.aragent.core.chatui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Send
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.AragentIcons

import androidx.compose.foundation.layout.Column
@Composable
fun ChatComposerCore(
    draft: String,
    streaming: Boolean,
    enabled: Boolean = true,
    sendEnabled: Boolean = true,
    placeholder: String = "",
    onDraftChange: (String) -> Unit,
    onSend: () -> Unit,
    onAbort: () -> Unit,
    modifier: Modifier = Modifier,
    aborting: Boolean = false,
    maxLines: Int = 6,
    applyImePadding: Boolean = true,
    onAttachClick: (() -> Unit)? = null,
    hasAttachments: Boolean = false,
    attachmentStrip: @Composable () -> Unit = {},
    /** Small caption under the editor (e.g. `default | <model>`); null hides it. */
    modelCaption: String? = null,
    onModelCaptionClick: (() -> Unit)? = null,
) {
    val canSend = enabled && sendEnabled && (draft.isNotBlank() || hasAttachments)
    val cancellingDescription = stringResource(R.string.cancelling_turn)
    Surface(
        // Blended/transparent dock: no common filled rectangle behind
        // the field pill and buttons; the pill keeps its own 28dp
        // shape and focus-only outline.
        color = androidx.compose.ui.graphics.Color.Transparent,
        tonalElevation = 0.dp,
        modifier = modifier
            .fillMaxWidth()
            .then(if (applyImePadding) Modifier.imePadding() else Modifier),
    ) {
        Column {
            attachmentStrip()
            Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.dense),
            verticalAlignment = Alignment.Bottom,
            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
        ) {
            if (onAttachClick != null) {
                IconButton(
                    onClick = onAttachClick,
                    enabled = enabled,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.AddPhotoAlternate,
                        contentDescription = stringResource(R.string.attach_image),
                        modifier = Modifier.size(22.dp),
                    )
                }
            }
            OutlinedTextField(
                value = draft,
                onValueChange = onDraftChange,
                enabled = enabled,
                modifier = Modifier.weight(1f),
                textStyle = MaterialTheme.typography.bodyMedium,
                placeholder = if (placeholder.isNotBlank()) {
                    { Text(text = placeholder) }
                } else {
                    null
                },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                keyboardActions = KeyboardActions(
                    onSend = { if (canSend) onSend() },
                ),
                shape = RoundedCornerShape(28.dp),
                // No fill contrast over the dock surface; outline only
                // on focus (unfocused/disabled borders transparent).
                colors = OutlinedTextFieldDefaults.colors(
                    focusedContainerColor = androidx.compose.ui.graphics.Color.Transparent,
                    unfocusedContainerColor = androidx.compose.ui.graphics.Color.Transparent,
                    disabledContainerColor = androidx.compose.ui.graphics.Color.Transparent,
                    focusedBorderColor = MaterialTheme.colorScheme.outlineVariant,
                    unfocusedBorderColor = androidx.compose.ui.graphics.Color.Transparent,
                    disabledBorderColor = androidx.compose.ui.graphics.Color.Transparent,
                ),
                maxLines = maxLines.coerceAtLeast(1),
                trailingIcon = if (draft.isNotEmpty()) {
                    {
                        IconButton(
                            onClick = { onDraftChange("") },
                            enabled = enabled,
                            modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Close,
                                contentDescription = stringResource(R.string.clear),
                                modifier = Modifier.size(LocalAragentSpacingTokens.current.lg),
                            )
                        }
                    }
                } else {
                    null
                },
            )
            val cancelling = streaming && aborting
            val showStop = !cancelling && streaming && draft.isBlank() && !hasAttachments
            FilledIconButton(
                onClick = if (showStop) onAbort else onSend,
                enabled = when {
                    cancelling -> enabled && !cancelling
                    showStop -> enabled
                    else -> canSend
                },
                modifier = Modifier
                    .size(LocalAragentDimensTokens.current.touchTarget)
                    .then(
                        if (cancelling) {
                            Modifier.semantics {
                                contentDescription = cancellingDescription
                            }
                        } else {
                            Modifier
                        },
                    ),
                // Circular stop/cancelling button: no left wall possible,
                // so neutral fill with the semantic color on the icon.
                colors = if (cancelling || showStop) {
                    IconButtonDefaults.filledIconButtonColors(
                        containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
                        contentColor = MaterialTheme.colorScheme.error,
                        disabledContainerColor = MaterialTheme.colorScheme.surfaceContainerHighest,
                        disabledContentColor = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    IconButtonDefaults.filledIconButtonColors()
                },
            ) {
                when {
                    cancelling -> CircularProgressIndicator(
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                        strokeWidth = 2.dp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    showStop -> Icon(AragentIcons.Outlined.Stop, contentDescription = stringResource(R.string.stop_turn))
                    else -> Icon(
                        Icons.AutoMirrored.Rounded.Send,
                        contentDescription = stringResource(if (streaming) R.string.steer_message else R.string.send),
                    )
                }
            }
            }
            if (!modelCaption.isNullOrBlank()) {
                Text(
                    text = modelCaption,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
                    modifier = Modifier
                        .padding(
                            start = LocalAragentSpacingTokens.current.sm,
                            bottom = LocalAragentSpacingTokens.current.xs,
                        )
                        .then(
                            if (onModelCaptionClick != null) {
                                Modifier.minimumInteractiveComponentSize()
                                    .clickable { onModelCaptionClick() }
                            } else {
                                Modifier
                            },
                        ),
                )
            }
        }
    }
}
