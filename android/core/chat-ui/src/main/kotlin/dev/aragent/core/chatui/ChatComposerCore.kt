package dev.aragent.core.chatui

import android.content.Context
import android.provider.Settings
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Send
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentColors
import dev.aragent.core.ui.LocalAragentSpacingTokens

/** Design standard §4: Send ↔ Stop crossfade/scale budget. */
private const val SEND_STOP_ANIM_MS = 120

/** Drag handle: Material bottom-sheet pill (32×4dp) with a 48dp touch strip. */
private val DRAG_HANDLE_WIDTH = 32.dp
private val DRAG_HANDLE_HEIGHT = 4.dp
private val DRAG_HANDLE_DRAG_THRESHOLD = 24.dp

/** Inline input height ceiling before the fullscreen handle appears. */
internal val ComposerInputMaxHeight = 280.dp

/** Fullscreen editor window: at least 320dp, at most 75% of screen
 *  height; past that the field scrolls internally. */
private val EXPANDED_INPUT_MIN_HEIGHT = 320.dp
private const val EXPANDED_INPUT_MAX_SCREEN_FRACTION = 0.75f

/** Field height ceiling: 280dp inline, 75% of the window in fullscreen.
 *  The same field stays composed across both heights. */
internal fun composerFieldMaxHeight(expanded: Boolean, screenHeightDp: Int): Dp =
    if (expanded) screenHeightDp.dp * EXPANDED_INPUT_MAX_SCREEN_FRACTION else ComposerInputMaxHeight

internal enum class ComposerAction { Send, Stop, Cancelling }

internal fun composerCanSend(
    enabled: Boolean,
    sendEnabled: Boolean,
    draft: String,
    hasAttachments: Boolean,
): Boolean = enabled && sendEnabled && (draft.isNotBlank() || hasAttachments)

/** One face-swapping primary button: aborting spinner while cancelling, a
 *  stop affordance while streaming an empty draft, otherwise send/steer
 *  (steer is the same send path when a running turn receives text). */
internal fun composerAction(
    streaming: Boolean,
    aborting: Boolean,
    draft: String,
    hasAttachments: Boolean,
): ComposerAction = when {
    streaming && aborting -> ComposerAction.Cancelling
    streaming && draft.isBlank() && !hasAttachments -> ComposerAction.Stop
    else -> ComposerAction.Send
}

