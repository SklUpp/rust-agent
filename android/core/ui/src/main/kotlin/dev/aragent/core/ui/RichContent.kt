@file:Suppress("TooManyFunctions")

package dev.aragent.core.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.ui.res.stringResource
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import kotlinx.coroutines.flow.conflate
import androidx.compose.runtime.key
import androidx.compose.runtime.produceState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em

/** Wraps [content] in a [SelectionContainer] when [selectable], else
 *  renders it bare. The chat feed passes selectable=false where a
 *  whole-card long-press owns the gesture (message menu), so text
 *  selection does not race the menu; selection stays in the sheet. */
@Composable
private fun MaybeSelectableContainer(
    selectable: Boolean,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    if (selectable) {
        SelectionContainer(modifier = modifier, content = content)
    } else {
        Box(modifier = modifier) { content() }
    }
}

/**
 * Parsing long markdown on the Main thread
 * janked the first frame of a big tool output. Short texts parse
 * synchronously (no visible delay); long ones parse on
 * Dispatchers.Default behind a plain-text fallback, then swap to
 * rich blocks. Null while the background parse is still running.
 * The LRU/stable-prefix caches make the background parse cheap on
 * later shows.
 */
@Composable
private fun rememberMarkdownBlocks(text: String): List<MarkdownBlock>? {
    val syncBlocks = remember(text) {
        if (text.length <= MAX_SYNC_MARKDOWN_CHARS) parseMarkdownBlocksCached(text) else null
    }
    // Seed blocks only from the exact text they were parsed from:
    // grown-successor reuse avoids flicker; a different text (recycled
    // row) falls back to plain instead of inheriting foreign blocks.
    var lastBlocks by remember { mutableStateOf<List<MarkdownBlock>?>(null) }
    var lastBlocksText by remember { mutableStateOf<String?>(null) }
    val inherited = lastBlocks?.takeIf { lastBlocksText != null && text.startsWith(lastBlocksText!!) }
    val displayed = syncBlocks ?: inherited
    // Conflated parse pipeline (ATT-33): one effect for the row's
    // lifetime; snapshotFlow + conflate drops intermediate streaming
    // texts while a parse runs instead of cancelling and restarting
    // a whole-text reparse per token. The sync path (syncBlocks)
    // owns short texts; only over-threshold snapshots parse here.
    val latestText by rememberUpdatedState(text)
    LaunchedEffect(Unit) {
        snapshotFlow { latestText }.conflate().collect { snapshot ->
            if (snapshot.length > MAX_SYNC_MARKDOWN_CHARS) {
                val parsed = withContext(Dispatchers.Default) { parseMarkdownBlocksCached(snapshot) }
                lastBlocks = parsed
                lastBlocksText = snapshot
            }
        }
    }
    return displayed
}

@Composable
fun MarkdownText(
    text: String,
    modifier: Modifier = Modifier,
    blockLimit: Int = Int.MAX_VALUE,
    selectable: Boolean = true,
    onTruncated: (Boolean) -> Unit = {},
) {
    val blocks = rememberMarkdownBlocks(text)
    if (blocks == null) {
        Text(text = text, modifier = modifier, style = MaterialTheme.typography.bodyMedium)
        return
    }
    LaunchedEffect(blocks.size, blockLimit) { onTruncated(blocks.size > blockLimit) }
    val visibleBlocks = if (blocks.size > blockLimit) blocks.take(blockLimit) else blocks
    // Selection is scoped per text block inside each branch below (code fences
    // via CodeBlockCard's own container): a whole-turn SelectionContainer made
    // handle drags traverse every Text in the turn and lagged severely.
    // Inline-code tokens: neutral container tone at soft alpha + onSurface text.
    val inlineCodeBg = MaterialTheme.colorScheme.surfaceContainerHigh
    val inlineCodeFg = MaterialTheme.colorScheme.onSurface
    // Shell+Tokens (owner): monochrome links — mdLink shares the
    // primary text ramp, never the accent primary.
    val linkColor = LocalAragentColors.current.mdLink
    // Direct fontWeight overrides below bypass MaterialTheme.typography, so
    // compensate them here for the system bold-font adjustment (theme styles
    // are already normalized by AragentTheme; do not normalize those twice).
    val fontWeightAdjustment = systemFontWeightAdjustment()

    Column(
        modifier = modifier,
        verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
    ) {
        visibleBlocks.forEachIndexed { index, block ->
            when (block) {
                is MarkdownBlock.Heading -> {
                    // Hierarchy: headings step up in size + semibold over the
                    // Normal bodyMedium paragraphs (previously H2 matched the
                    // body size and H3+ dropped to Medium, reading flat).
                    val style = when (block.level) {
                        1 -> MaterialTheme.typography.titleLarge
                        2 -> MaterialTheme.typography.titleMedium
                        else -> MaterialTheme.typography.titleSmall
                    }
                    MaybeSelectableContainer(
                        selectable = selectable,
                        modifier = Modifier.padding(
                            top = if (index > 0) LocalAragentSpacingTokens.current.sm else 0.dp,
                        ),
                    ) {
                        InlineMarkdownText(
                            text = rememberInlineMarkdown(
                                block.text,
                                inlineCodeBg,
                                inlineCodeFg,
                                fontWeightAdjustment,
                                linkColor,
                            ),
                            codeBg = inlineCodeBg,
                            style = style,
                        )
                    }
                }
                is MarkdownBlock.Bullet -> {
                    val isLastInList = visibleBlocks.getOrNull(index + 1) !is MarkdownBlock.Bullet
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(
                                start = LocalAragentSpacingTokens.current.sm,
                                bottom = listBottomPadding(isLastInList, LocalAragentSpacingTokens.current),
                            ),
                        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
                    ) {
                        Text(
                            text = block.prefix,
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            fontWeight = normalizedFontWeight(FontWeight.SemiBold, fontWeightAdjustment),
                        )
                        MaybeSelectableContainer(selectable = selectable, modifier = Modifier.weight(1f)) {
                            InlineMarkdownText(
                                text = rememberInlineMarkdown(
                                    block.text,
                                    inlineCodeBg,
                                    inlineCodeFg,
                                    fontWeightAdjustment,
                                    linkColor,
                                ),
                                codeBg = inlineCodeBg,
                                style = MaterialTheme.typography.bodyMedium,
                            )
                        }
                    }
                }
                is MarkdownBlock.Paragraph -> {
                    MaybeSelectableContainer(selectable = selectable) {
                        InlineMarkdownText(
                            text = rememberInlineMarkdown(
                                block.text,
                                inlineCodeBg,
                                inlineCodeFg,
                                fontWeightAdjustment,
                                linkColor,
                            ),
                            codeBg = inlineCodeBg,
                            style = MaterialTheme.typography.bodyMedium,
                        )
                    }
                }
                is MarkdownBlock.CodeFence -> {
                    CodeBlockCard(
                        code = block.code,
                        language = block.language,
                        selectable = selectable,
                    )
                }
                is MarkdownBlock.Blockquote -> {
                    Surface(
                        color = MaterialTheme.colorScheme.surfaceContainer,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Row(
                            modifier = Modifier.height(IntrinsicSize.Min),
                        ) {
                            LeftStripe(
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                verticalInset = 0.dp,
                                rounded = false,
                            )
                            MaybeSelectableContainer(selectable = selectable) {
                                InlineMarkdownText(
                                    text = rememberInlineMarkdown(
                                        block.text,
                                        inlineCodeBg,
                                        inlineCodeFg,
                                        fontWeightAdjustment,
                                        linkColor,
                                    ),
                                    codeBg = inlineCodeBg,
                                    style = MaterialTheme.typography.bodyMedium.copy(
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    ),
                                    modifier = Modifier.padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.xs),
                                )
                            }
                        }
                    }
                }
                is MarkdownBlock.Table -> {
                    TableBlock(
                        table = block,
                        inlineCodeBg = inlineCodeBg,
                        inlineCodeFg = inlineCodeFg,
                        selectable = selectable,
                    )
                }
                MarkdownBlock.Divider -> {
                    HorizontalDivider(
                        modifier = Modifier.padding(vertical = LocalAragentSpacingTokens.current.xs),
                        color = MaterialTheme.colorScheme.outlineVariant,
                    )
                }
            }
        }
    }
}

