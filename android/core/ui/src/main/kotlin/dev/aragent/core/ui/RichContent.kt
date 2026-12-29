@file:Suppress("TooManyFunctions")

package dev.aragent.core.ui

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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.ui.res.stringResource
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.LaunchedEffect
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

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
 * Wave 2 (audit A13): parsing long markdown on the Main thread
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
    // Seed from the last produced blocks and never reset to null on
    // growth of the SAME text (review F5): while the new parse runs,
    // the previous rich blocks stay on screen — no plain-text flicker
    // per streaming delta, no layout swap. Wave 2 W2-UI-LOCK: the seed
    // is keyed by the exact text it was parsed from — a recycled row
    // showing a DIFFERENT message must not inherit another text's
    // blocks; only a grown successor (prefix extension) may reuse them.
    var lastBlocks by remember { mutableStateOf<List<MarkdownBlock>?>(null) }
    var lastBlocksText by remember { mutableStateOf<String?>(null) }
    val inherited = lastBlocks?.takeIf { lastBlocksText != null && text.startsWith(lastBlocksText!!) }
    val displayed = syncBlocks ?: inherited
    LaunchedEffect(text, syncBlocks) {
        if (syncBlocks == null) {
            val parsed = withContext(Dispatchers.Default) { parseMarkdownBlocksCached(text) }
            lastBlocks = parsed
            lastBlocksText = text
        } else {
            lastBlocks = syncBlocks
            lastBlocksText = text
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
    // Inline-code tokens: neutral container tone + onSurface text (no tinted fill).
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
                        Text(
                            text = rememberInlineMarkdown(
                                block.text,
                                inlineCodeBg,
                                inlineCodeFg,
                                fontWeightAdjustment,
                                linkColor,
                            ),
                            style = style,
                        )
                    }
                }
                is MarkdownBlock.Bullet -> {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(start = LocalAragentSpacingTokens.current.sm),
                        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
                    ) {
                        Text(
                            text = block.prefix,
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            fontWeight = normalizedFontWeight(FontWeight.SemiBold, fontWeightAdjustment),
                        )
                        MaybeSelectableContainer(selectable = selectable, modifier = Modifier.weight(1f)) {
                            Text(
                                text = rememberInlineMarkdown(
                                    block.text,
                                    inlineCodeBg,
                                    inlineCodeFg,
                                    fontWeightAdjustment,
                                    linkColor,
                                ),
                                style = MaterialTheme.typography.bodyMedium,
                            )
                        }
                    }
                }
                is MarkdownBlock.Paragraph -> {
                    MaybeSelectableContainer(selectable = selectable) {
                        Text(
                            text = rememberInlineMarkdown(
                                block.text,
                                inlineCodeBg,
                                inlineCodeFg,
                                fontWeightAdjustment,
                                linkColor,
                            ),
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
                                Text(
                                    text = rememberInlineMarkdown(
                                        block.text,
                                        inlineCodeBg,
                                        inlineCodeFg,
                                        fontWeightAdjustment,
                                        linkColor,
                                    ),
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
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

@Composable
private fun TableBlock(
    table: MarkdownBlock.Table,
    inlineCodeBg: androidx.compose.ui.graphics.Color,
    inlineCodeFg: androidx.compose.ui.graphics.Color,
    selectable: Boolean = true,
) {
    val borderColor = MaterialTheme.colorScheme.outlineVariant
    val headerColor = MaterialTheme.colorScheme.surfaceContainerLow
    val columnWidths = remember(table) {
        table.header.indices.map { column ->
            val longest = (
                sequenceOf(table.header[column]) +
                    table.rows.asSequence().map { it.getOrElse(column) { "" } }
                ).maxOfOrNull { it.length } ?: 0
            ((longest * 8).coerceIn(72, 240)).dp
        }
    }

    var showFullView by remember(table) { mutableStateOf(false) }
    val expandLabel = stringResource(R.string.table_expand_details)

    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLowest,
        shape = RoundedCornerShape(6.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column {
            // Expand affordance lives in the header chrome, outside the
            // SelectionContainer: cell taps/long-presses select text and
            // must not open the full view (gesture arbitration).
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(
                        start = LocalAragentSpacingTokens.current.md,
                        end = LocalAragentSpacingTokens.current.xs,
                        top = LocalAragentSpacingTokens.current.xxs,
                        bottom = LocalAragentSpacingTokens.current.xxs,
                    ),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.End,
            ) {
                TextButton(onClick = { showFullView = true }) {
                    Text(
                        text = expandLabel,
                        style = MaterialTheme.typography.labelSmall,
                    )
                }
            }
            HorizontalDivider(color = borderColor.copy(alpha = AragentAlpha.alpha60))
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
                    .padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.xs),
            ) {
                Text(
                    text = rememberInlineMarkdown(
                        cell.ifBlank { " " },
                        inlineCodeBg,
                        inlineCodeFg,
                        fontWeightAdjustment,
                        linkColor,
                    ),
                    style = if (isHeader) {
                        MaterialTheme.typography.labelMedium
                    } else {
                        MaterialTheme.typography.bodySmall
                    },
                    fontWeight = if (isHeader) normalizedFontWeight(FontWeight.SemiBold, fontWeightAdjustment) else null,
                )
            }
        }
    }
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
): AnnotatedString = buildAnnotatedString {
    appendInlineSegment(
        text,
        InlineMarkdownStyle(codeBg, codeFg, fontWeightAdjustment, linkColor),
        bold = false,
        italic = false,
    )
}

/** Recursive inline pass: bold/italic segments re-parse nested inline
 *  code (and each other) instead of appending raw text — bold-wrapped
 *  code previously rendered literal backticks. */
private fun AnnotatedString.Builder.appendInlineSegment(
    text: String,
    style: InlineMarkdownStyle,
    bold: Boolean,
    italic: Boolean,
) {
    var i = 0
    while (i < text.length) {
        i = when {
            text.startsWith("**", i) -> appendBoldSegment(text, i, style, italic)
            text[i] == '`' -> appendInlineCodeSpan(text, i, style)
            text[i] == '*' && i + 1 < text.length && text[i + 1] != ' ' ->
                appendItalicSegment(text, i, style, bold)
            text[i] == '[' -> appendLinkOrBracket(text, i, style, bold, italic)
            else -> {
                append(text[i])
                i + 1
            }
        }
    }
}

private fun AnnotatedString.Builder.appendBoldSegment(
    text: String,
    start: Int,
    style: InlineMarkdownStyle,
    italic: Boolean,
): Int {
    val end = text.indexOf("**", start + 2)
    if (end <= start + 2) {
        append("**")
        return start + 2
    }
    val boldWeight = normalizedFontWeight(FontWeight.SemiBold, style.fontWeightAdjustment)
    withStyle(
        SpanStyle(
            fontWeight = boldWeight,
            fontStyle = if (italic) FontStyle.Italic else null,
        ),
    ) {
        appendInlineSegment(text.substring(start + 2, end), style, bold = true, italic = italic)
    }
    return end + 2
}

private fun AnnotatedString.Builder.appendInlineCodeSpan(
    text: String,
    start: Int,
    style: InlineMarkdownStyle,
): Int {
    val end = text.indexOf('`', start + 1)
    if (end <= start + 1) {
        append('`')
        return start + 1
    }
    withStyle(
        SpanStyle(
            fontFamily = AragentMono.label.fontFamily,
            fontSize = AragentMono.label.fontSize,
            background = style.codeBg,
            color = style.codeFg,
        ),
    ) {
        // Narrow spaces inside the span give the pill its horizontal
        // padding without widening gaps before punctuation (SpanStyle
        // backgrounds have no padding/rounding).
        append('\u2009')
        append(text.substring(start + 1, end))
        append('\u2009')
    }
    return end + 1
}

private fun AnnotatedString.Builder.appendItalicSegment(
    text: String,
    start: Int,
    style: InlineMarkdownStyle,
    bold: Boolean,
): Int {
    val end = text.indexOf('*', start + 1)
    if (end <= start + 1) {
        append('*')
        return start + 1
    }
    withStyle(
        SpanStyle(
            fontStyle = FontStyle.Italic,
            fontWeight = if (bold) {
                normalizedFontWeight(FontWeight.SemiBold, style.fontWeightAdjustment)
            } else {
                null
            },
        ),
    ) {
        appendInlineSegment(text.substring(start + 1, end), style, bold = bold, italic = true)
    }
    return end + 1
}

private fun AnnotatedString.Builder.appendLinkOrBracket(
    text: String,
    start: Int,
    style: InlineMarkdownStyle,
    bold: Boolean,
    italic: Boolean,
): Int {
    val link = parseMarkdownLinkAt(text, start)
    return if (link != null) {
        appendMarkdownLink(link, style, bold, italic)
        link.nextIndex
    } else {
        append('[')
        start + 1
    }
}

/** Append a Markdown link label: absolute http(s) destinations become a
 *  [LinkAnnotation.Url] (opened through the LocalUriHandler by Text) with
 *  the primary/underline link style; every other scheme or relative URL
 *  renders its label as plain text with no annotation. */
private fun AnnotatedString.Builder.appendMarkdownLink(
    link: MarkdownLink,
    style: InlineMarkdownStyle,
    bold: Boolean,
    italic: Boolean,
) {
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
            appendInlineSegment(link.label, style, bold, italic)
        }
    } else {
        appendInlineSegment(link.label, style, bold, italic)
    }
}

