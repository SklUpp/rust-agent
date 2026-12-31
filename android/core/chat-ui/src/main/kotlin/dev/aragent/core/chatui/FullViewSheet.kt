package dev.aragent.core.chatui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconToggleButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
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
import dev.aragent.core.ui.tnum

private const val FULLVIEW_ASCII_LIMIT = 128
private const val FULLVIEW_MEASURE_CANDIDATES = 3
private const val FULLVIEW_WIDE_GLYPH_WEIGHT = 2
private const val FULLVIEW_NOWRAP_SPACING_INSETS = 4
private val FULLVIEW_TAB_INDICATOR_HEIGHT = 3.dp
private const val FULLVIEW_MARKDOWN_LANGUAGE = "markdown"

/**
 * One tab of the full-view sheet (PLAN.md Supplement 7 wave 1.3):
 * [title] is the short tab-strip label (file basename or Command/Result),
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
)

/**
 * Tabbed full-screen viewer (PLAN.md Supplement 7 wave 1.3):
 * - header: tool name + full path/name of the active tab, with the unified
 *   icon order `[Wrap] [Copy] [×]` and a thin divider underneath;
 * - multi-tab sheets: horizontally scrollable tabs with `1/N` position;
 *   a single tab renders no strip;
 * - per-tab independent line numbers (gutter strictly sized by the digit
 *   count of the tab's max line number + thin vertical border) and copy
 *   of the active tab only;
 * - tabs default to the tool-appropriate wrap state (off for Bash/Eval/Git).
 */