/** Content-sized columns (8dp/char, 72..240dp); cells unwrapped. */
internal fun tableColumnWidths(table: MarkdownBlock.Table): List<Dp> =
    table.header.indices.map { column ->
        val longest = (
            sequenceOf(table.header[column]) +
                table.rows.asSequence().map { it.getOrElse(column) { "" } }
            ).maxOfOrNull { it.length } ?: 0
        ((longest * 8).coerceIn(72, 240)).dp
    }

@Composable
private fun TableBlock(
    table: MarkdownBlock.Table,
    inlineCodeBg: androidx.compose.ui.graphics.Color,
    inlineCodeFg: androidx.compose.ui.graphics.Color,
    selectable: Boolean = true,
) {
    val borderColor = MaterialTheme.colorScheme.outlineVariant
    val headerColor = MaterialTheme.colorScheme.surfaceContainerLow
    val columnWidths = remember(table) { tableColumnWidths(table) }

    var showFullView by remember(table) { mutableStateOf(false) }
    val expandLabel = stringResource(R.string.table_expand_details)

    // The expand button sits in flow above the table (end-aligned)
    // instead of overlaying the top-right corner, so it can never
    // cover the right header cell.
    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.End,
        ) {
            IconButton(
                onClick = { showFullView = true },
                modifier = Modifier
                    .size(48.dp)
                    .background(
                        MaterialTheme.colorScheme.surfaceContainerHigh,
                        androidx.compose.foundation.shape.CircleShape,
                    ),
            ) {
                Icon(
                    imageVector = AragentIcons.AutoMirrored.Outlined.OpenInNew,
                    contentDescription = expandLabel,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
        Surface(
            color = MaterialTheme.colorScheme.surfaceContainerLowest,
            shape = RoundedCornerShape(6.dp),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column {
                MaybeSelectableContainer(selectable = selectable) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                ) {
                    MarkdownTableRow(
                        cells = table.header,
                        widths = columnWidths,
                        isHeader = true,
                        borderColor = borderColor,
                        headerColor = headerColor,
                        inlineCodeBg = inlineCodeBg,
                        inlineCodeFg = inlineCodeFg,
                    )
                    table.rows.forEach { row ->
                        HorizontalDivider(color = borderColor.copy(alpha = AragentAlpha.alpha60))
                        MarkdownTableRow(
                            cells = row,
                            widths = columnWidths,
                            isHeader = false,
                            borderColor = borderColor,
                            headerColor = headerColor,
                            inlineCodeBg = inlineCodeBg,
                            inlineCodeFg = inlineCodeFg,
                        )
                    }
                    }
                }
            }
        }
    }
    if (showFullView) {
        val plainText = remember(table) { tablePlainText(table) }
        FullScreenDialog(
            title = stringResource(R.string.table_expand_details),
            closeDescription = stringResource(R.string.table_close),
            onDismiss = { showFullView = false },
        ) {
            Column(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(LocalAragentSpacingTokens.current.md),
            ) {
                SelectionContainer {
                    Text(
                        text = plainText,
                        style = AragentMono.bodyStyle(),
                        color = MaterialTheme.colorScheme.onSurface,
                        softWrap = false,
                        modifier = Modifier.horizontalScroll(rememberScrollState()),
                    )
                }
            }
        }
    }
}