@Composable
fun CodeBlockCard(
    code: String,
    language: String = "",
    modifier: Modifier = Modifier,
    selectable: Boolean = true,
) {
    // Compact language label sits top-start; Wrap + Copy stay top-end.
    val spacing = LocalAragentSpacingTokens.current
    val colorScheme = MaterialTheme.colorScheme
    val highlightPalette = remember(colorScheme) {
        CodeHighlightPalette(
            // Package 9 (owner): chat code monochrome.
            keyword = colorScheme.onSurface,
            string = colorScheme.onSurface,
            comment = colorScheme.onSurfaceVariant,
            number = colorScheme.onSurface,
        )
    }
    val highlightedCode = remember(code, language, highlightPalette) {
        CodeHighlight.highlight(code, language, highlightPalette)
    }
    val languageLabel = language.trim().takeIf { it.isNotEmpty() }
    var wrapped by rememberSaveable { mutableStateOf(false) }
    var actionsHeightPx by remember { mutableIntStateOf(0) }
    val actionsHeight = with(LocalDensity.current) { actionsHeightPx.toDp() }
    val contentTopPadding = if (actionsHeightPx > 0) actionsHeight + spacing.xs else spacing.sm
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLowest,
        shape = RoundedCornerShape(6.dp),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
        // Package 8 (mockup): L2 header strip 28dp — language left,
        // Wrap/Copy actions right; body below on L1.
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(28.dp)
                .background(MaterialTheme.colorScheme.surfaceContainerLow)
                .padding(horizontal = spacing.sm),
            contentAlignment = Alignment.CenterStart,
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (languageLabel != null) {
                    Text(
                        text = languageLabel,
                        style = MaterialTheme.typography.labelSmall.copy(
                            fontFamily = AragentMono.label.fontFamily,
                        ),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        modifier = Modifier.weight(1f),
                    )
                } else {
                    Spacer(modifier = Modifier.weight(1f))
                }
                TextButton(
                    onClick = { wrapped = !wrapped },
                    colors = ButtonDefaults.textButtonColors(
                        contentColor = if (wrapped) {
                            MaterialTheme.colorScheme.primary
                        } else {
                            MaterialTheme.colorScheme.onSurfaceVariant
                        },
                    ),
                ) {
                    Text(
                        text = stringResource(R.string.code_wrap),
                        style = MaterialTheme.typography.labelSmall,
                    )
                }
                AragentCopyButton(
                    text = code,
                    variant = AragentCopyButtonVariant.Text,
                    contentDescription = stringResource(R.string.copy_code),
                    labelStyle = MaterialTheme.typography.labelSmall,
                )
            }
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
                        .padding(
                            start = spacing.sm,
                            top = contentTopPadding,
                            bottom = spacing.sm,
                            end = spacing.sm,
                        ),
                ) {
                    Text(
                        text = highlightedCode,
                        style = AragentMono.bodyStyle(),
                        color = MaterialTheme.colorScheme.onSurface,
                        softWrap = wrapped,
                    )
                }
            }
        }
        }
    }
}
