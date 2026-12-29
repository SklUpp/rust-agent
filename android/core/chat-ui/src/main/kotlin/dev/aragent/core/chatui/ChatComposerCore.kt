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
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Send
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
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
import androidx.compose.ui.input.pointer.PointerId
import androidx.compose.ui.input.pointer.PointerInputScope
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
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentColors
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.tnum

/** Design standard §4: Send ↔ Stop crossfade/scale budget. */
private const val SEND_STOP_ANIM_MS = 120

/** Drag handle: Material bottom-sheet pill (32×4dp) with a 48dp touch strip. */
private val DRAG_HANDLE_WIDTH = 32.dp
private val DRAG_HANDLE_HEIGHT = 4.dp
private val DRAG_HANDLE_DRAG_THRESHOLD = 24.dp

/** Expanded editor window: at least 320dp, at most 75% of screen height;
 *  past that the field scrolls internally. */
private val EXPANDED_INPUT_MIN_HEIGHT = 320.dp
private const val EXPANDED_INPUT_MAX_SCREEN_FRACTION = 0.75f

private enum class ComposerAction { Send, Stop, Cancelling }

/** Reduce Motion: system animator scale 0 disables all durations (§4). */
private fun isAnimatorDurationScaleZero(context: Context): Boolean = runCatching {
    Settings.Global.getFloat(
        context.contentResolver,
        Settings.Global.ANIMATOR_DURATION_SCALE,
        1f,
    ) == 0f
}.getOrDefault(false)
@Composable
fun ChatComposerCore(
    draft: String,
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
    maxLines: Int = 6,
    applyImePadding: Boolean = true,
    onAttachClick: (() -> Unit)? = null,
    /** File-document import callback; null hides the menu item. */
    onAttachFileClick: (() -> Unit)? = null,
    hasAttachments: Boolean = false,
    attachmentStrip: @Composable () -> Unit = {},
    /** Small caption under the editor (e.g. `default | <model>`); null hides it. */
    modelCaption: String? = null,
    onModelCaptionClick: (() -> Unit)? = null,
    /** Thinking effort ladder for the selected model; the selector
     *  row renders only when non-empty and a change callback exists. */
    thinkingLevels: List<String> = emptyList(),
    thinkingLevel: String? = null,
    onThinkingLevelChange: ((String?) -> Unit)? = null,
    /** Slash-menu entries; the bar renders while the draft is a bare `/query`. */
    slashCommands: List<ChatSlashCommand> = emptyList(),
    onSlashCommand: ((ChatSlashCommand) -> Unit)? = null,
    /** Pre-filtered `@` file suggestions for the trailing `@token`. */
    fileSuggestions: List<String> = emptyList(),
) {
    val canSend = enabled && sendEnabled && (draft.isNotBlank() || hasAttachments)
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
    val action = when {
        streaming && aborting -> ComposerAction.Cancelling
        streaming && draft.isBlank() && !hasAttachments -> ComposerAction.Stop
        else -> ComposerAction.Send
    }
    val animMs = if (reduceMotion) 0 else SEND_STOP_ANIM_MS
    // Auxiliary strips above the editor fade/slide in briefly;
    // Reduce Motion collapses every duration to zero (§4).
    val stripEnter = fadeIn(tween(animMs)) +
        expandVertically(tween(animMs), expandFrom = Alignment.Bottom)
    val stripExit = fadeOut(tween(animMs)) +
        shrinkVertically(tween(animMs), shrinkTowards = Alignment.Bottom)
    val collapsedMaxLines = maxLines.coerceAtLeast(1)
    var expanded by rememberSaveable { mutableStateOf(false) }
    // Handle visibility: expanded always shows it (rotation included);
    // collapsed shows it when the laid-out field hit the line cap AND
    // the draft actually has hidden content. onTextLayout survives
    // rotation via recomposition; the cap check needs both signals
    // because lineCount is capped at maxLines on the String path.
    var fieldHasHiddenContent by remember { mutableStateOf(false) }
    val showDragHandle = expanded || fieldHasHiddenContent
    LaunchedEffect(draft) {
        if (draft.isEmpty()) expanded = false
    }
    // Expanded editor swallows unconsumed vertical scroll at its edges
    // so overscroll does not leak into the chat LazyColumn behind it.
    val expandedBlocker = remember {
        object : NestedScrollConnection {
            override fun onPostScroll(
                consumed: Offset,
                available: Offset,
                source: NestedScrollSource,
            ): Offset = Offset(x = 0f, y = available.y)
        }
    }
    val expandedMaxHeight =
        LocalConfiguration.current.screenHeightDp.dp * EXPANDED_INPUT_MAX_SCREEN_FRACTION
    // animateContentSize is intentionally NOT used on this container:
    // animating the text field's parent fights IME layout on 90 Hz.
    Surface(
        shape = RoundedCornerShape(
            topStart = 28.dp,
            topEnd = 28.dp,
            bottomStart = 0.dp,
            bottomEnd = 0.dp,
        ),
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        tonalElevation = 2.dp,
        modifier = modifier
            .fillMaxWidth()
            .then(if (expanded) Modifier.nestedScroll(expandedBlocker) else Modifier)
            .then(if (applyImePadding) Modifier.imePadding() else Modifier),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            if (showDragHandle) {
                ComposerDragHandle(
                    expanded = expanded,
                    onToggle = { expanded = !expanded },
                    onExpand = { expanded = true },
                    onCollapse = { expanded = false },
                )
            }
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
                        if (atTok != null) onDraftChange(replaceAtToken(draft, atTok.first, path))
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
                BasicTextField(
                    value = draft,
                    onValueChange = onDraftChange,
                    enabled = enabled,
                    // Borderless field: the unified block owns the fill.
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(
                            min = if (expanded) EXPANDED_INPUT_MIN_HEIGHT else Dp.Unspecified,
                            max = if (expanded) expandedMaxHeight else Dp.Unspecified,
                        ),
                    textStyle = MaterialTheme.typography.bodyMedium.copy(
                        color = if (enabled) {
                            MaterialTheme.colorScheme.onSurface
                        } else {
                            LocalAragentColors.current.disabled
                        },
                    ),
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                    keyboardActions = KeyboardActions(
                        onSend = { submitDraft() },
                    ),
                    maxLines = if (expanded) Int.MAX_VALUE else collapsedMaxLines,
                    onTextLayout = { result ->
                        fieldHasHiddenContent = !expanded &&
                            result.lineCount >= collapsedMaxLines &&
                            result.getLineEnd(result.lineCount - 1) < draft.length
                    },
                    cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                    decorationBox = { innerTextField ->
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
                                .padding(
                                    horizontal = LocalAragentSpacingTokens.current.md,
                                    vertical = LocalAragentSpacingTokens.current.sm,
                                ),
                            verticalAlignment = if (expanded) Alignment.Top else Alignment.CenterVertically,
                        ) {
                            Box(modifier = Modifier.weight(1f)) {
                                if (draft.isEmpty() && placeholder.isNotBlank()) {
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
                            if (draft.isNotEmpty()) {
                                IconButton(
                                    onClick = { onDraftChange("") },
                                    enabled = enabled,
                                    modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                                ) {
                                    Icon(
                                        imageVector = Icons.Outlined.Close,
                                        contentDescription = stringResource(R.string.clear),
                                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconSmMd),
                                    )
                                }
                            }
                        }
                    },
                )
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(vertical = LocalAragentSpacingTokens.current.dense),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
                ) {
                    if (onAttachClick != null || onAttachFileClick != null) {
                        ComposerImportMenu(
                            enabled = enabled,
                            onAttachImage = onAttachClick,
                            onAttachFile = onAttachFileClick,
                        )
                    }
                    if (thinkingLevels.isNotEmpty() && onThinkingLevelChange != null) {
                        ThinkingLevelChip(
                            levels = thinkingLevels,
                            selected = thinkingLevel,
                            enabled = enabled,
                            onSelect = onThinkingLevelChange,
                        )
                    }
                    Spacer(modifier = Modifier.weight(1f))
                    Button(
                onClick = when (action) {
                    ComposerAction.Cancelling -> ({})
                    ComposerAction.Stop -> onAbort
                    ComposerAction.Send -> submitDraft
                },
                enabled = when (action) {
                    ComposerAction.Cancelling -> false
                    ComposerAction.Stop -> enabled
                    ComposerAction.Send -> canSend
                },
                modifier = Modifier
                    .then(
                        if (action == ComposerAction.Cancelling) {
                            Modifier.height(LocalAragentDimensTokens.current.touchTarget)
                        } else {
                            Modifier.size(LocalAragentDimensTokens.current.touchTarget)
                        },
                    )
                    .then(
                        if (action == ComposerAction.Cancelling) {
                            Modifier.semantics {
                                contentDescription = cancellingDescription
                            }
                        } else {
                            Modifier
                        },
                    ),
                // Stop/cancelling: neutral fill with the semantic error
                // accent; Send/Steer uses the full primary accent.
                colors = if (action == ComposerAction.Send) {
                    ButtonDefaults.buttonColors(
                        containerColor = MaterialTheme.colorScheme.onSurface,
                        contentColor = MaterialTheme.colorScheme.surface,
                    )
                } else {
                    ButtonDefaults.buttonColors(
                        containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
                        contentColor = MaterialTheme.colorScheme.error,
                        disabledContainerColor = MaterialTheme.colorScheme.surfaceContainerHighest,
                        disabledContentColor = LocalAragentColors.current.disabled,
                    )
                },
                contentPadding = if (action == ComposerAction.Cancelling) {
                    PaddingValues(horizontal = LocalAragentSpacingTokens.current.md)
                } else {
                    PaddingValues(0.dp)
                },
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
                        ComposerAction.Cancelling -> Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                        ) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                                strokeWidth = 2.dp,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            Text(
                                text = stringResource(R.string.stopping_turn),
                                style = MaterialTheme.typography.labelMedium,
                                maxLines = 1,
                            )
                        }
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
                if (!modelCaption.isNullOrBlank()) {
                    Text(
                        text = modelCaption,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
                        modifier = Modifier
                            .padding(bottom = LocalAragentSpacingTokens.current.xs)
                            .then(
                                if (onModelCaptionClick != null) {
                                    Modifier.clickable { onModelCaptionClick() }
                                } else {
                                    Modifier
                                },
                        )
                    )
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
        composerDragY(down.id, down.position.y) { released ->
            if (kotlin.math.abs(released) < viewConfiguration.touchSlop) {
                onToggle()
            } else if (released <= -dragThreshold && !isExpanded()) {
                onExpand()
            } else if (released >= dragThreshold && isExpanded()) {
                onCollapse()
            }
        }
    }
}