/** Plain-text rendering of a table for the full-screen view: header and
 *  every row, cells joined by ` | `, blank cells kept as a single space. */
internal fun tablePlainText(table: MarkdownBlock.Table): String =
    (listOf(table.header) + table.rows).joinToString("\n") { row ->
        row.joinToString(" | ") { cell -> cell.ifBlank { " " } }
    }


@Composable
private fun MarkdownTableRow(
    cells: List<String>,
    widths: List<Dp>,
    isHeader: Boolean,
    borderColor: androidx.compose.ui.graphics.Color,
    headerColor: androidx.compose.ui.graphics.Color,
    inlineCodeBg: androidx.compose.ui.graphics.Color,
    inlineCodeFg: androidx.compose.ui.graphics.Color,
) {
    val dividerColor = borderColor.copy(alpha = AragentAlpha.alpha60)
    val fontWeightAdjustment = systemFontWeightAdjustment()
    val linkColor = LocalAragentColors.current.mdLink
    Row(
        modifier = Modifier
            .then(if (isHeader) Modifier.background(headerColor) else Modifier)
            .drawBehind {
                var offsetX = 0f
                widths.forEachIndexed { index, width ->
                    if (index > 0) {
                        drawLine(
                            color = dividerColor,
                            start = Offset(offsetX, 0f),
                            end = Offset(offsetX, size.height),
                            strokeWidth = 1.dp.toPx(),
                        )
                    }
                    offsetX += width.toPx()
                }
            },
    ) {
        cells.forEachIndexed { index, cell ->
            Box(
                modifier = Modifier
                    .width(widths.getOrElse(index) { 120.dp })
                    .clipToBounds()
                    .padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.xs),
            ) {
                val cellStyle = if (isHeader) {
                    MaterialTheme.typography.labelMedium.copy(
                        fontWeight = normalizedFontWeight(FontWeight.SemiBold, fontWeightAdjustment),
                    )
                } else {
                    MaterialTheme.typography.bodySmall
                }
                InlineMarkdownText(
                    text = rememberInlineMarkdown(
                        cell.ifBlank { " " },
                        inlineCodeBg,
                        inlineCodeFg,
                        fontWeightAdjustment,
                        linkColor,
                    ),
                    codeBg = inlineCodeBg,
                    style = cellStyle,
                    // Cells never wrap; the table scrolls instead.
                    softWrap = false,
                )
            }
        }
    }
}

private fun listBottomPadding(isLastInList: Boolean, spacing: AragentSpacing): Dp =
    if (isLastInList) spacing.sm else 0.dp

/** Text with inline-code pills drawn behind the glyphs: one rounded
 *  rect (r4) per visual-line fragment, derived from the cached
 *  [TextLayoutResult] and the inline-code range annotations. The
 *  [AnnotatedString] itself carries no SpanStyle background. */
@Suppress("FunctionNaming")
@Composable
private fun InlineMarkdownText(
    text: AnnotatedString,
    codeBg: Color,
    style: TextStyle,
    modifier: Modifier = Modifier,
    softWrap: Boolean = true,
) {
    var layout by remember(text, style) { mutableStateOf<TextLayoutResult?>(null) }
    val pillRects = remember(layout, text) { inlinePillRects(layout, text) }
    val pillColor = if (codeBg == Color.Unspecified) {
        Color.Unspecified
    } else {
        codeBg.copy(alpha = INLINE_CODE_BG_ALPHA)
    }
    Text(
        text = text,
        modifier = modifier.drawBehind {
            if (pillColor == Color.Unspecified) return@drawBehind
            val radius = INLINE_CODE_PILL_RADIUS.toPx()
            val corner = CornerRadius(radius, radius)
            pillRects.forEach { rect ->
                // −1dp vertical pill padding per side.
                val inset = 1.dp.toPx()
                val shrunkHeight = (rect.height - inset * 2f).coerceAtLeast(0f)
                drawRoundRect(
                    color = pillColor,
                    topLeft = Offset(rect.left, rect.top + inset),
                    size = Size(rect.width, shrunkHeight),
                    cornerRadius = corner,
                )
            }
        },
        style = style,
        softWrap = softWrap,
        onTextLayout = { layout = it },
    )
}

/** One visual-line fragment of an inline-code range, in character offsets. */
internal data class VisualLineSlice(
    val lineIndex: Int,
    val start: Int,
    val endExclusive: Int,
)

/** Splits the half-open range `[start, endExclusive)` across visual lines
 *  with the given half-open bounds; empty and untouched lines are skipped. */
internal fun splitRangeByVisualLines(
    start: Int,
    endExclusive: Int,
    lineStarts: List<Int>,
    lineEndsExclusive: List<Int>,
): List<VisualLineSlice> {
    if (start >= endExclusive) return emptyList()
    val slices = ArrayList<VisualLineSlice>()
    for (line in lineStarts.indices) {
        val lineStart = lineStarts[line]
        val lineEnd = lineEndsExclusive.getOrElse(line) { lineStart }
        val sliceStart = maxOf(start, lineStart)
        val sliceEnd = minOf(endExclusive, lineEnd)
        if (sliceStart < sliceEnd) {
            slices += VisualLineSlice(line, sliceStart, sliceEnd)
        }
    }
    return slices
}