/** Reduce Motion: system animator scale 0 disables all durations (§4). */
private fun isAnimatorDurationScaleZero(context: Context): Boolean = runCatching {
    Settings.Global.getFloat(
        context.contentResolver,
        Settings.Global.ANIMATOR_DURATION_SCALE,
        1f,
    ) == 0f
}.getOrDefault(false)
@Composable
@Suppress("LongParameterList", "LongMethod", "CyclomaticComplexMethod", "FunctionNaming")
fun ChatComposerCore(
    draft: String,
    sessionId: String? = null,
    streaming: Boolean,
    enabled: Boolean = true,
    sendEnabled: Boolean = true,
    placeholder: String = "",
    onDraftChange: (String) -> Unit,
    onSend: (String) -> Boolean,
    onAbort: () -> Unit,
    modifier: Modifier = Modifier,
    aborting: Boolean = false,
    queuedPrompts: List<String> = emptyList(),
    onDropQueued: ((Int) -> Unit)? = null,
    onAttachClick: (() -> Unit)? = null,
    /** File-document import callback; null hides the menu item. */
    onAttachFileClick: (() -> Unit)? = null,
    hasAttachments: Boolean = false,
    attachmentStrip: @Composable () -> Unit = {},
    /** Slash-menu entries; the bar renders while the draft is a bare `/query`. */
    slashCommands: List<ChatSlashCommand> = emptyList(),
    onSlashCommand: ((ChatSlashCommand) -> Unit)? = null,
    /** Pre-filtered `@` file suggestions for the trailing `@token`. */
    fileSuggestions: List<String> = emptyList(),
) {
    val canSend = composerCanSend(enabled, sendEnabled, draft, hasAttachments)
    val cancellingDescription = stringResource(R.string.cancelling_turn)
    val context = LocalContext.current
    val reduceMotion = remember(context) { isAnimatorDurationScaleZero(context) }
    val hapticFeedback = LocalHapticFeedback.current
    val submitDraft: () -> Unit = {
        if (canSend) {
            val text = draft
            // Optimistic send: clear the field in the same frame. onSend
            // is synchronous on the main thread, so on a false return the
            // field is still empty and the captured text can be restored.
            onDraftChange("")
            if (onSend(text)) {
                hapticFeedback.performHapticFeedback(HapticFeedbackType.Confirm)
            } else {
                onDraftChange(text)
            }
        }
    }
    val abortWithHaptic: () -> Unit = {
        hapticFeedback.performHapticFeedback(HapticFeedbackType.Confirm)
        onAbort()
    }
    val action = composerAction(streaming, aborting, draft, hasAttachments)
    val animMs = if (reduceMotion) 0 else SEND_STOP_ANIM_MS
    // The editor keeps a local TextFieldValue so selection ties to the
    // field; the VM draft stays the source of truth for the text. Local
    // field identity is keyed by sessionId so a session switch starts at
    // the end of the restored draft; external draft changes sync only when
    // the text actually differs, never resetting active IME composition.
    var fieldValue by remember(sessionId) {
        mutableStateOf(initialComposerFieldValue(draft))
    }
    SideEffect {
        if (draft != fieldValue.text) {
            fieldValue = syncComposerFieldValue(fieldValue, draft)
        }
    }
    // Phantom-cursor reset: when the IME hides, park the selection at the
    // end of the text so reopening the keyboard never restores a stale
    // cursor offset into the old draft.
    val imeInsets = WindowInsets.ime
    val density = LocalDensity.current
    LaunchedEffect(imeInsets, density) {
        var wasVisible = false
        snapshotFlow { imeInsets.getBottom(density) > 0 }.collect { visible ->
            if (wasVisible && !visible) {
                fieldValue = fieldValue.copy(
                    selection = TextRange(fieldValue.text.length),
                    composition = null,
                )
            }
            wasVisible = visible
        }
    }
    // Auxiliary strips above the editor fade/slide in briefly;
    // Reduce Motion collapses every duration to zero (§4).
    val stripEnter = fadeIn(tween(animMs)) +
        expandVertically(tween(animMs), expandFrom = Alignment.Bottom)
    val stripExit = fadeOut(tween(animMs)) +
        shrinkVertically(tween(animMs), shrinkTowards = Alignment.Bottom)
    var fullscreen by rememberSaveable { mutableStateOf(false) }
    // Handle visibility: fullscreen always shows it (rotation included);
    // inline shows it once the laid-out field overflows its 280dp cap.
    var fieldHasHiddenContent by remember { mutableStateOf(false) }
    val showFullscreenHandle = fullscreen || fieldHasHiddenContent
    LaunchedEffect(draft) {
        if (draft.isEmpty()) fullscreen = false
    }
    // Fullscreen editor swallows unconsumed vertical scroll at its edges
    // so overscroll does not leak into the chat LazyColumn behind it.
    val fullscreenBlocker = remember {
        object : NestedScrollConnection {
            override fun onPostScroll(
                consumed: Offset,
                available: Offset,
                source: NestedScrollSource,
            ): Offset = Offset(x = 0f, y = available.y)
        }
    }
    val fieldMaxHeight = composerFieldMaxHeight(
        expanded = fullscreen,
        screenHeightDp = LocalConfiguration.current.screenHeightDp,
    )
    // The ComposerPanel frame owns the fill, border, and content-size
    // animation; this row owns only the editor content.
    Column(
        modifier = modifier
            .fillMaxWidth()
            .then(if (fullscreen) Modifier.nestedScroll(fullscreenBlocker) else Modifier),
    ) {
        if (showFullscreenHandle) {
            ComposerFullscreenHandle(
                expanded = fullscreen,
                onToggle = { fullscreen = !fullscreen },
                onExpand = { fullscreen = true },
                onCollapse = { fullscreen = false },
            )
        }
        Column(modifier = Modifier.fillMaxWidth()) {
            AnimatedVisibility(
                visible = hasAttachments,
                enter = stripEnter,
                exit = stripExit,
            ) {
                attachmentStrip()
            }
            val slashQ = slashQuery(draft)
            val slashMatches = if (slashQ != null && onSlashCommand != null) {
                slashCommands
                    .filter { it.name.startsWith(slashQ, ignoreCase = true) }
                    .take(MAX_SLASH_SUGGESTIONS)
            } else {
                emptyList()
            }
            AnimatedVisibility(
                visible = slashMatches.isNotEmpty(),
                enter = stripEnter,
                exit = stripExit,
            ) {
                SlashAutocompleteBar(
                    suggestions = slashMatches,
                    onSelect = { command ->
                        onSlashCommand?.invoke(command)
                        onDraftChange("")
                    },
                )
            }
            val atTok = atToken(draft)
            AnimatedVisibility(
                visible = atTok != null && fileSuggestions.isNotEmpty(),
                enter = stripEnter,
                exit = stripExit,
            ) {
                AtFileAutocompleteBar(
                    suggestions = fileSuggestions,
                    onSelect = { path ->
                        val token = atToken(fieldValue.text) ?: atTok
                        if (token != null) {
                            val updated = replaceAtTokenEdit(fieldValue, token.first, path)
                            fieldValue = updated
                            if (updated.text != draft) onDraftChange(updated.text)
                        }
                    },
                )
            }
            AnimatedVisibility(
                visible = queuedPrompts.isNotEmpty(),
                enter = stripEnter,
                exit = stripExit,
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(
                            horizontal = LocalAragentSpacingTokens.current.sm,
                            vertical = LocalAragentSpacingTokens.current.xs,
                        ),
                    verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                ) {
                    queuedPrompts.forEachIndexed { index, queued ->
                        QueuedPromptChip(
                            text = queued,
                            onRemove = onDropQueued?.let { drop -> { drop(index) } },
                        )
                    }
                }
            }
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = LocalAragentSpacingTokens.current.sm),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = if (fullscreen) Alignment.Top else Alignment.Bottom,
                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xxs),
                ) {
                    if (onAttachClick != null || onAttachFileClick != null) {
                        ComposerImportMenu(
                            enabled = enabled,
                            onAttachImage = onAttachClick,
                            onAttachFile = onAttachFileClick,
                        )
                    }
                    BasicTextField(
                        value = fieldValue,
                        onValueChange = { updated ->
                            fieldValue = updated
                            if (updated.text != draft) onDraftChange(updated.text)
                        },
                        enabled = enabled,
                        // Borderless field between attach and send: the
                        // framed panel owns the fill, the field owns only
                        // the middle of the editor row. Enter inserts a
                        // newline; Ctrl+Enter submits from a hardware
                        // keyboard, the send button covers touch/IME.
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(
                                min = if (fullscreen) {
                                    minOf(EXPANDED_INPUT_MIN_HEIGHT, fieldMaxHeight)
                                } else {
                                    Dp.Unspecified
                                },
                                max = fieldMaxHeight,
                            )
                            .onPreviewKeyEvent { event ->
                                val primary = event.key == Key.Enter ||
                                    event.key == Key.NumPadEnter
                                if (
                                    event.type == KeyEventType.KeyDown &&
                                    event.isCtrlPressed &&
                                    primary
                                ) {
                                    submitDraft()
                                    true
                                } else {
                                    false
                                }
                            },
                        textStyle = MaterialTheme.typography.bodyMedium.copy(
                            color = if (enabled) {
                                MaterialTheme.colorScheme.onSurface
                            } else {
                                LocalAragentColors.current.disabled
                            },
                        ),
                        onTextLayout = { result ->
                            fieldHasHiddenContent = !fullscreen && result.didOverflowHeight
                        },
                        cursorBrush = SolidColor(MaterialTheme.colorScheme.onSurface),
                        decorationBox = { innerTextField ->
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
                                    .padding(vertical = LocalAragentSpacingTokens.current.sm),
                                verticalAlignment = if (fullscreen) Alignment.Top else Alignment.Bottom,
                            ) {
                                Box(modifier = Modifier.weight(1f)) {
                                    if (fieldValue.text.isEmpty() && placeholder.isNotBlank()) {
                                        Text(
                                            text = placeholder,
                                            style = MaterialTheme.typography.bodyMedium,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                    innerTextField()
                                }
                            }
                        },
                    )
                    Button(
                        onClick = when (action) {
                            ComposerAction.Cancelling -> ({})
                            ComposerAction.Stop -> abortWithHaptic
                            ComposerAction.Send -> submitDraft
                        },
                        enabled = when (action) {
                            ComposerAction.Cancelling -> false
                            ComposerAction.Stop -> enabled
                            ComposerAction.Send -> canSend
                        },
                        modifier = Modifier
                            .size(LocalAragentDimensTokens.current.touchTarget)
                            .then(
                                if (action == ComposerAction.Cancelling) {
                                    Modifier.semantics {
                                        contentDescription = cancellingDescription
                                    }
                                } else {
                                    Modifier
                                },
                            ),
                        // Calm tonal send/stop face on the panel surface:
                        // never a solid onSurface white pill; semantics
                        // stay on the icon (send/steer/stop/cancelling).
                        colors = ButtonDefaults.buttonColors(
                            containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
                            contentColor = MaterialTheme.colorScheme.onSurface,
                            disabledContainerColor = MaterialTheme.colorScheme.surfaceContainerHighest,
                            disabledContentColor = LocalAragentColors.current.disabled,
                        ),
                        contentPadding = PaddingValues(0.dp),
                    ) {
                        AnimatedContent(
                            targetState = action,
                            transitionSpec = {
                                (fadeIn(tween(animMs)) + scaleIn(tween(animMs), initialScale = 0.88f))
                                    .togetherWith(
                                        fadeOut(tween(animMs)) + scaleOut(tween(animMs), targetScale = 0.88f),
                                    )
                            },
                            label = "composerAction",
                        ) { state ->
                            when (state) {
                                ComposerAction.Cancelling -> CircularProgressIndicator(
                                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                                    strokeWidth = 2.dp,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                ComposerAction.Stop -> Icon(
                                    AragentIcons.Outlined.Stop,
                                    contentDescription = stringResource(R.string.stop_turn),
                                )
                                ComposerAction.Send -> Icon(
                                    Icons.AutoMirrored.Rounded.Send,
                                    contentDescription = stringResource(
                                        if (streaming) R.string.steer_message else R.string.send,
                                    ),
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Suppress("FunctionNaming")
private fun Modifier.composerHandleGesture(
    dragThreshold: Float,
    isExpanded: () -> Boolean,
    onToggle: () -> Unit,
    onExpand: () -> Unit,
    onCollapse: () -> Unit,
): Modifier = pointerInput(dragThreshold) {
    awaitEachGesture {
        val down = awaitFirstDown(requireUnconsumed = false)
        down.consume()
        var dragY = 0f
        var lastY = down.position.y
        var released = false
        while (!released) {
            val event = awaitPointerEvent()
            val change = event.changes.firstOrNull { it.id == down.id }
            if (change == null) {
                released = true
            } else if (!change.pressed) {
                dragY += change.position.y - lastY
                change.consume()
                released = true
            } else {
                dragY += change.position.y - lastY
                lastY = change.position.y
                change.consume()
            }
        }
        if (kotlin.math.abs(dragY) < viewConfiguration.touchSlop) {
            onToggle()
        } else if (dragY <= -dragThreshold && !isExpanded()) {
            onExpand()
        } else if (dragY >= dragThreshold && isExpanded()) {
            onCollapse()
        }
    }
}

/** Centered fullscreen handle above the editor; click toggles, vertical
 *  drag expands on upward and collapses on downward past the threshold.
 *  Toggling only changes the field's height constraint, never its
 *  composition identity, so the draft text survives. */
@Composable
@Suppress("FunctionNaming")
private fun ComposerFullscreenHandle(
    expanded: Boolean,
    onToggle: () -> Unit,
    onExpand: () -> Unit,
    onCollapse: () -> Unit,
) {
    val description = stringResource(
        if (expanded) R.string.composer_collapse_input else R.string.composer_expand_input,
    )
    val density = LocalDensity.current
    val hapticFeedback = LocalHapticFeedback.current
    val dragThreshold = with(density) { DRAG_HANDLE_DRAG_THRESHOLD.toPx() }
    val currentExpanded by rememberUpdatedState(expanded)
    val currentToggle by rememberUpdatedState(onToggle)
    val currentExpand by rememberUpdatedState(onExpand)
    val currentCollapse by rememberUpdatedState(onCollapse)
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .height(LocalAragentDimensTokens.current.touchTarget)
            .semantics(mergeDescendants = true) {
                contentDescription = description
                role = Role.Button
                onClick {
                    hapticFeedback.performHapticFeedback(HapticFeedbackType.Confirm)
                    currentToggle()
                    true
                }
            }
            .composerHandleGesture(
                dragThreshold = dragThreshold,
                isExpanded = { currentExpanded },
                onToggle = {
                    hapticFeedback.performHapticFeedback(HapticFeedbackType.Confirm)
                    currentToggle()
                },
                onExpand = {
                    hapticFeedback.performHapticFeedback(HapticFeedbackType.Confirm)
                    currentExpand()
                },
                onCollapse = {
                    hapticFeedback.performHapticFeedback(HapticFeedbackType.Confirm)
                    currentCollapse()
                },
            ),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .size(width = DRAG_HANDLE_WIDTH, height = DRAG_HANDLE_HEIGHT)
                .background(
                    color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.4f),
                    shape = RoundedCornerShape(DRAG_HANDLE_HEIGHT / 2),
                ),
        )
    }
}

/** `+` import affordance: one menu item per available attachment source. */
@Composable
@Suppress("FunctionNaming")
private fun ComposerImportMenu(
    enabled: Boolean,
    onAttachImage: (() -> Unit)?,
    onAttachFile: (() -> Unit)?,
) {
    var menuOpen by remember { mutableStateOf(false) }
    Box {
        IconButton(
            onClick = { menuOpen = true },
            enabled = enabled,
            modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
        ) {
            Icon(
                imageVector = AragentIcons.Outlined.Plus,
                contentDescription = stringResource(R.string.attach),
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
            )
        }
        DropdownMenu(
            expanded = menuOpen,
            onDismissRequest = { menuOpen = false },
        ) {
            if (onAttachImage != null) {
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.attach_image)) },
                    onClick = {
                        menuOpen = false
                        onAttachImage()
                    },
                )
            }
            if (onAttachFile != null) {
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.attach_file)) },
                    onClick = {
                        menuOpen = false
                        onAttachFile()
                    },
                )
            }
        }
    }
}

