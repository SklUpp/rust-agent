package dev.aragent.core.chatui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.IconToggleButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentAlpha
import dev.aragent.core.ui.AragentCopyButton
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.FullScreenDialog
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.MarkdownText
import dev.aragent.core.ui.rememberReduceMotion
import dev.aragent.core.ui.tnum

private const val FULLVIEW_ASCII_LIMIT = 128
private const val FULLVIEW_MEASURE_CANDIDATES = 3
private const val FULLVIEW_WIDE_GLYPH_WEIGHT = 2
private val FULLVIEW_TAB_INDICATOR_HEIGHT = 3.dp
private val FULLVIEW_TAB_WIDTH = 132.dp
private val FULLVIEW_TAB_HEIGHT = 40.dp
internal const val FULLVIEW_MARKDOWN_LANGUAGE = "markdown"

/**
 * One tab of the full-view sheet (PLAN.md Supplement 7 wave 1.3):
 * [title] is the short tab-strip label (file basename),
 * [fullPath] the full path/name shown in the header for the active tab,
 * [content] the verbatim body, [startLine] the first displayed line number,
 * [isDiff] colors `+`/`-` lines, and [defaultWrap] the initial wrap state.
 */
@Immutable
internal data class FullViewTab(
    val title: String,
    val fullPath: String,
    val content: String,
    val language: String = "",
    val startLine: Int = 1,
    val isDiff: Boolean = false,
    val defaultWrap: Boolean = true,
    /** Per-tab input block rendered above this tab's output; null
     *  falls back to [FullViewConfig.inputBlock]. */
    val inputBlock: FullViewBlock? = null,
)

/** Optional full-view extras folded into one config so the sheet
 *  signature stays within parameter limits: [inputBlock] renders
 *  above the output body; [showTabs] gates the file tab strip
 *  (callers compute it via [fullViewShowsTabs]). */
@Immutable
internal data class FullViewConfig(
    val inputBlock: FullViewBlock? = null,
    val showTabs: Boolean = true,
    /** Chat tool-header metadata pills shown in the viewer header. */
    val metaPills: List<MetaPillSegment> = emptyList(),
    /** Warning badge count mirrored from the chat tool header. */
    val warningBadge: Int = 0,
    /** Live task-tool progress label mirrored from the chat tool header. */
    val taskCurrentTool: String? = null,
)

/**
 * Full-screen viewer (Step 2 redesign):
 * - header on top: tool title, chat header meta pills/warning badge and
 *   unified icon order `[Wrap] [Copy] [×]`; no header divider and never
 *   a joined `tool · path` title;
 * - optional [config]'s inputBlock above the output body ([tabs]
 *   active tab), full width with a small blank gap and no border;
 * - tab strip only when [config]'s showTabs (callers pass
 *   [fullViewShowsTabs]) and [tabs] has more than one file
 *   (multi-file tools): horizontally scrollable file basenames, no
 *   `1/N` position; a single tab renders no strip;
 * - per-tab independent line numbers (gutter strictly sized by the digit
 *   count of the tab's max line number + thin vertical border) and copy
 *   of the active tab only;
 * - bodies default to the tool-appropriate wrap state (off for Bash/Eval/Git).
 */
