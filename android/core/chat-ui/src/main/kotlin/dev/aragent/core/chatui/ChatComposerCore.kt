package dev.aragent.core.chatui

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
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
import androidx.compose.ui.draw.clip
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
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMotion
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentColors
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.motionTween
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.rememberReduceMotion

/** Design standard §4: Send ↔ Stop crossfade/scale budget. */
private const val SEND_STOP_ANIM_MS = 120

/** Drag handle: Material bottom-sheet pill (32×4dp) with a 48dp touch strip. */
private val DRAG_HANDLE_WIDTH = 32.dp
private val DRAG_HANDLE_HEIGHT = 4.dp
private val DRAG_HANDLE_DRAG_THRESHOLD = 24.dp
private const val HANDLE_COLLAPSED_ALPHA = 0.4f
private const val HANDLE_EXPANDED_ALPHA = 0.75f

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

/** True exactly on the IME visible->hidden edge. */
internal fun imeDismissEdge(wasVisible: Boolean, isVisible: Boolean): Boolean =
    wasVisible && !isVisible

/** Painted send/stop chip inside the 48dp touch target. The attach
 *  (`+`) button paints the same 44dp tonal circle so both row-end
 *  controls share one visual size, one centering rule, and one edge
 *  inset: (48-44)/2 = 2dp inside the touch target. The row's own
 *  horizontal inset keeps the 44dp circles clear of the panel edges,
 *  while the 48dp [IconButton] target still owns the touch area. */
internal val COMPOSER_SEND_VISUAL_SIZE = 44.dp

/** Symmetric inset of the painted control circle inside the touch
 *  target: (touch − visual) / 2 on each side. */
internal fun composerControlVisualInset(touchTarget: Dp, visualSize: Dp): Dp =
    (touchTarget - visualSize) / 2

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

/** Steer mode is visually distinct only while a turn runs and the draft
 *  is non-empty — via the send-button container and the `»` placeholder
 *  prefix, never a border around the input row: the unframed panel
 *  carries no border at all (owner instruction, PLAN.md ATT-30 UI). */
internal fun composerSteerActive(streaming: Boolean, draft: String): Boolean =
    streaming && draft.isNotBlank()

/** Leading `»` marks the placeholder as steer input while a turn runs. */
internal fun composerSteerPlaceholder(placeholder: String, streaming: Boolean): String =
    if (streaming && placeholder.isNotBlank()) "» $placeholder" else placeholder