/** Max slash-menu rows shown above the editor. */
private const val MAX_SLASH_SUGGESTIONS = 5

/** Trailing `@token` query for slash detection: the whole draft is
 *  `/query` (no spaces/newlines); returns the query without `/`. */
fun slashQuery(draft: String): String? =
    if (draft.startsWith("/") && draft.none { it.isWhitespace() }) draft.substring(1) else null

/** Trailing `@token` in [draft]: `(atIndex, token)` when the last `@`
 *  starts a whitespace-free tail token at a word boundary. */
fun atToken(draft: String): Pair<Int, String>? {
    val at = draft.lastIndexOf('@')
    val token = if (at >= 0) draft.substring(at + 1) else ""
    val boundary = at == 0 || (at > 0 && draft[at - 1].isWhitespace())
    return if (at >= 0 && boundary && token.none { it.isWhitespace() }) at to token else null
}

/** Initial local field value for a session: cursor at the draft end. */
internal fun initialComposerFieldValue(draft: String): TextFieldValue =
    TextFieldValue(text = draft, selection = TextRange(draft.length))

/**
 * Syncs the local field from external draft truth only when the text
 * differs (matching text leaves the live IME composition untouched).
 * Prefix inserts (quote prepend, restored queue text) place the cursor
 * right after the inserted fragment; other replacements clamp the old
 * cursor; clearing the draft collapses the cursor to 0.
 */
