package dev.aragent.core.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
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
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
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

@Composable
fun MarkdownText(
    text: String,
    modifier: Modifier = Modifier,
    blockLimit: Int = Int.MAX_VALUE,
    selectable: Boolean = true,
    onTruncated: (Boolean) -> Unit = {},
) {
    val blocks = remember(text) { parseMarkdownBlocksCached(text) }
    LaunchedEffect(blocks.size, blockLimit) { onTruncated(blocks.size > blockLimit) }
    val visibleBlocks = if (blocks.size > blockLimit) blocks.take(blockLimit) else blocks
    // Selection is scoped per text block inside each branch below (code fences
    // via CodeBlockCard's own container): a whole-turn SelectionContainer made
    // handle drags traverse every Text in the turn and lagged severely.
    // Inline-code tokens: neutral container tone + onSurface text (no tinted fill).
    val inlineCodeBg = MaterialTheme.colorScheme.surfaceContainerHigh
    val inlineCodeFg = MaterialTheme.colorScheme.onSurface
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
                            text = rememberInlineMarkdown(block.text, inlineCodeBg, inlineCodeFg, fontWeightAdjustment),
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
                                text = rememberInlineMarkdown(block.text, inlineCodeBg, inlineCodeFg, fontWeightAdjustment),
                                style = MaterialTheme.typography.bodyMedium,
                            )
                        }
                    }
                }
                is MarkdownBlock.Paragraph -> {
                    MaybeSelectableContainer(selectable = selectable) {
                        Text(
                            text = rememberInlineMarkdown(block.text, inlineCodeBg, inlineCodeFg, fontWeightAdjustment),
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
                                    text = rememberInlineMarkdown(block.text, inlineCodeBg, inlineCodeFg, fontWeightAdjustment),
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
    val headerColor = MaterialTheme.colorScheme.surfaceContainerHighest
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
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = MaterialTheme.shapes.small,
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
    codeBg: androidx.compose.ui.graphics.Color,
    codeFg: androidx.compose.ui.graphics.Color,
    fontWeightAdjustment: Int = 0,
): AnnotatedString = remember(text, codeBg, codeFg, fontWeightAdjustment) {
    renderInlineMarkdownCached(text, codeBg, codeFg, fontWeightAdjustment)
}

internal fun renderInlineMarkdown(
    text: String,
    codeBg: androidx.compose.ui.graphics.Color,
    codeFg: androidx.compose.ui.graphics.Color,
    fontWeightAdjustment: Int = 0,
): AnnotatedString = buildAnnotatedString {
    appendInlineSegment(text, codeBg, codeFg, bold = false, italic = false, fontWeightAdjustment = fontWeightAdjustment)
}

/** Recursive inline pass: bold/italic segments re-parse nested inline
 *  code (and each other) instead of appending raw text — bold-wrapped
 *  code previously rendered literal backticks. */
private fun AnnotatedString.Builder.appendInlineSegment(
    text: String,
    codeBg: androidx.compose.ui.graphics.Color,
    codeFg: androidx.compose.ui.graphics.Color,
    bold: Boolean,
    italic: Boolean,
    fontWeightAdjustment: Int = 0,
) {
    var i = 0
    while (i < text.length) {
        when {
            text.startsWith("**", i) -> {
                val end = text.indexOf("**", i + 2)
                if (end > i + 2) {
                    withStyle(
                        SpanStyle(
                            fontWeight = normalizedFontWeight(FontWeight.SemiBold, fontWeightAdjustment),
                            fontStyle = if (italic) FontStyle.Italic else null,
                        ),
                    ) {
                        appendInlineSegment(
                            text.substring(i + 2, end),
                            codeBg,
                            codeFg,
                            bold = true,
                            italic = italic,
                            fontWeightAdjustment = fontWeightAdjustment,
                        )
                    }
                    i = end + 2
                } else {
                    append("**")
                    i += 2
                }
            }
            text[i] == '`' -> {
                val end = text.indexOf('`', i + 1)
                if (end > i + 1) {
                    withStyle(
                        SpanStyle(
                            fontFamily = AragentMono.label.fontFamily,
                            fontSize = AragentMono.label.fontSize,
                            background = codeBg,
                            color = codeFg,
                        ),
                    ) {
                        // Narrow spaces inside the span give the pill its
                        // horizontal padding without widening gaps before
                        // punctuation (SpanStyle backgrounds have no
                        // padding/rounding).
                        append('\u2009')
                        append(text.substring(i + 1, end))
                        append('\u2009')
                    }
                    i = end + 1
                } else {
                    append('`')
                    i += 1
                }
            }
            text[i] == '*' && i + 1 < text.length && text[i + 1] != ' ' -> {
                val end = text.indexOf('*', i + 1)
                if (end > i + 1) {
                    withStyle(
                        SpanStyle(
                            fontStyle = FontStyle.Italic,
                            fontWeight = if (bold) {
                                normalizedFontWeight(FontWeight.SemiBold, fontWeightAdjustment)
                            } else {
                                null
                            },
                        ),
                    ) {
                        appendInlineSegment(
                            text.substring(i + 1, end),
                            codeBg,
                            codeFg,
                            bold = bold,
                            italic = true,
                            fontWeightAdjustment = fontWeightAdjustment,
                        )
                    }
                    i = end + 1
                } else {
                    append('*')
                    i += 1
                }
            }
            else -> {
                append(text[i])
                i += 1
            }
        }
    }
}

@Composable
fun CodeBlockCard(
    code: String,
    language: String = "",
    modifier: Modifier = Modifier,
    selectable: Boolean = true,
) {
    // Language label is intentionally not rendered (prototype reserves the
    // left side for future language icons); header keeps Wrap + Copy at end.
    val spacing = LocalAragentSpacingTokens.current
    var wrapped by rememberSaveable { mutableStateOf(false) }
    var actionsHeightPx by remember { mutableIntStateOf(0) }
    val actionsHeight = with(LocalDensity.current) { actionsHeightPx.toDp() }
    val contentTopPadding = if (actionsHeightPx > 0) actionsHeight + spacing.xs else spacing.sm
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHighest,
        shape = MaterialTheme.shapes.small,
        modifier = modifier.fillMaxWidth(),
    ) {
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
                        text = code,
                        style = AragentMono.bodyStyle(),
                        color = MaterialTheme.colorScheme.onSurface,
                        softWrap = wrapped,
                    )
                }
            }
            // Floating overlay actions at the top-right inside the
            // body (viewer-button pattern): no header strip.
            Row(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .onSizeChanged { actionsHeightPx = it.height }
                    .padding(top = spacing.xxs, end = spacing.xxs),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.End,
            ) {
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
    }
}