/** Send uses `primaryContainer` while steering a running turn. */
internal fun composerSendUsesPrimaryContainer(
    streaming: Boolean,
    action: ComposerAction,
): Boolean = streaming && action == ComposerAction.Send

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
    val reduceMotion = rememberReduceMotion()
    val hapticFeedback = LocalHapticFeedback.current
    val submitDraft: () -> Unit = {
        if (canSend) {
            val text = draft
            // VM draft stays the single source of truth: onSend owns the
            // clear on acceptance, so a rejected send never flashes an
            // intermediate empty draft.
            if (onSend(text)) {
                hapticFeedback.performHapticFeedback(HapticFeedbackType.Confirm)
            }
        }
    }
    val abortWithHaptic: () -> Unit = {
        hapticFeedback.performHapticFeedback(HapticFeedbackType.Confirm)
        onAbort()
    }
    val action = composerAction(streaming, aborting, draft, hasAttachments)
    val steerSend = composerSendUsesPrimaryContainer(streaming, action)
    val statusColors = LocalStatusColors.current
    val animMs = if (reduceMotion) 0 else SEND_STOP_ANIM_MS
    // The editor keeps a local TextFieldValue so selection ties to the
    // field; the VM draft stays the source of truth for the text. Local
    // field identity is keyed by sessionId so a session switch starts at
    // the end of the restored draft; external draft changes sync only when
    // the text actually differs, never resetting active IME composition.
    var rawFieldValue by remember(sessionId) {
        mutableStateOf(initialComposerFieldValue(draft))
    }
    // External draft truth is folded in during composition; user edits
    // write rawFieldValue directly, so no post-composition state mutation
    // (SideEffect) is needed and no extra frame is shown.
    val fieldValue = remember(rawFieldValue, draft) {
        if (rawFieldValue.text == draft) {
            rawFieldValue
        } else {
            syncComposerFieldValue(rawFieldValue, draft)
        }
    }
    // Realign the raw holder with the synced value: without this a
    // second consecutive external change (send-clear then quote)
    // syncs from stale pre-sync text/selection and misplaces the
    // cursor mid-text (ReviewAtt33Ux P2).
    LaunchedEffect(fieldValue) {
        if (rawFieldValue.text != fieldValue.text) {
            rawFieldValue = fieldValue
        }
    }
    // IME-hide edge only: park selection at end + clear focus.
    // latestFieldValue: the effect outlives text edits, so it must
    // read the current derived value, not the launch-time capture.
    val latestFieldValue by rememberUpdatedState(fieldValue)
    val imeInsets = WindowInsets.ime
    val density = LocalDensity.current
    val focusManager = LocalFocusManager.current
    LaunchedEffect(imeInsets, density, focusManager) {
        var wasVisible = false
        snapshotFlow { imeInsets.getBottom(density) > 0 }.collect { visible ->
            if (imeDismissEdge(wasVisible, visible)) {
                rawFieldValue = latestFieldValue.copy(
                    selection = TextRange(latestFieldValue.text.length),
                    composition = null,
                )
                focusManager.clearFocus()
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
    // The ComposerPanel surface owns the fill and content-size
    // animation; this row owns only the editor content.
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(vertical = LocalAragentSpacingTokens.current.xs)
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
                        applySlashCommand(command, onDraftChange, onSlashCommand)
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
                            rawFieldValue = updated
                            if (updated.text != draft) onDraftChange(updated.text)
                        }
                    },
                )
            }
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = LocalAragentSpacingTokens.current.sm),
            ) {
                val spacing = LocalAragentSpacingTokens.current
                val dimens = LocalAragentDimensTokens.current
                BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
                    val density = LocalDensity.current
                    val inputTextStyle = MaterialTheme.typography.bodyMedium.copy(
                        color = if (enabled) {
                            MaterialTheme.colorScheme.onSurface
                        } else {
                            LocalAragentColors.current.disabled
                        },
                    )
                    val textMeasurer = rememberTextMeasurer()
                    val hasAttach = onAttachClick != null || onAttachFileClick != null
                    val fullWidthPx = with(density) {
                        maxWidth.roundToPx().coerceAtLeast(1)
                    }
                    val fullTextLayout = remember(draft, fullWidthPx, inputTextStyle) {
                        if (draft.isEmpty()) {
                            null
                        } else {
                            textMeasurer.measure(
                                text = AnnotatedString(draft),
                                style = inputTextStyle,
                                softWrap = true,
                                constraints = Constraints(maxWidth = fullWidthPx),
                            )
                        }
                    }
                    val inputSpansFullWidth = fullscreen || draft.contains('\n') ||
                        (fullTextLayout?.lineCount ?: 1) > 1
                    val leftInset = if (hasAttach) dimens.touchTarget + spacing.xs else 0.dp
                    val rightInset = dimens.touchTarget + spacing.xs
                    val controlsHeightPx = with(density) { dimens.touchTarget.roundToPx() }
                    val lineHeightPx = fullTextLayout
                        ?.takeIf { it.lineCount > 0 }
                        ?.let { (it.getLineBottom(0) - it.getLineTop(0)).coerceAtLeast(1f) }
                        ?: 0f
                    // Overlay mode reserves one full-width line above the
                    // bottom control strip: the first line stays full width
                    // and only lines that actually reach the buttons narrow.
                    val overlayMinHeightPx = (if (fullscreen) {
                        with(density) {
                            minOf(EXPANDED_INPUT_MIN_HEIGHT, fieldMaxHeight).roundToPx()
                        }
                    } else {
                        controlsHeightPx + kotlin.math.ceil(lineHeightPx).toInt()
                    }).coerceAtLeast(controlsHeightPx)
                    val fieldMinHeight = with(density) {
                        if (fullscreen || inputSpansFullWidth) {
                            overlayMinHeightPx.toDp()
                        } else {
                            dimens.touchTarget
                        }
                    }
                    val wrapMetrics = ComposerWrapMetrics(
                        narrowWidthPx = with(density) {
                            (maxWidth - leftInset - rightInset).coerceAtLeast(0.dp).roundToPx()
                        },
                        minFieldHeightPx = overlayMinHeightPx,
                        maxFieldHeightPx = with(density) { fieldMaxHeight.roundToPx() },
                        controlsHeightPx = controlsHeightPx,
                        leftIndent = with(density) { leftInset.toSp() },
                    )
                    val expandedTransformation = remember(
                        draft,
                        fullTextLayout,
                        inputSpansFullWidth,
                        wrapMetrics,
                        inputTextStyle,
                    ) {
                        if (!inputSpansFullWidth || fullTextLayout == null) {
                            VisualTransformation.None
                        } else {
                            composerExpandedWrap(
                                originalText = draft,
                                fullLayout = fullTextLayout,
                                textMeasurer = textMeasurer,
                                style = inputTextStyle,
                                metrics = wrapMetrics,
                            )
                        }
                    }
                    val attachSlot: @Composable () -> Unit = {
                        if (onAttachClick != null || onAttachFileClick != null) {
                            ComposerImportMenu(
                                enabled = enabled,
                                onAttachImage = onAttachClick,
                                onAttachFile = onAttachFileClick,
                            )
                        }
                    }
                    val fieldSlot: @Composable (Modifier) -> Unit = { fieldModifier ->
                        BasicTextField(
                            value = fieldValue,
                            onValueChange = { updated ->
                                rawFieldValue = updated
                                if (updated.text != draft) onDraftChange(updated.text)
                            },
                            enabled = enabled,
                            // Borderless field: single-line stays between the
                            // attach/send controls; multi-line drafts use the
                            // full width while the overlaid bottom controls
                            // narrow only the lines that intersect them.
                            visualTransformation = expandedTransformation,
                            modifier = fieldModifier
                                .heightIn(
                                    min = fieldMinHeight,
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
                            textStyle = inputTextStyle,
                            onTextLayout = { result ->
                                fieldHasHiddenContent = !fullscreen && result.didOverflowHeight
                            },
                            cursorBrush = SolidColor(MaterialTheme.colorScheme.onSurface),
                            decorationBox = { innerTextField ->
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .heightIn(min = fieldMinHeight),
                                    verticalAlignment = if (fullscreen || inputSpansFullWidth) {
                                        Alignment.Top
                                    } else {
                                        Alignment.CenterVertically
                                    },
                                ) {
                                    Box(modifier = Modifier.weight(1f)) {
                                        if (fieldValue.text.isEmpty() && placeholder.isNotBlank()) {
                                            Text(
                                                text = composerSteerPlaceholder(placeholder, streaming),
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
                    }
                    val actionContainer = when {
                        action == ComposerAction.Cancelling ->
                            MaterialTheme.colorScheme.surfaceContainerHighest
                        action == ComposerAction.Stop ->
                            statusColors.warningContainer
                        !enabled && action == ComposerAction.Send && !canSend ->
                            MaterialTheme.colorScheme.surfaceContainerHighest
                        steerSend -> MaterialTheme.colorScheme.primaryContainer
                        else -> MaterialTheme.colorScheme.surfaceContainerHigh
                    }
                    val actionTint = when {
                        action == ComposerAction.Cancelling ->
                            MaterialTheme.colorScheme.onSurfaceVariant
                        action == ComposerAction.Stop ->
                            statusColors.onWarningContainer
                        !enabled && action == ComposerAction.Send && !canSend ->
                            LocalAragentColors.current.disabled
                        steerSend -> MaterialTheme.colorScheme.onPrimaryContainer
                        else -> MaterialTheme.colorScheme.onSurface
                    }
                    val actionSlot: @Composable () -> Unit = {
                        IconButton(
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
                                .size(dimens.touchTarget)
                                .clip(CircleShape)
                                .then(
                                    if (action == ComposerAction.Cancelling) {
                                        Modifier.semantics {
                                            contentDescription = cancellingDescription
                                        }
                                    } else {
                                        Modifier
                                    },
                                ),
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(COMPOSER_SEND_VISUAL_SIZE)
                                    .background(actionContainer, CircleShape),
                                contentAlignment = Alignment.Center,
                            ) {
                                AnimatedContent(
                                    targetState = action,
                                    transitionSpec = {
                                        (fadeIn(tween(animMs)) + scaleIn(tween(animMs), initialScale = 0.88f))
                                            .togetherWith(
                                                fadeOut(tween(animMs)) +
                                                    scaleOut(tween(animMs), targetScale = 0.88f),
                                            )
                                    },
                                    label = "composerAction",
                                ) { state ->
                                    when (state) {
                                        ComposerAction.Cancelling -> CircularProgressIndicator(
                                            modifier = Modifier.size(dimens.iconLg),
                                            strokeWidth = 2.dp,
                                            color = actionTint,
                                        )
                                        ComposerAction.Stop -> Icon(
                                            AragentIcons.Outlined.Stop,
                                            contentDescription = stringResource(R.string.stop_turn),
                                            tint = actionTint,
                                            modifier = Modifier.size(dimens.iconLg),
                                        )
                                        ComposerAction.Send -> Icon(
                                            Icons.AutoMirrored.Rounded.Send,
                                            contentDescription = stringResource(
                                                if (streaming) R.string.steer_message else R.string.send,
                                            ),
                                            tint = actionTint,
                                            modifier = Modifier.size(dimens.iconLg),
                                        )
                                    }
                                }
                            }
                        }
                    }
                    if (inputSpansFullWidth) {
                        Box(modifier = Modifier.fillMaxWidth()) {
                            fieldSlot(Modifier.fillMaxWidth())
                            Box(modifier = Modifier.align(Alignment.BottomStart)) {
                                attachSlot()
                            }
                            Box(modifier = Modifier.align(Alignment.BottomEnd)) {
                                actionSlot()
                            }
                        }
                    } else {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = if (fullscreen) {
                                Alignment.Top
                            } else {
                                Alignment.CenterVertically
                            },
                            horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
                        ) {
                            attachSlot()
                            fieldSlot(Modifier.weight(1f))
                            actionSlot()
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
    val handleAlpha = rememberComposerHandleAlpha(expanded)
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
                    color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = handleAlpha),
                    shape = RoundedCornerShape(DRAG_HANDLE_HEIGHT / 2),
                ),
        )
    }
}

@Composable
private fun rememberComposerHandleAlpha(expanded: Boolean): Float {
    val reduceMotion = rememberReduceMotion()
    val alpha by animateFloatAsState(
        targetValue = if (expanded) HANDLE_EXPANDED_ALPHA else HANDLE_COLLAPSED_ALPHA,
        animationSpec = motionTween(
            reduceMotion = reduceMotion,
            durationMillis = AragentMotion.SHORT2_MS,
            easing = AragentMotion.standard,
        ),
        label = "composerHandleAlpha",
    )
    return alpha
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
    val attachContainer =
        if (enabled) {
            MaterialTheme.colorScheme.surfaceContainerHigh
        } else {
            MaterialTheme.colorScheme.surfaceContainerHighest
        }
    val attachTint =
        if (enabled) MaterialTheme.colorScheme.onSurface else LocalAragentColors.current.disabled
    Box {
        // Same painted-circle treatment as the send chip: a 44dp
        // tonal circle centered in the 48dp touch target, so `+` and
        // send align to the text line and share the edge inset.
        IconButton(
            onClick = { menuOpen = true },
            enabled = enabled,
            modifier = Modifier
                .size(LocalAragentDimensTokens.current.touchTarget)
                .clip(CircleShape),
        ) {
            Box(
                modifier = Modifier
                    .size(COMPOSER_SEND_VISUAL_SIZE)
                    .background(attachContainer, CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = AragentIcons.Outlined.Plus,
                    contentDescription = stringResource(R.string.attach),
                    tint = attachTint,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconLg),
                )
            }
        }
        DropdownMenu(
            expanded = menuOpen,
            onDismissRequest = { menuOpen = false },
        ) {
            if (onAttachImage != null) {
                DropdownMenuItem(
                    modifier = Modifier.clip(MaterialTheme.shapes.small),
                    text = { Text(stringResource(R.string.attach_image)) },
                    onClick = {
                        menuOpen = false
                        onAttachImage()
                    },
                )
            }
            if (onAttachFile != null) {
                DropdownMenuItem(
                    modifier = Modifier.clip(MaterialTheme.shapes.small),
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

/** Clears the draft before invoking the slash handler so the handler
 *  observes an empty composer (order is pinned by unit test). */
internal fun applySlashCommand(
    command: ChatSlashCommand,
    onDraftChange: (String) -> Unit,
    onSlashCommand: ((ChatSlashCommand) -> Unit)?,
) {
    onDraftChange("")
    onSlashCommand?.invoke(command)
}
