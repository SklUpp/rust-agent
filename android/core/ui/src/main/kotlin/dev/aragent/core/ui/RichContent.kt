package dev.aragent.core.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.IconButton
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

@Composable
fun MarkdownText(
    text: String,
    modifier: Modifier = Modifier,
    blockLimit: Int = Int.MAX_VALUE,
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

    Column(
        modifier = modifier,
        verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
    ) {
        visibleBlocks.forEach { block ->
            when (block) {
                is MarkdownBlock.Heading -> {
                    val style = when (block.level) {
                        1 -> MaterialTheme.typography.titleMedium
                        2 -> MaterialTheme.typography.titleSmall
                        else -> MaterialTheme.typography.labelLarge
                    }
                    SelectionContainer {
                        Text(
                            text = rememberInlineMarkdown(block.text, inlineCodeBg, inlineCodeFg),
                            style = style,
                        )
                    }
                }
                is MarkdownBlock.Bullet -> {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(start = LocalAragentSpacingTokens.current.xs),
                        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
                    ) {
                        Text(
                            text = block.prefix,
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            fontWeight = FontWeight.SemiBold,
                        )
                        SelectionContainer(modifier = Modifier.weight(1f)) {
                            Text(
                                text = rememberInlineMarkdown(block.text, inlineCodeBg, inlineCodeFg),
                                style = MaterialTheme.typography.bodyMedium,
                            )
                        }
                    }
                }
                is MarkdownBlock.Paragraph -> {
                    SelectionContainer {
                        Text(
                            text = rememberInlineMarkdown(block.text, inlineCodeBg, inlineCodeFg),
                            style = MaterialTheme.typography.bodyMedium,
                        )
                    }
                }
                is MarkdownBlock.CodeFence -> {
                    CodeBlockCard(
                        code = block.code,
                        language = block.language,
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
                            Box(
                                modifier = Modifier
                                    .width(3.dp)
                                    .fillMaxHeight()
                                    .background(MaterialTheme.colorScheme.onSurfaceVariant),
                            )
                            SelectionContainer {
                                Text(
                                    text = rememberInlineMarkdown(block.text, inlineCodeBg, inlineCodeFg),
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
    val expandDescription = stringResource(R.string.table_expand_details)

    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier
            .fillMaxWidth()
            .clickable { showFullView = true }
            .semantics { contentDescription = expandDescription },
    ) {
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
    if (showFullView) {
        TableFullViewDialog(table = table) { showFullView = false }
    }
}

/** Plain-text rendering of a table for the full-screen view: header and
 *  every row, cells joined by ` | `, blank cells kept as a single space. */
internal fun tablePlainText(table: MarkdownBlock.Table): String =
    (listOf(table.header) + table.rows).joinToString("\n") { row ->
        row.joinToString(" | ") { cell -> cell.ifBlank { " " } }
    }

/** Full-screen table viewer (mirrors the diff full-view pattern): header
 *  with close affordance over the complete table as scrollable mono text. */
@Composable
private fun TableFullViewDialog(
    table: MarkdownBlock.Table,
    onDismiss: () -> Unit,
) {
    val plainText = remember(table) { tablePlainText(table) }
    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Surface(
            color = MaterialTheme.colorScheme.background,
            modifier = Modifier.fillMaxSize(),
        ) {
            Column(modifier = Modifier.fillMaxSize()) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = LocalAragentSpacingTokens.current.md, vertical = LocalAragentSpacingTokens.current.xxs),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                ) {
                    Text(
                        text = stringResource(R.string.table_expand_details),
                        style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    IconButton(
                        onClick = onDismiss,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Close,
                            contentDescription = stringResource(R.string.table_close),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                        )
                    }
                }
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50))
                Column(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                        .verticalScroll(rememberScrollState())
                        .padding(LocalAragentSpacingTokens.current.md),
                ) {
                    Text(
                        text = plainText,
                        style = AragentMono.body,
                        color = MaterialTheme.colorScheme.onSurface,
                        softWrap = false,
                        modifier = Modifier.horizontalScroll(rememberScrollState()),
                    )
                }
            }
        }
    }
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
            SelectionContainer(
                modifier = Modifier
                    .width(widths.getOrElse(index) { 120.dp })
                    .padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.xs),
            ) {
                Text(
                    text = rememberInlineMarkdown(cell.ifBlank { " " }, inlineCodeBg, inlineCodeFg),
                    style = if (isHeader) {
                        MaterialTheme.typography.labelMedium
                    } else {
                        MaterialTheme.typography.bodySmall
                    },
                    fontWeight = if (isHeader) FontWeight.SemiBold else null,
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
): AnnotatedString = remember(text, codeBg, codeFg) {
    renderInlineMarkdownCached(text, codeBg, codeFg)
}

internal fun renderInlineMarkdown(
    text: String,
    codeBg: androidx.compose.ui.graphics.Color,
    codeFg: androidx.compose.ui.graphics.Color,
): AnnotatedString = buildAnnotatedString {
    appendInlineSegment(text, codeBg, codeFg, bold = false, italic = false)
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
) {
    var i = 0
    while (i < text.length) {
        when {
            text.startsWith("**", i) -> {
                val end = text.indexOf("**", i + 2)
                if (end > i + 2) {
                    withStyle(
                        SpanStyle(
                            fontWeight = FontWeight.SemiBold,
                            fontStyle = if (italic) FontStyle.Italic else null,
                        ),
                    ) {
                        appendInlineSegment(text.substring(i + 2, end), codeBg, codeFg, bold = true, italic = italic)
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
                            background = codeBg,
                            color = codeFg,
                        ),
                    ) {
                        append(text.substring(i + 1, end))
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
                            fontWeight = if (bold) FontWeight.SemiBold else null,
                        ),
                    ) {
                        appendInlineSegment(text.substring(i + 1, end), codeBg, codeFg, bold = bold, italic = true)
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
) {
    var copied by remember(code) { mutableStateOf(false) }
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current

    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHighest,
        shape = MaterialTheme.shapes.small,
        modifier = modifier.fillMaxWidth(),
    ) {
        Column {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = LocalAragentSpacingTokens.current.md, end = LocalAragentSpacingTokens.current.xs, top = LocalAragentSpacingTokens.current.xxs, bottom = LocalAragentSpacingTokens.current.xxs),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = language.ifBlank { "code" },
                    style = AragentMono.label,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                TextButton(
                    onClick = {
                        clipboard.setText(AnnotatedString(code))
                        copied = true
                    },
                ) {
                    Icon(
                        imageVector = if (copied) Icons.Outlined.Check else AragentIcons.Outlined.ContentCopy,
                        contentDescription = "Copy code",
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                    )
                    Spacer(Modifier.width(LocalAragentSpacingTokens.current.xs))
                    Text(
                        text = if (copied) "Copied" else "Copy",
                        style = MaterialTheme.typography.labelSmall,
                    )
                }
            }
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50))
            SelectionContainer {
                Text(
                    text = code,
                    style = AragentMono.body,
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(LocalAragentSpacingTokens.current.sm),
                )
            }
        }
    }
}