@Composable
@Suppress("FunctionNaming")
internal fun FullViewSheet(
    toolTitle: String,
    tabs: List<FullViewTab>,
    initialTab: Int = 0,
    config: FullViewConfig = FullViewConfig(),
    onDismiss: () -> Unit,
) {
    var selectedTab by rememberSaveable(tabs.size, initialTab) {
        mutableStateOf(if (tabs.isEmpty()) 0 else initialTab.coerceIn(0, tabs.lastIndex))
    }
    val activeIndex = if (tabs.isEmpty()) 0 else selectedTab.coerceIn(0, tabs.lastIndex)
    val activeTab = fullViewActiveTab(tabs, activeIndex)
    val activePath = activeTab?.fullPath?.takeIf { it.isNotBlank() } ?: activeTab?.title.orEmpty()
    val headerTitle = fullViewHeaderTitle(toolTitle, activePath)
    val markdown = activeTab?.language == FULLVIEW_MARKDOWN_LANGUAGE
    val inputBlock = activeTab?.inputBlock ?: config.inputBlock
    var wrap by rememberSaveable(
        activeIndex,
        activeTab?.defaultWrap,
        inputBlock?.content,
        inputBlock?.defaultWrap,
    ) {
        mutableStateOf(activeTab?.defaultWrap ?: inputBlock?.defaultWrap ?: true)
    }
    val activeLines = remember(activeTab?.content) {
        fullViewContentLines(activeTab?.content.orEmpty())
    }
    val hasHeaderMeta = config.metaPills.isNotEmpty() || config.warningBadge > 0 ||
        config.taskCurrentTool != null
    FullScreenDialog(
        title = headerTitle,
        wrapTitle = true,
        showHeaderDivider = false,
        closeDescription = stringResource(R.string.tool_close_full_view),
        onDismiss = onDismiss,
        headerMeta = if (hasHeaderMeta) {
            { FullViewHeaderMeta(config.metaPills, config.warningBadge, config.taskCurrentTool) }
        } else {
            null
        },
        headerActions = {
            FullViewHeaderActions(
                markdown = markdown,
                wrap = wrap,
                onWrapChange = { wrap = it },
                copyText = fullViewActiveCopyText(tabs, activeIndex)
                    .ifBlank { inputBlock?.content.orEmpty() },
            )
        },
    ) {
        FullViewDialogContent(
            modifier = Modifier.weight(1f),
            tabs = tabs,
            activeIndex = activeIndex,
            activeTab = activeTab,
            activeLines = activeLines,
            markdown = markdown,
            wrap = wrap,
            inputBlock = inputBlock,
            showTabs = config.showTabs,
            autoFollow = config.taskCurrentTool != null,
            onSelectTab = { selectedTab = it },
        )
    }
}

/** Dialog body column (Step 2): optional tab strip, optional input
 *  block below the header and the output taking remaining height.
 *  Blocks span the full sheet width without an outer frame. */