private fun inlinePillRects(
    layout: TextLayoutResult?,
    text: AnnotatedString,
): List<Rect> {
    val rects = ArrayList<Rect>()
    if (layout == null) return rects
    val ranges = text.getStringAnnotations(INLINE_CODE_ANNOTATION_TAG, 0, text.length)
    val lineStarts = List(layout.lineCount) { layout.getLineStart(it) }
    val lineEnds = List(layout.lineCount) { line ->
        var end = layout.getLineEnd(line)
        while (end > lineStarts[line] && text.text[end - 1] == '\n') end--
        end
    }
    ranges.forEach { range ->
        splitRangeByVisualLines(range.start, range.end, lineStarts, lineEnds).forEach { slice ->
            val firstBox = layout.getBoundingBox(slice.start)
            val lastBox = layout.getBoundingBox(slice.endExclusive - 1)
            val left = minOf(firstBox.left, lastBox.left)
            val right = maxOf(firstBox.right, lastBox.right)
            if (right > left) {
                rects += Rect(
                    left = left,
                    top = layout.getLineTop(slice.lineIndex),
                    right = right,
                    bottom = layout.getLineBottom(slice.lineIndex),
                )
            }
        }
    }
    return rects
}

@Composable
private fun rememberInlineMarkdown(
    text: String,
    codeBg: Color,
    codeFg: Color,
    fontWeightAdjustment: Int = 0,
    linkColor: Color = Color.Unspecified,
): AnnotatedString = remember(text, codeBg, codeFg, fontWeightAdjustment, linkColor) {
    renderInlineMarkdownCached(text, codeBg, codeFg, fontWeightAdjustment, linkColor)
}

private data class InlineMarkdownStyle(
    val codeBg: Color,
    val codeFg: Color,
    val fontWeightAdjustment: Int,
    val linkColor: Color,
)

internal fun renderInlineMarkdown(
    text: String,
    codeBg: Color,
    codeFg: Color,
    fontWeightAdjustment: Int = 0,
    linkColor: Color = Color.Unspecified,
): AnnotatedString {
    val style = InlineMarkdownStyle(codeBg, codeFg, fontWeightAdjustment, linkColor)
    return buildAnnotatedString {
        appendInlineNodes(buildInlineNodes(text), style)
    }
}

private data class InlineCodeSpan(
    val start: Int,
    val end: Int,
    val contentStart: Int,
    val contentEnd: Int,
)

private sealed interface InlineToken {
    data class Text(val value: String) : InlineToken
    data class Code(val content: String) : InlineToken
    data class Link(val label: String, val url: String) : InlineToken
    data class Delimiter(
        val marker: Char,
        val remaining: Int,
        val canOpen: Boolean,
        val canClose: Boolean,
    ) : InlineToken
}

private sealed interface InlineNode {
    data class Text(val value: String) : InlineNode
    data class Code(val content: String) : InlineNode
    data class Link(val label: String, val url: String) : InlineNode
    data class Styled(
        val emphasis: InlineEmphasis,
        val children: MutableList<InlineNode>,
    ) : InlineNode
}

private enum class InlineEmphasis { Bold, Italic, Strike }

private data class InlinePair(
    val openIndex: Int,
    val closeIndex: Int,
    val emphasis: InlineEmphasis,
    val order: Int,
)

/** Inline token tree: backtick code spans win over every delimiter, so
 *  markers inside a span never open or close emphasis. */
private fun buildInlineNodes(text: String): List<InlineNode> {
    val tokens = tokenizeInline(text)
    val pairs = pairInlineDelimiters(tokens)
    return buildInlineNodeTree(tokens, pairs)
}

/** Pair every backtick run with the next run of the same length in one
 *  linear pass; an unmatched run stays literal. A matched span consumes
 *  every run inside it, so spans never nest. */
private fun findInlineCodeSpans(text: String): List<InlineCodeSpan> {
    val runStarts = ArrayList<Int>()
    val runLengths = ArrayList<Int>()
    var index = 0
    while (index < text.length) {
        if (text[index] != '`') {
            index++
            continue
        }
        val start = index
        while (index < text.length && text[index] == '`') index++
        runStarts.add(start)
        runLengths.add(index - start)
    }
    if (runStarts.isEmpty()) return emptyList()
    val nextSame = IntArray(runStarts.size) { -1 }
    val nextByLength = HashMap<Int, Int>()
    for (run in runStarts.indices.reversed()) {
        val length = runLengths[run]
        nextSame[run] = nextByLength[length] ?: -1
        nextByLength[length] = run
    }
    val spans = ArrayList<InlineCodeSpan>()
    var run = 0
    while (run < runStarts.size) {
        val closeRun = nextSame[run]
        if (closeRun < 0) {
            run++
            continue
        }
        val length = runLengths[run]
        val openStart = runStarts[run]
        val closeStart = runStarts[closeRun]
        spans.add(
            InlineCodeSpan(
                start = openStart,
                end = closeStart + length,
                contentStart = openStart + length,
                contentEnd = closeStart,
            ),
        )
        run = closeRun + 1
    }
    return spans
}

private fun tokenizeInline(text: String): MutableList<InlineToken> {
    val codeSpans = findInlineCodeSpans(text)
    val codeSpanByStart = HashMap<Int, InlineCodeSpan>(codeSpans.size)
    codeSpans.forEach { codeSpanByStart[it.start] = it }
    val tokens = ArrayList<InlineToken>()
    val literal = StringBuilder()
    fun flushLiteral() {
        if (literal.isEmpty()) return
        tokens.add(InlineToken.Text(literal.toString()))
        literal.clear()
    }
    var index = 0
    while (index < text.length) {
        val codeSpan = codeSpanByStart[index]
        if (codeSpan != null) {
            flushLiteral()
            tokens.add(InlineToken.Code(text.substring(codeSpan.contentStart, codeSpan.contentEnd)))
            index = codeSpan.end
            continue
        }
        val ch = text[index]
        when (ch) {
            '[' -> {
                val link = parseInlineLink(text, index, codeSpanByStart)
                if (link != null) {
                    flushLiteral()
                    tokens.add(InlineToken.Link(link.label, link.url))
                    index = link.nextIndex
                } else {
                    literal.append(ch)
                    index++
                }
            }
            '*', '_', '~' -> {
                val start = index
                while (index < text.length && text[index] == ch) index++
                val delimiter = buildDelimiter(text, start, index, ch)
                if (delimiter == null) {
                    literal.append(text, start, index)
                } else {
                    flushLiteral()
                    tokens.add(delimiter)
                }
            }
            else -> {
                literal.append(ch)
                index++
            }
        }
    }
    flushLiteral()
    return tokens
}