@Composable
@Suppress("FunctionNaming")
internal fun FullViewSheet(
    toolTitle: String,
    tabs: List<FullViewTab>,
    initialTab: Int = 0,
    onDismiss: () -> Unit,
) {
    var selectedTab by rememberSaveable(tabs.size, initialTab) {
        mutableStateOf(if (tabs.isEmpty()) 0 else initialTab.coerceIn(0, tabs.lastIndex))
    }
    val activeIndex = if (tabs.isEmpty()) 0 else selectedTab.coerceIn(0, tabs.lastIndex)
    val activeTab = fullViewActiveTab(tabs, activeIndex)
    val activePath = activeTab?.fullPath?.takeIf { it.isNotBlank() } ?: activeTab?.title.orEmpty()
    val headerTitle = when {
        toolTitle.isBlank() -> activePath
        activePath.isBlank() || activePath == toolTitle -> toolTitle
        else -> stringResource(R.string.tool_full_view_title, toolTitle, activePath)
    }
    val markdown = activeTab?.language == FULLVIEW_MARKDOWN_LANGUAGE
    var wrap by rememberSaveable(activeIndex, activeTab?.defaultWrap) {
        mutableStateOf(activeTab?.defaultWrap ?: true)
    }
    val activeLines = remember(activeTab?.content) {
        fullViewContentLines(activeTab?.content.orEmpty())
    }
    FullScreenDialog(
        title = headerTitle,
        wrapTitle = true,
        showHeaderDivider = true,
        closeDescription = stringResource(R.string.tool_close_full_view),
        onDismiss = onDismiss,
        headerActions = {
            FullViewHeaderActions(
                markdown = markdown,
                wrap = wrap,
                onWrapChange = { wrap = it },
                copyText = fullViewActiveCopyText(tabs, activeIndex),
            )
        },
    ) {
        val bodyModifier = Modifier.weight(1f).fillMaxWidth()
        if (tabs.size > 1) {
            FullViewTabStrip(
                tabs = tabs,
                active = activeIndex,
                position = fullViewTabPosition(activeIndex, tabs.size),
                onSelect = { selectedTab = it },
            )
            HorizontalDivider(
                color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50),
            )
        }
        key(activeIndex) {
            FullViewActiveBody(
                activeTab = activeTab,
                activeLines = activeLines,
                markdown = markdown,
                wrap = wrap,
                modifier = bodyModifier,
            )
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
@Suppress("FunctionNaming")
private fun FullViewActiveBody(
    activeTab: FullViewTab?,
    activeLines: List<String>,
    markdown: Boolean,
    wrap: Boolean,
    modifier: Modifier = Modifier,
) {
    if (markdown) {
        val spacing = LocalAragentSpacingTokens.current
        // SelectionContainer parity with the code body: text in the
        // sheet stays selectable/copyable in both render modes.
        SelectionContainer {
            Box(
                modifier = modifier
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = spacing.sm),
            ) {
                MarkdownText(
                    text = activeTab?.content.orEmpty(),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }
    } else {
        FullViewCodeBody(
            activeTab = activeTab,
            lines = activeLines,
            wrap = wrap,
            modifier = modifier,
        )
    }
}

/** Horizontally scrollable tab strip with a non-scrolling `1/N` position. */
@Composable
@Suppress("FunctionNaming")
private fun FullViewTabStrip(
    tabs: List<FullViewTab>,
    active: Int,
    position: String,
    onSelect: (Int) -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = spacing.md, vertical = spacing.xxs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.sm),
    ) {
        Row(
            modifier = Modifier
                .weight(1f)
                .horizontalScroll(rememberScrollState()),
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
        Text(
            text = position,
            style = MaterialTheme.typography.labelMedium.tnum,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            softWrap = false,
        )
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
    val dimens = LocalAragentDimensTokens.current
    val indicatorColor = if (selected) MaterialTheme.colorScheme.onSurface else Color.Transparent
    Column(
        modifier = Modifier
            .minimumInteractiveComponentSize()
            .heightIn(min = dimens.touchTarget)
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
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Text(
            text = tab.title,
            style = MaterialTheme.typography.labelLarge,
            color = if (selected) {
                MaterialTheme.colorScheme.onSurface
            } else {
                MaterialTheme.colorScheme.onSurfaceVariant
            },
            maxLines = 1,
            softWrap = false,
        )
    }
}

@Composable
private fun rememberFullViewGutterWidth(startLine: Int, lineCount: Int): Dp {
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
private fun rememberFullViewNowrapWidth(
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
            measured + gutterWidth + spacing.sm * FULLVIEW_NOWRAP_SPACING_INSETS + spacing.hairline
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun FullViewCodeBody(
    activeTab: FullViewTab?,
    lines: List<String>,
    wrap: Boolean,
    modifier: Modifier = Modifier,
) {
    val spacing = LocalAragentSpacingTokens.current
    val startLine = activeTab?.startLine ?: 1
    val isDiff = activeTab?.isDiff == true
    // Diff tabs carry language "diff" (resolves to plain); the file
    // path names the real language so context lines get syntax spans
    // while +/- rows stay single-spanned by diff mode.
    val language = if (isDiff) {
        activeTab?.fullPath.orEmpty()
    } else {
        activeTab?.language?.takeIf { it.isNotBlank() } ?: activeTab?.fullPath.orEmpty()
    }
    val bodyText = remember(lines) { lines.joinToString("\n") }
    val highlightedLines = rememberHighlightedLines(
        code = bodyText,
        language = language,
        diffLines = isDiff,
    )
    val gutterWidth = rememberFullViewGutterWidth(startLine, lines.size)
    val hScroll = rememberScrollState()
    val nowrapContentWidth = rememberFullViewNowrapWidth(lines, gutterWidth, wrap)
    Box(
        modifier = modifier.then(
            if (wrap) Modifier else Modifier.horizontalScroll(hScroll),
        ),
    ) {
        SelectionContainer {
            LazyColumn(
                modifier = Modifier
                    .then(if (wrap) Modifier.fillMaxWidth() else Modifier.width(nowrapContentWidth))
                    .padding(horizontal = spacing.sm),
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
private fun FullViewLineRow(
    number: Int,
    text: AnnotatedString,
    wrap: Boolean,
    isDiff: Boolean,
    gutterWidth: Dp,
) {
    val spacing = LocalAragentSpacingTokens.current
    val statusColors = LocalStatusColors.current
    val line = text.text
    val lineColor = when {
        !isDiff -> MaterialTheme.colorScheme.onSurface
        line.startsWith("+") -> statusColors.success
        line.startsWith("-") -> MaterialTheme.colorScheme.error
        else -> MaterialTheme.colorScheme.onSurface
    }
    val dividerColor = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50)
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .drawBehind {
                drawRect(
                    color = dividerColor,
                    topLeft = Offset(gutterWidth.toPx() + spacing.sm.toPx(), 0f),
                    size = Size(spacing.hairline.toPx(), size.height),
                )
            },
        verticalAlignment = Alignment.Top,
    ) {
        Text(
            text = number.toString(),
            style = AragentMono.body.tnum,
            color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60),
            softWrap = false,
            textAlign = TextAlign.End,
            modifier = Modifier.width(gutterWidth),
        )
        Spacer(modifier = Modifier.width(spacing.sm))
        Spacer(modifier = Modifier.width(spacing.hairline))
        Spacer(modifier = Modifier.width(spacing.sm))
        Text(
            text = if (text.isNotEmpty()) text else AnnotatedString(" "),
            style = AragentMono.body,
            color = lineColor,
            softWrap = wrap,
            modifier = if (wrap) Modifier.weight(1f) else Modifier,
        )
    }
}