@Composable
@Suppress("FunctionNaming", "LongParameterList")
private fun FullViewDialogContent(
    modifier: Modifier = Modifier,
    tabs: List<FullViewTab>,
    activeIndex: Int,
    activeTab: FullViewTab?,
    activeLines: List<String>,
    markdown: Boolean,
    wrap: Boolean,
    inputBlock: FullViewBlock?,
    showTabs: Boolean,
    autoFollow: Boolean,
    onSelectTab: (Int) -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(vertical = spacing.sm),
        verticalArrangement = Arrangement.spacedBy(spacing.sm),
    ) {
        if (showTabs && tabs.size > 1) {
            FullViewTabStrip(
                tabs = tabs,
                active = activeIndex,
                onSelect = onSelectTab,
            )
        }
        Column(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth(),
        ) {
            if (inputBlock != null && inputBlock.content.isNotBlank()) {
                FullViewBlockContainer(
                    block = inputBlock,
                    wrap = wrap,
                )
                Spacer(modifier = Modifier.height(spacing.sm))
            }
            key(activeIndex) {
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                        .background(MaterialTheme.colorScheme.surfaceContainerLow)
                        // Small clearance below the input block;
                        // scrolled content fades under the top edge.
                        .padding(top = spacing.sm, bottom = spacing.sm),
                ) {
                    FullViewActiveBody(
                        activeTab = activeTab,
                        activeLines = activeLines,
                        markdown = markdown,
                        wrap = wrap,
                        autoFollow = autoFollow,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        }
    }
}


/** Header actions in the shared order: `[Wrap] [Copy]` (Close follows
 *  from [FullScreenDialog]); Wrap is hidden for markdown bodies. */
@Composable
@Suppress("FunctionNaming")
private fun FullViewHeaderActions(
    markdown: Boolean,
    wrap: Boolean,
    onWrapChange: (Boolean) -> Unit,
    copyText: String,
) {
    val dimens = LocalAragentDimensTokens.current
    if (!markdown) {
        IconToggleButton(
            checked = wrap,
            onCheckedChange = onWrapChange,
            modifier = Modifier
                .minimumInteractiveComponentSize()
                .size(dimens.touchTarget),
        ) {
            Icon(
                imageVector = AragentIcons.Outlined.WrapText,
                contentDescription = stringResource(R.string.diff_wrap_toggle),
                tint = if (wrap) {
                    MaterialTheme.colorScheme.primary
                } else {
                    MaterialTheme.colorScheme.onSurfaceVariant
                },
                modifier = Modifier.size(dimens.iconMd),
            )
        }
    }
    AragentCopyButton(
        text = copyText,
        contentDescription = stringResource(R.string.full_text_copy),
        copiedDescription = stringResource(R.string.tool_copied),
    )
}

/** Active tab body: rendered markdown or a numbered code/diff list. */
@Composable
@Suppress("FunctionNaming", "LongParameterList")
private fun FullViewActiveBody(
    activeTab: FullViewTab?,
    activeLines: List<String>,
    markdown: Boolean,
    wrap: Boolean,
    autoFollow: Boolean,
    modifier: Modifier = Modifier,
) {
    if (markdown) {
        val spacing = LocalAragentSpacingTokens.current
        val scrollState = rememberScrollState()
        val reduceMotion = rememberReduceMotion()
        val followThresholdPx = with(LocalDensity.current) { 48.dp.toPx() }
        LaunchedEffect(autoFollow, activeTab?.content, reduceMotion) {
            if (!autoFollow) return@LaunchedEffect
            var following = true
            snapshotFlow { scrollState.value to scrollState.maxValue }.collect { (value, max) ->
                if (max <= 0) return@collect
                if (following && value < max) {
                    if (reduceMotion) {
                        scrollState.scrollTo(max)
                    } else {
                        scrollState.animateScrollTo(max)
                    }
                }
                following = max - scrollState.value <= followThresholdPx
            }
        }
        val topFadeColor = MaterialTheme.colorScheme.surfaceContainerLow
        // SelectionContainer parity with the code body: text in the
        // sheet stays selectable/copyable in both render modes.
        SelectionContainer {
            Box(
                modifier = modifier
                    // Draw-only fade must wrap the scroll container so
                    // it stays pinned to the viewport top edge instead
                    // of scrolling away with the content.
                    .scrollTopFade(topFadeColor) {
                        scrollCanShowTopFade(scrollState.value, scrollState.maxValue)
                    }
                    .verticalScroll(scrollState)
                    .padding(horizontal = spacing.md),
            ) {
                MarkdownText(
                    text = activeTab?.content.orEmpty(),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }
    } else {
        FullViewCodeBodyFromLines(
            autoFollow = autoFollow,
            lines = activeLines,
            content = activeTab?.content.orEmpty(),
            language = if (activeTab?.isDiff == true) {
                activeTab.fullPath
            } else {
                activeTab?.language?.takeIf { it.isNotBlank() } ?: activeTab?.fullPath.orEmpty()
            },
            startLine = activeTab?.startLine ?: 1,
            isDiff = activeTab?.isDiff == true,
            wrap = wrap,
            modifier = modifier,
        )
    }
}

/** Horizontally scrollable file-basename tab strip (Step 2: no
 *  `1/N` position indicator). */
@Composable
@Suppress("FunctionNaming")
private fun FullViewTabStrip(
    tabs: List<FullViewTab>,
    active: Int,
    onSelect: (Int) -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = spacing.xs, vertical = spacing.xxs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.sm),
    ) {
        tabs.forEachIndexed { index, tab ->
            FullViewTabItem(
                tab = tab,
                selected = index == active,
                onSelect = { onSelect(index) },
            )
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun FullViewTabItem(
    tab: FullViewTab,
    selected: Boolean,
    onSelect: () -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    val indicatorColor = if (selected) MaterialTheme.colorScheme.onSurface else Color.Transparent
    val labelStyle = MaterialTheme.typography.labelMedium
    val labelColor = if (selected) {
        MaterialTheme.colorScheme.onSurface
    } else {
        MaterialTheme.colorScheme.onSurfaceVariant
    }
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val labelPath = tab.fullPath.ifBlank { tab.title }
    Box(
        modifier = Modifier
            .width(FULLVIEW_TAB_WIDTH)
            .height(FULLVIEW_TAB_HEIGHT)
            .clip(RoundedCornerShape(topStart = 10.dp, topEnd = 10.dp))
            .semantics {
                this.selected = selected
            }
            .clickable(role = Role.Tab, onClick = onSelect)
            .drawBehind {
                if (selected) {
                    val height = FULLVIEW_TAB_INDICATOR_HEIGHT.toPx()
                    drawRect(
                        color = indicatorColor,
                        topLeft = Offset(0f, size.height - height),
                        size = Size(size.width, height),
                    )
                }
            }
            .padding(horizontal = spacing.sm),
        contentAlignment = Alignment.CenterStart,
    ) {
        BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
            val maxWidthPx = with(density) { maxWidth.toPx() }.toInt()
            val shown = remember(labelPath, maxWidthPx, labelStyle, measurer) {
                if (labelPath.isEmpty() || maxWidthPx <= 0) {
                    labelPath
                } else {
                    fun fits(candidate: String): Boolean =
                        measurer.measure(
                            text = AnnotatedString(candidate),
                            style = labelStyle,
                            overflow = TextOverflow.Clip,
                            softWrap = false,
                            maxLines = 1,
                            constraints = Constraints(),
                        ).size.width <= maxWidthPx
                    segmentStartTruncateKeepingExtension(labelPath, ::fits)
                }
            }
            Text(
                text = shown,
                style = labelStyle,
                color = labelColor,
                maxLines = 1,
                softWrap = false,
                overflow = TextOverflow.Clip,
            )
        }
    }
}

@Composable
internal fun rememberFullViewGutterWidth(startLine: Int, lineCount: Int): Dp {
    val density = LocalDensity.current
    val measurer = rememberTextMeasurer()
    val digitWidthDp = remember(measurer, density) {
        with(density) {
            measurer.measure(
                text = AnnotatedString("0"),
                style = AragentMono.body.tnum,
                overflow = TextOverflow.Clip,
                softWrap = false,
                maxLines = 1,
                constraints = Constraints(),
            ).size.width.toDp()
        }
    }
    return remember(digitWidthDp, startLine, lineCount) {
        fullViewGutterWidthDp(digitWidthDp, startLine, lineCount)
    }
}

@Composable
internal fun rememberFullViewNowrapWidth(
    lines: List<String>,
    gutterWidth: Dp,
    wrap: Boolean,
): Dp {
    val spacing = LocalAragentSpacingTokens.current
    val density = LocalDensity.current
    val measurer = rememberTextMeasurer()
    return remember(lines, gutterWidth, wrap, measurer, density, spacing) {
        if (wrap) {
            0.dp
        } else {
            val candidates = ArrayList<Pair<String, Int>>(FULLVIEW_MEASURE_CANDIDATES)
            for (line in lines) {
                if (candidates.any { it.first == line }) continue
                val weight = line.sumOf { ch ->
                    if (ch.code < FULLVIEW_ASCII_LIMIT) 1 else FULLVIEW_WIDE_GLYPH_WEIGHT
                }
                if (candidates.size < FULLVIEW_MEASURE_CANDIDATES) {
                    candidates.add(line to weight)
                } else {
                    var lightestIndex = 0
                    for (index in 1 until candidates.size) {
                        if (candidates[index].second < candidates[lightestIndex].second) {
                            lightestIndex = index
                        }
                    }
                    if (weight > candidates[lightestIndex].second) {
                        candidates[lightestIndex] = line to weight
                    }
                }
            }
            val measured = candidates.maxOfOrNull { (line, _) ->
                with(density) {
                    measurer.measure(
                        text = AnnotatedString(line.ifEmpty { " " }),
                        style = AragentMono.body,
                        overflow = TextOverflow.Clip,
                        softWrap = false,
                        maxLines = 1,
                        constraints = Constraints(),
                    ).size.width.toDp()
                }
            } ?: 0.dp
            measured + gutterWidth + spacing.md * 2 + spacing.dense
        }
    }
}

/** Scrollable code body shared by tab output and standalone input
 *  blocks: vertical lazy scroll, horizontal scroll when nowrap.
 *  Internal (not private) so [FullViewBlockContainer] in
 *  FullViewBlock.kt can reuse the same mechanics. */
@Composable
@Suppress("FunctionNaming", "LongParameterList")
internal fun FullViewCodeBodyFromLines(
    lines: List<String>,
    content: String,
    language: String,
    startLine: Int,
    isDiff: Boolean,
    wrap: Boolean,
    autoFollow: Boolean = false,
    modifier: Modifier = Modifier,
) {
    // Callers pass the already-resolved language and raw content.
    val highlightedLines = rememberHighlightedLines(code = content, language = language, diffLines = isDiff)
    val gutterWidth = rememberFullViewGutterWidth(startLine, lines.size)
    val hScroll = rememberScrollState()
    val listState = rememberLazyListState()
    val reduceMotion = rememberReduceMotion()
    LaunchedEffect(autoFollow, content, lines.size, reduceMotion) {
        if (!autoFollow || lines.isEmpty()) return@LaunchedEffect
        var following = true
        snapshotFlow {
            listState.layoutInfo.totalItemsCount to
                (listState.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: -1)
        }.collect { (count, lastVisible) ->
            if (count == 0) return@collect
            val nearBottom = lastVisible < 0 || lastVisible >= count - 2
            if (following && nearBottom) {
                val target = lines.lastIndex
                if (reduceMotion) listState.scrollToItem(target) else listState.animateScrollToItem(target)
            }
            following = nearBottom
        }
    }
    val nowrapContentWidth = rememberFullViewNowrapWidth(lines, gutterWidth, wrap)
    Box(
        modifier = modifier
            .then(if (wrap) Modifier else Modifier.horizontalScroll(hScroll))
            // Top fade: scrolled rows darken into the body's top edge.
            .scrollTopFade(MaterialTheme.colorScheme.surfaceContainerLow) {
                fullViewTopFadeVisible(
                    listState.firstVisibleItemIndex,
                    listState.firstVisibleItemScrollOffset,
                )
            },
    ) {
        SelectionContainer {
            LazyColumn(
                state = listState,
                modifier = Modifier
                    .then(if (wrap) Modifier.fillMaxWidth() else Modifier.width(nowrapContentWidth))
                    .padding(horizontal = LocalAragentSpacingTokens.current.md),
            ) {
                itemsIndexed(
                    items = lines,
                    key = { index, _ -> index },
                ) { index, line ->
                    FullViewLineRow(
                        number = startLine + index,
                        text = highlightedLines.getOrNull(index) ?: AnnotatedString(line),
                        wrap = wrap,
                        isDiff = isDiff,
                        gutterWidth = gutterWidth,
                    )
                }
            }
        }
    }
}

@Composable
@Suppress("FunctionNaming")
internal fun FullViewLineRow(
    number: Int,
    text: AnnotatedString,
    wrap: Boolean,
    isDiff: Boolean,
    gutterWidth: Dp,
) {
    val spacing = LocalAragentSpacingTokens.current
    val statusColors = LocalStatusColors.current
    val line = text.text
    val displayText = fullViewDiffLineText(text, isDiff)
    val lineColor = when {
        !isDiff -> MaterialTheme.colorScheme.onSurface
        line.startsWith("+") -> statusColors.success
        line.startsWith("-") -> MaterialTheme.colorScheme.error
        else -> MaterialTheme.colorScheme.onSurface
    }
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.Top,
    ) {
        if (gutterWidth > 0.dp) {
            Text(
                text = number.toString(),
                style = AragentMono.body.tnum,
                color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60),
                softWrap = false,
                textAlign = TextAlign.Start,
                modifier = Modifier.width(gutterWidth),
            )
            // Same gutter gap as the chat ToolGutterLine: number
            // column then one dense gap before code.
            Spacer(modifier = Modifier.width(spacing.dense))
        }
        Text(
            text = if (displayText.isNotEmpty()) displayText else AnnotatedString(" "),
            style = AragentMono.body,
            color = lineColor,
            softWrap = wrap,
            modifier = if (wrap) Modifier.weight(1f) else Modifier,
        )
    }
}