private fun buildDelimiter(
    text: String,
    start: Int,
    end: Int,
    marker: Char,
): InlineToken.Delimiter? {
    val count = end - start
    val prev = text.getOrNull(start - 1)
    val next = text.getOrNull(end)
    var canOpen = next != null && !next.isWhitespace()
    var canClose = prev != null && !prev.isWhitespace()
    if (marker == '_') {
        canOpen = canOpen && (prev == null || !prev.isLetterOrDigit())
        canClose = canClose && (next == null || !next.isLetterOrDigit())
    }
    val usable = marker != '~' || count >= 2
    return if (!usable || (!canOpen && !canClose)) {
        null
    } else {
        InlineToken.Delimiter(
            marker = marker,
            remaining = count,
            canOpen = canOpen,
            canClose = canClose,
        )
    }
}

private fun parseInlineLink(
    text: String,
    start: Int,
    codeSpanByStart: Map<Int, InlineCodeSpan>,
): MarkdownLink? {
    val closeLabel = if (start in text.indices && text[start] == '[') {
        findInlineLinkLabelEnd(text, start + 1, codeSpanByStart)
    } else {
        -1
    }
    val closeUrl = if (
        closeLabel >= 0 &&
        closeLabel + 1 < text.length &&
        text[closeLabel + 1] == '('
    ) {
        findInlineLinkUrlEnd(text, closeLabel + 2)
    } else {
        -1
    }
    val label = if (closeLabel >= 0) text.substring(start + 1, closeLabel) else ""
    val url = if (closeUrl > closeLabel) text.substring(closeLabel + 2, closeUrl).trim() else ""
    val boundsValid = closeLabel >= 0 && closeUrl > closeLabel
    val contentValid = label.isNotBlank() && url.isNotEmpty() && url.none { it.isWhitespace() }
    return if (boundsValid && contentValid) {
        MarkdownLink(label = label, url = url, nextIndex = closeUrl + 1)
    } else {
        null
    }
}

/** Index of the `]` closing a link label starting at [labelStart], or -1
 *  when unterminated, spanning a line break, or running past the text.
 *  Complete backtick code spans are skipped so brackets inside code do
 *  not close the label. */
private fun findInlineLinkLabelEnd(
    text: String,
    labelStart: Int,
    codeSpanByStart: Map<Int, InlineCodeSpan>,
): Int {
    var index = labelStart
    var depth = 0
    var end = -1
    while (index < text.length && end < 0) {
        val codeSpan = codeSpanByStart[index]
        if (codeSpan != null) {
            index = codeSpan.end
            continue
        }
        when (text[index]) {
            '\\' -> index++
            '[' -> depth++
            ']' -> if (depth == 0) end = index else depth--
            '\n', '\r' -> index = text.length
        }
        index++
    }
    return end
}

private fun findInlineLinkUrlEnd(text: String, start: Int): Int {
    var index = start
    var depth = 0
    while (index < text.length) {
        when (text[index]) {
            '(' -> depth++
            ')' -> if (depth == 0) return index else depth--
        }
        index++
    }
    return -1
}

/** Resolve emphasis markers with a stack so nesting stays well formed and
 *  unmatched markers keep their literal characters. */
private fun pairInlineDelimiters(tokens: MutableList<InlineToken>): List<InlinePair> {
    val pairs = ArrayList<InlinePair>()
    val globalOpeners = ArrayDeque<Int>()
    val openersByMarker = HashMap<Char, ArrayDeque<Int>>()
    for (index in tokens.indices) {
        val token = tokens[index] as? InlineToken.Delimiter ?: continue
        val remaining = if (token.canClose) {
            pairClosingDelimiter(index, tokens, pairs, globalOpeners, openersByMarker)
        } else {
            token.remaining
        }
        tokens[index] = token.copy(remaining = remaining)
        if (remaining > 0 && token.canOpen) {
            globalOpeners.addLast(index)
            openersByMarker.getOrPut(token.marker) { ArrayDeque() }.addLast(index)
        }
    }
    return pairs
}