@Suppress("FunctionNaming")
private suspend fun PointerInputScope.composerDragY(
    pointerId: PointerId,
    startY: Float,
    onReleased: (Float) -> Unit,
) {
    var dragY = 0f
    var lastY = startY
    var released = false
    while (!released) {
        val event = awaitPointerEvent()
        val change = event.changes.firstOrNull { it.id == pointerId }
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
    onReleased(dragY)
}

/** Centered drag pill above the editor; click toggles, vertical drag
 *  expands on upward and collapses on downward past the threshold. */
@Composable
@Suppress("FunctionNaming")
private fun ComposerDragHandle(
    expanded: Boolean,
    onToggle: () -> Unit,
    onExpand: () -> Unit,
    onCollapse: () -> Unit,
) {
    val description = stringResource(
        if (expanded) R.string.composer_collapse_input else R.string.composer_expand_input,
    )
    val density = LocalDensity.current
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
                    currentToggle()
                    true
                }
            }
            .composerHandleGesture(
                dragThreshold = dragThreshold,
                isExpanded = { currentExpanded },
                onToggle = { currentToggle() },
                onExpand = { currentExpand() },
                onCollapse = { currentCollapse() },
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

/** Replaces the `@token` at [atIndex] with `@path ` (trailing space). */
fun replaceAtToken(draft: String, atIndex: Int, path: String): String =
    draft.substring(0, atIndex) + "@" + path + " "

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
                        color = MaterialTheme.colorScheme.primary,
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

/**
 * Compact cycling thinking selector: one chip showing the current
 * level; tapping advances to the next level (same cycle as the
 * `/thinking` slash command). Replaces the full-width chip row,
 * which cost a whole composer line (~48 dp) on every screen.
 */
@Composable
@Suppress("FunctionNaming")
private fun ThinkingLevelChip(
    levels: List<String>,
    selected: String?,
    enabled: Boolean,
    onSelect: (String?) -> Unit,
) {
    val effective = selected?.takeIf { it in levels } ?: levels.firstOrNull().orEmpty()
    FilterChip(
        selected = true,
        onClick = {
            // Cycle off the raw selection (as /thinking does):
            // unset/stale selection advances to the first level.
            val next = if (levels.isEmpty()) {
                null
            } else {
                levels[(levels.indexOf(selected) + 1).mod(levels.size)]
            }
            if (next != null) onSelect(next)
        },
        enabled = enabled && levels.size > 1,
        label = {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    text = "${stringResource(R.string.thinking_level_label)}: $effective",
                    style = MaterialTheme.typography.labelSmall.tnum,
                    maxLines = 1,
                )
                Spacer(modifier = Modifier.size(LocalAragentSpacingTokens.current.xxs))
                Icon(
                    imageVector = Icons.Outlined.KeyboardArrowDown,
                    contentDescription = null,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                )
            }
        },
    )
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