internal fun syncComposerFieldValue(
    current: TextFieldValue,
    draft: String,
): TextFieldValue {
    if (current.text == draft) return current
    val cursor = when {
        draft.isEmpty() -> 0
        current.text.isNotEmpty() &&
            draft.length > current.text.length &&
            draft.endsWith(current.text) -> draft.length - current.text.length
        current.text.isBlank() -> draft.length
        else -> current.selection.end.coerceIn(0, draft.length)
    }
    return current.copy(
        text = draft,
        selection = TextRange(cursor),
        composition = null,
    )
}

/**
 * Replaces the `@token` starting at [atIndex] with `@path ` up to
 * [cursor] (default: draft end). Text after the cursor — including the
 * token tail when the cursor sits inside the token — is preserved.
 */
fun replaceAtToken(
    draft: String,
    atIndex: Int,
    path: String,
    cursor: Int = draft.length,
): String {
    val start = atIndex.coerceIn(0, draft.length)
    val end = cursor.coerceIn(start, draft.length)
    return draft.substring(0, start) + "@" + path + " " + draft.substring(end)
}

/** [replaceAtToken] as a local field edit: selection collapses with the
 *  cursor right after the inserted `@path ` fragment. */
internal fun replaceAtTokenEdit(
    value: TextFieldValue,
    atIndex: Int,
    path: String,
): TextFieldValue {
    val start = atIndex.coerceIn(0, value.text.length)
    val fragment = "@$path "
    return TextFieldValue(
        text = replaceAtToken(value.text, atIndex, path, cursor = value.selection.end),
        selection = TextRange(start + fragment.length),
        composition = null,
    )
}