private fun pairClosingDelimiter(
    index: Int,
    tokens: MutableList<InlineToken>,
    pairs: MutableList<InlinePair>,
    globalOpeners: ArrayDeque<Int>,
    openersByMarker: HashMap<Char, ArrayDeque<Int>>,
): Int {
    val token = tokens[index] as InlineToken.Delimiter
    var remaining = token.remaining
    val stack = openersByMarker.getOrPut(token.marker) { ArrayDeque() }
    while (remaining > 0 && stack.isNotEmpty()) {
        val openIndex = stack.last()
        val opener = tokens[openIndex] as InlineToken.Delimiter
        // Mod-3 discard: drop this opener only when the closer is fully
        // consumable by an older same-marker opener below (or none
        // exists). Discarding unconditionally would strand the crossing
        // case `**a *b** c*`; never discarding would lose `*a *b**` to
        // literal markers once the inner pair consumes part of the run.
        val width = if (
            modThreeDiscards(token.marker, opener.remaining, remaining) &&
                (stack.size == 1 || stack.dropLast(1).any { olderIndex ->
                    (tokens[olderIndex] as InlineToken.Delimiter).remaining >= remaining
                })
        ) {
            0
        } else {
            inlinePairWidth(token.marker, opener.remaining, remaining)
        }
        if (width == 0) {
            stack.removeLast()
            globalOpeners.remove(openIndex)
            continue
        }
        val openerRemaining = opener.remaining - width
        tokens[openIndex] = opener.copy(remaining = openerRemaining)
        remaining -= width
        pairs.add(
            InlinePair(
                openIndex = openIndex,
                closeIndex = index,
                emphasis = inlineEmphasis(token.marker, width),
                order = pairs.size,
            ),
        )
        discardOpenersAbove(openIndex, tokens, globalOpeners, openersByMarker)
        if (openerRemaining == 0) {
            globalOpeners.removeLast()
            stack.removeLast()
        }
    }
    return remaining
}

/** Openers pushed after [openIndex] cannot close without crossing the
 *  span that just opened at [openIndex]; drop them so their markers
 *  render as literal text. */
private fun discardOpenersAbove(
    openIndex: Int,
    tokens: List<InlineToken>,
    globalOpeners: ArrayDeque<Int>,
    openersByMarker: Map<Char, ArrayDeque<Int>>,
) {
    while (globalOpeners.isNotEmpty() && globalOpeners.last() != openIndex) {
        val discarded = globalOpeners.removeLast()
        val discardedToken = tokens[discarded] as InlineToken.Delimiter
        openersByMarker[discardedToken.marker]?.removeLast()
    }
}

private const val EMPHASIS_MOD_RULE = 3

/** CommonMark rule of three: a closer whose remaining count plus the
 *  opener's sums to a multiple of three (without both being multiples
 *  of three) must not pair with that opener; the opener is discarded. */
private fun modThreeDiscards(
    marker: Char,
    openerRemaining: Int,
    closerRemaining: Int,
): Boolean {
    val bothMultiple = openerRemaining % EMPHASIS_MOD_RULE == 0 &&
        closerRemaining % EMPHASIS_MOD_RULE == 0
    val sumMultiple = (openerRemaining + closerRemaining) % EMPHASIS_MOD_RULE == 0
    return marker != '~' && sumMultiple && !bothMultiple
}

private fun inlinePairWidth(marker: Char, openerRemaining: Int, closerRemaining: Int): Int = when {
    marker == '~' -> if (openerRemaining >= 2 && closerRemaining >= 2) 2 else 0
    openerRemaining >= 2 && closerRemaining >= 2 -> 2
    else -> 1
}

private fun inlineEmphasis(marker: Char, width: Int): InlineEmphasis = when {
    marker == '~' -> InlineEmphasis.Strike
    width >= 2 -> InlineEmphasis.Bold
    else -> InlineEmphasis.Italic
}

private fun indexInlinePairs(
    pairs: List<InlinePair>,
): Pair<Map<Int, List<InlinePair>>, Map<Int, List<InlinePair>>> {
    val opens = HashMap<Int, MutableList<InlinePair>>()
    val closes = HashMap<Int, MutableList<InlinePair>>()
    for (pair in pairs) {
        opens.getOrPut(pair.openIndex) { ArrayList() }.add(pair)
        closes.getOrPut(pair.closeIndex) { ArrayList() }.add(pair)
    }
    for (list in opens.values) {
        list.sortWith(compareByDescending<InlinePair> { it.closeIndex }.thenBy { it.order })
    }
    for (list in closes.values) {
        list.sortWith(compareByDescending<InlinePair> { it.openIndex }.thenByDescending { it.order })
    }
    return opens to closes
}

private fun buildInlineNodeTree(
    tokens: List<InlineToken>,
    pairs: List<InlinePair>,
): MutableList<InlineNode> {
    val (opensByToken, closesByToken) = indexInlinePairs(pairs)
    val root = ArrayList<InlineNode>()
    val nodeStack = ArrayDeque<MutableList<InlineNode>>()
    nodeStack.addLast(root)
    val pairStack = ArrayDeque<InlinePair>()
    for (index in tokens.indices) {
        closesByToken[index]?.forEach { close ->
            if (pairStack.lastOrNull() == close && nodeStack.size > 1) {
                pairStack.removeLast()
                nodeStack.removeLast()
            }
        }
        val token = tokens[index]
        if (token is InlineToken.Delimiter && token.remaining > 0) {
            appendInlineText(nodeStack.last(), token.marker.toString().repeat(token.remaining))
        }
        opensByToken[index]?.forEach { open ->
            val children = ArrayList<InlineNode>()
            nodeStack.last().add(InlineNode.Styled(open.emphasis, children))
            pairStack.addLast(open)
            nodeStack.addLast(children)
        }
        appendInlineToken(token, nodeStack.last())
    }
    return root
}

private fun appendInlineToken(token: InlineToken, nodes: MutableList<InlineNode>) {
    when (token) {
        is InlineToken.Text -> appendInlineText(nodes, token.value)
        is InlineToken.Code -> nodes.add(InlineNode.Code(token.content))
        is InlineToken.Link -> nodes.add(InlineNode.Link(token.label, token.url))
        is InlineToken.Delimiter -> Unit
    }
}

private fun appendInlineText(nodes: MutableList<InlineNode>, value: String) {
    if (value.isEmpty()) return
    nodes.add(InlineNode.Text(value))
}

private const val MAX_INLINE_NESTING = 64
private const val INLINE_CODE_FONT_SCALE = 0.88f
private const val INLINE_CODE_BG_ALPHA = 0.5f
private val INLINE_CODE_PILL_RADIUS = 4.dp
internal const val INLINE_CODE_ANNOTATION_TAG = "aragent:inline-code"

private fun AnnotatedString.Builder.appendInlineNodes(
    nodes: List<InlineNode>,
    style: InlineMarkdownStyle,
    depth: Int = 0,
) {
    for (node in nodes) {
        when (node) {
            is InlineNode.Text -> append(node.value)
            is InlineNode.Code -> appendInlineCodePill(node.content, style)
            is InlineNode.Link -> appendInlineLink(node, style, depth)
            is InlineNode.Styled -> {
                if (depth >= MAX_INLINE_NESTING) {
                    appendInlinePlain(node.children)
                } else {
                    withStyle(inlineEmphasisSpan(node.emphasis, style)) {
                        appendInlineNodes(node.children, style, depth + 1)
                    }
                }
            }
        }
    }
}

/** Iterative plain-text flattening for subtrees beyond the nesting cap,
 *  so pathological inputs cannot overflow the stack on the main thread. */
private fun AnnotatedString.Builder.appendInlinePlain(nodes: List<InlineNode>) {
    val pending = ArrayDeque<InlineNode>()
    nodes.asReversed().forEach { pending.addLast(it) }
    while (pending.isNotEmpty()) {
        when (val node = pending.removeLast()) {
            is InlineNode.Text -> append(node.value)
            is InlineNode.Code -> append(node.content)
            is InlineNode.Link -> append(node.label)
            is InlineNode.Styled -> node.children.asReversed().forEach { pending.addLast(it) }
        }
    }
}

private fun inlineEmphasisSpan(
    emphasis: InlineEmphasis,
    style: InlineMarkdownStyle,
): SpanStyle = when (emphasis) {
    InlineEmphasis.Bold -> SpanStyle(
        fontWeight = normalizedFontWeight(FontWeight.SemiBold, style.fontWeightAdjustment),
    )
    InlineEmphasis.Italic -> SpanStyle(fontStyle = FontStyle.Italic)
    InlineEmphasis.Strike -> SpanStyle(textDecoration = TextDecoration.LineThrough)
}

/** Inline-code glyph style: 0.88em JetBrains Mono in onSurface, with no
 *  SpanStyle background. The rounded pill is drawn behind the text by
 *  [InlineMarkdownText] from the range annotation added here, split per
 *  visual line from the cached TextLayoutResult. */
private fun AnnotatedString.Builder.appendInlineCodePill(
    content: String,
    style: InlineMarkdownStyle,
) {
    val start = length
    withStyle(
        SpanStyle(
            fontFamily = AragentMono.label.fontFamily,
            fontSize = INLINE_CODE_FONT_SCALE.em,
            color = style.codeFg,
        ),
    ) {
        // Narrow spaces inside the span keep the pre-drawBehind horizontal
        // padding so source spacing and glyph metrics stay unchanged.
        append('\u2009')
        append(content)
        append('\u2009')
    }
    if (style.codeBg != Color.Unspecified) {
        addStringAnnotation(
            tag = INLINE_CODE_ANNOTATION_TAG,
            annotation = "",
            start = start,
            end = length,
        )
    }
}

/** Append a Markdown link label: absolute http(s) destinations become a
 *  [LinkAnnotation.Url] (opened through the LocalUriHandler by Text) with
 *  the primary/underline link style; every other scheme or relative URL
 *  renders its label as plain text with no annotation. */
private fun AnnotatedString.Builder.appendInlineLink(
    link: InlineNode.Link,
    style: InlineMarkdownStyle,
    depth: Int = 0,
) {
    if (depth > MAX_INLINE_NESTING) {
        append(link.label)
        return
    }
    val labelNodes = buildInlineNodes(link.label)
    if (isClickableMarkdownUrl(link.url)) {
        withLink(
            LinkAnnotation.Url(
                url = link.url,
                styles = TextLinkStyles(
                    style = SpanStyle(
                        color = style.linkColor,
                        textDecoration = TextDecoration.Underline,
                    ),
                ),
            ),
        ) {
            appendInlineNodes(labelNodes, style, depth + 1)
        }
    } else {
        appendInlineNodes(labelNodes, style, depth + 1)
    }
}

/** Fence info that names a file path rather than a bare language alias. */
internal fun isFilePathCodeHint(hint: String): Boolean =
    hint.contains('/') || hint.contains('\\') || CODE_HINT_EXTENSION.matches(hint)

private val CODE_HINT_EXTENSION = Regex("""^[^\s/\\]+\.[A-Za-z0-9]{1,8}$""")

/** Background luminance above which the active palette is light; used to
 *  pick the header/body tonal steps without reading system dark mode. */
private const val LIGHT_BACKGROUND_LUMINANCE_THRESHOLD = 0.5f

/** Alpha tints matching the tool-body syntax palette so code fences also
 *  render four monochrome theme-derived shades. */
private const val CODE_SYNTAX_STRING_ALPHA = 0.72f
private const val CODE_SYNTAX_NUMBER_ALPHA = 0.72f
private const val CODE_SYNTAX_COMMENT_ALPHA = 0.48f