/** Slash-menu rows above the editor (max 5 matches). */
@Composable
private fun SlashAutocompleteBar(
    suggestions: List<ChatSlashCommand>,
    onSelect: (ChatSlashCommand) -> Unit,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        tonalElevation = 4.dp,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(vertical = 4.dp)) {
            suggestions.forEach { command ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { onSelect(command) }
                        .padding(horizontal = 14.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = "/${command.name.removePrefix("/")}",
                        style = MaterialTheme.typography.labelLarge,
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                    )
                    if (command.description.isNotBlank()) {
                        Text(
                            text = command.description,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    } else {
                        Spacer(Modifier.weight(1f))
                    }
                }
            }
        }
    }
}

/** `@`-file suggestion rows above the editor. */
@Composable
private fun AtFileAutocompleteBar(
    suggestions: List<String>,
    onSelect: (String) -> Unit,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        tonalElevation = 4.dp,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(vertical = 4.dp)) {
            suggestions.forEach { path ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { onSelect(path) }
                        .padding(horizontal = 14.dp, vertical = 6.dp),
                ) {
                    Text(
                        text = "@$path",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

/** One queued prompt above the composer with a per-item remove ×. */
@Composable
private fun QueuedPromptChip(
    text: String,
    onRemove: (() -> Unit)?,
) {
    Surface(
        shape = MaterialTheme.shapes.small,
        color = MaterialTheme.colorScheme.surfaceContainer,
        contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.padding(
                start = LocalAragentSpacingTokens.current.md,
                end = if (onRemove != null) {
                    LocalAragentSpacingTokens.current.xs
                } else {
                    LocalAragentSpacingTokens.current.md
                },
            ),
        ) {
            Text(
                text = stringResource(R.string.queued_prompt_label, text),
                style = MaterialTheme.typography.bodySmall,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (onRemove != null) {
                IconButton(
                    onClick = onRemove,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                ) {
                    // 12dp remove glyph (design standard §6 slot-3 icon size).
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = stringResource(R.string.queued_prompt_remove),
                        modifier = Modifier.size(12.dp),
                    )
                }
            }
        }
    }
}