@Composable
fun CodeBlockCard(
    code: String,
    language: String = "",
    modifier: Modifier = Modifier,
    selectable: Boolean = true,
) {
    // Compact language/path label sits left when present; icon-only Wrap +
    // Copy actions stay right (overlaying the body when unlabeled).
    val spacing = LocalAragentSpacingTokens.current
    val dimens = LocalAragentDimensTokens.current
    val colorScheme = MaterialTheme.colorScheme
    val stripeColors = LocalAragentStripeColors.current
    val highlightPalette = remember(colorScheme, stripeColors) {
        SyntaxPalette(
            // Package 9 (owner): chat code monochrome; diff colours mirror
            // DiffLinesView via LocalAragentStripeColors.
            keyword = colorScheme.onSurface,
            string = colorScheme.onSurfaceVariant.copy(alpha = CODE_SYNTAX_STRING_ALPHA),
            comment = colorScheme.onSurfaceVariant.copy(alpha = CODE_SYNTAX_COMMENT_ALPHA),
            number = colorScheme.onSurface.copy(alpha = CODE_SYNTAX_NUMBER_ALPHA),
            diffAdded = stripeColors.diffAdded,
            diffRemoved = stripeColors.diffRemoved,
        )
    }
    // Plain first frame; tokenization runs on Dispatchers.Default. The key
    // group resets state on content change so stale output never shows.
    val highlightedCode = key(code, language, highlightPalette) {
        produceState<AnnotatedString>(initialValue = AnnotatedString(code)) {
            value = SyntaxHighlighter.highlight(code, language, highlightPalette)
        }
    }.value
    val languageLabel = language.trim().takeIf { it.isNotEmpty() }
    val filePathLabel = languageLabel?.takeIf(::isFilePathCodeHint)
    var wrapped by rememberSaveable { mutableStateOf(false) }
    val copiedState = rememberCopiedState(code)
    val copyText = rememberClipboardCopy()
    val haptic = LocalHapticFeedback.current
    val wrapLabel = stringResource(R.string.code_wrap)
    val copyLabel = stringResource(R.string.copy_code)
    val copiedLabel = stringResource(R.string.copied)
    val iconSize = dimens.iconMd
    val fileIconSize = dimens.iconSm
    val outline = colorScheme.outlineVariant
    // Tonal order keeps the container between the chat canvas and the
    // code body in both themes: dark canvas < header (Lowest) < body (Low);
    // light canvas > header (Low) > body (High).
    val isLightBackground = colorScheme.background.luminance() > LIGHT_BACKGROUND_LUMINANCE_THRESHOLD
    val headerColor = if (isLightBackground) {
        colorScheme.surfaceContainerLow
    } else {
        colorScheme.surfaceContainerLowest
    }
    val bodyColor = if (isLightBackground) {
        colorScheme.surfaceContainerHigh
    } else {
        colorScheme.surfaceContainerLow
    }
    val actions: @Composable () -> Unit = {
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconButton(
                onClick = { wrapped = !wrapped },
                modifier = Modifier
                    .minimumInteractiveComponentSize()
                    .size(dimens.touchTarget),
            ) {
                Icon(
                    imageVector = AragentIcons.Outlined.WrapText,
                    contentDescription = wrapLabel,
                    tint = if (wrapped) {
                        MaterialTheme.colorScheme.primary
                    } else {
                        MaterialTheme.colorScheme.onSurfaceVariant
                    },
                    modifier = Modifier.size(iconSize),
                )
            }
            IconButton(
                onClick = {
                    copyText(code) { copiedState.markCopied() }
                    haptic.performHapticFeedback(HapticFeedbackType.Confirm)
                },
                modifier = Modifier
                    .minimumInteractiveComponentSize()
                    .size(dimens.touchTarget),
            ) {
                Icon(
                    imageVector = if (copiedState.copied) {
                        AragentIcons.Outlined.Check
                    } else {
                        AragentIcons.Outlined.ContentCopy
                    },
                    contentDescription = if (copiedState.copied) copiedLabel else copyLabel,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(iconSize),
                )
            }
        }
    }
    Surface(
        color = bodyColor,
        shape = RoundedCornerShape(6.dp),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            if (languageLabel != null) {
                // Unified special-container header: file icon + start-
                // truncated path (or language label) left, Wrap/Copy right.
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(headerColor)
                        .padding(start = spacing.sm, end = spacing.xs),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (filePathLabel != null) {
                        Icon(
                            imageVector = fileTypeIcon(filePathLabel),
                            contentDescription = null,
                            tint = Color.Unspecified,
                            modifier = Modifier.size(fileIconSize),
                        )
                        Text(
                            text = filePathLabel,
                            style = MaterialTheme.typography.labelSmall.copy(
                                fontFamily = AragentMono.label.fontFamily,
                            ),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            softWrap = false,
                            overflow = TextOverflow.StartEllipsis,
                            modifier = Modifier.weight(1f).padding(start = spacing.xs),
                        )
                    } else {
                        Text(
                            text = languageLabel,
                            style = MaterialTheme.typography.labelSmall.copy(
                                fontFamily = AragentMono.label.fontFamily,
                            ),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            softWrap = false,
                            modifier = Modifier.weight(1f),
                        )
                    }
                    actions()
                }
                HorizontalDivider(color = outline)
            }
            Box(modifier = Modifier.fillMaxWidth()) {
                MaybeSelectableContainer(selectable = selectable) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .then(
                                if (wrapped) {
                                    Modifier
                                } else {
                                    Modifier.horizontalScroll(rememberScrollState())
                                },
                            )
                            .padding(spacing.sm),
                    ) {
                        Text(
                            text = highlightedCode,
                            style = AragentMono.bodyStyle(),
                            color = MaterialTheme.colorScheme.onSurface,
                            softWrap = wrapped,
                        )
                    }
                }
                if (languageLabel == null) {
                    // Unlabeled blocks render no empty header strip: the
                    // actions float over the top-end corner of the body.
                    Box(
                        modifier = Modifier
                            .align(Alignment.TopEnd)
                            .padding(top = spacing.xs, end = spacing.xs),
                    ) {
                        actions()
                    }
                }
            }
        }
    }
}
