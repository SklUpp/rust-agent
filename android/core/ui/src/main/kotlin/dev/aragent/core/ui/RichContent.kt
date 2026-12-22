package dev.aragent.core.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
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
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

sealed interface MarkdownBlock {
    data class Paragraph(val text: String) : MarkdownBlock
    data class Heading(val level: Int, val text: String) : MarkdownBlock
    data class Bullet(val prefix: String, val text: String) : MarkdownBlock
    data class CodeFence(val language: String, val code: String) : MarkdownBlock
    data class Blockquote(val text: String) : MarkdownBlock
    data class Table(val header: List<String>, val rows: List<List<String>>) : MarkdownBlock
    data object Divider : MarkdownBlock
}

private val markdownHorizontalRule = Regex(
    """^(?:\*\s*){3,}$|^(?:-\s*){3,}$|^(?:_\s*){3,}$""",
)

private val markdownTableSeparatorCell = Regex("""^:?-{3,}:?$""")

private val markdownHeadingMarker = Regex("""^#{1,6}\s+""")

private val markdownListItemMarker = Regex("""^(?:[-*+•]|\d+\.)\s+""")

private fun startsOtherMarkdownBlock(line: String): Boolean {
    val trimmed = line.trimStart()
    return trimmed.startsWith("```") ||
        markdownHeadingMarker.containsMatchIn(trimmed) ||
        markdownHorizontalRule.matches(trimmed.trimEnd()) ||
        trimmed.startsWith(">") ||
        markdownListItemMarker.containsMatchIn(trimmed)
}

fun parseMarkdownBlocks(input: String): List<MarkdownBlock> {
    if (input.isEmpty()) return emptyList()
    val lines = input.lines()
    val blocks = mutableListOf<MarkdownBlock>()
    val paragraphBuf = mutableListOf<String>()
    var inFence = false
    var fenceLang = ""
    val fenceBuf = mutableListOf<String>()
    var idx = 0

    fun flushParagraph() {
        if (paragraphBuf.isNotEmpty()) {
            blocks += MarkdownBlock.Paragraph(paragraphBuf.joinToString("\n"))
            paragraphBuf.clear()
        }
    }

    while (idx < lines.size) {
        val rawLine = lines[idx]
        val trimmed = rawLine.trimStart()
        if (trimmed.startsWith("```")) {
            if (!inFence) {
                flushParagraph()
                inFence = true
                fenceLang = trimmed.removePrefix("```").trim()
                fenceBuf.clear()
            } else {
                blocks += MarkdownBlock.CodeFence(
                    language = fenceLang,
                    code = fenceBuf.joinToString("\n"),
                )
                inFence = false
                fenceLang = ""
                fenceBuf.clear()
            }
            idx++
            continue
        }
        if (inFence) {
            fenceBuf += rawLine
            idx++
            continue
        }
        if (rawLine.isBlank()) {
            flushParagraph()
            idx++
            continue
        }
        val headingMatch = Regex("""^(#{1,4})\s+(.+)$""").matchEntire(trimmed)
        if (headingMatch != null) {
            flushParagraph()
            blocks += MarkdownBlock.Heading(
                level = headingMatch.groupValues[1].length,
                text = headingMatch.groupValues[2].trim(),
            )
            idx++
            continue
        }
        if (markdownHorizontalRule.matches(trimmed.trimEnd())) {
            flushParagraph()
            blocks += MarkdownBlock.Divider
            idx++
            continue
        }
        if (trimmed.contains('|') && idx + 1 < lines.size) {
            val header = splitMarkdownTableRow(trimmed)
            val separator = splitMarkdownTableRow(lines[idx + 1])
            if (isMarkdownTableSeparator(lines[idx + 1]) &&
                separator.size == header.size &&
                header.isNotEmpty() &&
                header.any { it.isNotEmpty() }
            ) {
                flushParagraph()
                val rows = mutableListOf<List<String>>()
                var rowIdx = idx + 2
                while (rowIdx < lines.size) {
                    val candidate = lines[rowIdx]
                    if (candidate.isBlank() ||
                        !candidate.contains('|') ||
                        isMarkdownTableSeparator(candidate) ||
                        startsOtherMarkdownBlock(candidate)
                    ) {
                        break
                    }
                    rows += fitMarkdownTableRow(splitMarkdownTableRow(candidate), header.size)
                    rowIdx++
                }
                blocks += MarkdownBlock.Table(header = header, rows = rows)
                idx = rowIdx
                continue
            }
        }
        if (trimmed.startsWith(">")) {
            flushParagraph()
            val quoteBuf = mutableListOf<String>()
            while (idx < lines.size) {
                val quoted = lines[idx].trimStart()
                if (!quoted.startsWith(">")) break
                quoteBuf += quoted.removePrefix(">").removePrefix(" ").trimEnd()
                idx++
            }
            blocks += MarkdownBlock.Blockquote(quoteBuf.joinToString("\n"))
            continue
        }
        val bulletMatch = Regex("""^([-*•]|\d+\.)\s+(.+)$""").matchEntire(trimmed)
        if (bulletMatch != null) {
            flushParagraph()
            blocks += MarkdownBlock.Bullet(
                prefix = if (bulletMatch.groupValues[1] in listOf("-", "*", "•")) "•" else bulletMatch.groupValues[1],
                text = bulletMatch.groupValues[2],
            )
            idx++
            continue
        }
        paragraphBuf += rawLine
        idx++
    }

    if (inFence) {
        blocks += MarkdownBlock.CodeFence(
            language = fenceLang,
            code = fenceBuf.joinToString("\n"),
        )
    } else {
        flushParagraph()
    }
    return blocks
}

private fun isMarkdownTableSeparator(line: String): Boolean {
    if (!line.contains('|')) return false
    val cells = splitMarkdownTableRow(line)
    return cells.isNotEmpty() && cells.all { markdownTableSeparatorCell.matches(it) }
}

private fun splitMarkdownTableRow(line: String): List<String> {
    var body = line.trim()
    if (body.startsWith("|")) body = body.substring(1)
    if (endsWithUnescapedPipe(body)) body = body.dropLast(1)
    val cells = mutableListOf<String>()
    val cell = StringBuilder()
    for (ch in body) {
        if (ch != '|') {
            cell.append(ch)
            continue
        }
        var backslashes = 0
        while (backslashes < cell.length &&
            cell[cell.length - 1 - backslashes] == '\\'
        ) {
            backslashes++
        }
        if (backslashes % 2 == 1) {
            cell.deleteCharAt(cell.length - 1)
            cell.append('|')
        } else {
            cells += cell.toString().trim()
            cell.clear()
        }
    }
    cells += cell.toString().trim()
    return cells
}

private fun endsWithUnescapedPipe(value: String): Boolean {
    if (!value.endsWith("|")) return false
    var backslashes = 0
    var i = value.length - 2
    while (i >= 0 && value[i] == '\\') {
        backslashes++
        i--
    }
    return backslashes % 2 == 0
}

private fun fitMarkdownTableRow(cells: List<String>, columnCount: Int): List<String> =
    List(columnCount) { index -> cells.getOrElse(index) { "" } }

/*
 * Parsing dominates markdown rendering: a long transcript row costs tens of
 * milliseconds to parse and microseconds to lay out. Bounded caches keep that
 * work from repeating when lazy rows are recycled and when a streaming message
 * grows token by token. Each is capped by entry count and retained characters,
 * so a long session cannot grow them without limit.
 */
private const val MAX_CACHED_PARSE_ENTRIES = 64
private const val MAX_CACHED_PARSE_CHARS = 256 * 1024
private const val MAX_STREAM_SNAPSHOTS = 8
private const val MAX_STREAM_SNAPSHOT_CHARS = 256 * 1024
private const val MAX_CACHED_INLINE_ENTRIES = 256
private const val MAX_CACHED_INLINE_CHARS = 64 * 1024

/** Access-ordered LRU bounded by entry count and the weight of its keys. */
private class BoundedMarkdownCache<K : Any, V : Any>(
    private val maxEntries: Int,
    private val maxCharacters: Int,
) {
    private class Entry<V>(val value: V, val weight: Int)

    private val entries = LinkedHashMap<K, Entry<V>>(16, 0.75f, true)
    private var characters = 0

    @Synchronized
    fun get(key: K): V? = entries[key]?.value

    @Synchronized
    fun put(key: K, weight: Int, value: V) {
        if (weight > maxCharacters) return
        val previous = entries.put(key, Entry(value, weight))
        if (previous != null) characters -= previous.weight
        characters += weight
        val iterator = entries.entries.iterator()
        while ((entries.size > maxEntries || characters > maxCharacters) && iterator.hasNext()) {
            val eldest = iterator.next()
            characters -= eldest.value.weight
            iterator.remove()
        }
    }
}

/**
 * Blocks parsed up to [stableLength], a blank line outside a code fence.
 * Appending after that line cannot change them, so a streamed message only
 * needs to re-parse the block that is still being written.
 */
private class StableMarkdownPrefix(
    val text: String,
    val stableLength: Int,
    val stableBlocks: List<MarkdownBlock>,
)

private class StablePrefixCache(
    private val maxEntries: Int,
    private val maxCharacters: Int,
) {
    private val entries = ArrayDeque<StableMarkdownPrefix>()
    private var characters = 0

    @Synchronized
    fun find(text: String): StableMarkdownPrefix? {
        var best: StableMarkdownPrefix? = null
        for (candidate in entries) {
            if (text.length > candidate.text.length && text.startsWith(candidate.text)) {
                val current = best
                if (current == null || candidate.text.length > current.text.length) {
                    best = candidate
                }
            }
        }
        return best
    }

    @Synchronized
    fun record(snapshot: StableMarkdownPrefix) {
        val iterator = entries.iterator()
        while (iterator.hasNext()) {
            val existing = iterator.next()
            if (snapshot.text.startsWith(existing.text)) {
                characters -= existing.text.length
                iterator.remove()
            }
        }
        entries.addLast(snapshot)
        characters += snapshot.text.length
        while ((entries.size > maxEntries || characters > maxCharacters) && entries.isNotEmpty()) {
            characters -= entries.removeFirst().text.length
        }
    }
}

private val markdownBlockCache = BoundedMarkdownCache<String, List<MarkdownBlock>>(
    maxEntries = MAX_CACHED_PARSE_ENTRIES,
    maxCharacters = MAX_CACHED_PARSE_CHARS,
)

private val inlineMarkdownCache = BoundedMarkdownCache<InlineMarkdownKey, AnnotatedString>(
    maxEntries = MAX_CACHED_INLINE_ENTRIES,
    maxCharacters = MAX_CACHED_INLINE_CHARS,
)

private val stablePrefixCache = StablePrefixCache(
    maxEntries = MAX_STREAM_SNAPSHOTS,
    maxCharacters = MAX_STREAM_SNAPSHOT_CHARS,
)

private val markdownCacheLock = Any()

private data class InlineMarkdownKey(
    val text: String,
    val codeBg: androidx.compose.ui.graphics.Color,
    val codeFg: androidx.compose.ui.graphics.Color,
)

/**
 * Index just after the last blank line outside a code fence at or after [from].
 * [parseMarkdownBlocks] is stateless across such a line (paragraphs are
 * flushed, tables/quotes/lists end), so text before and after it parses
 * independently and the results can be concatenated.
 */
private fun stableBoundary(input: String, from: Int): Int {
    var index = from
    var lastBoundary = from
    var inFence = false
    while (index <= input.length) {
        var lineEnd = index
        while (lineEnd < input.length && input[lineEnd] != '\n' && input[lineEnd] != '\r') {
            lineEnd++
        }
        val hasBreak = lineEnd < input.length
        val breakLength = if (
            hasBreak &&
            input[lineEnd] == '\r' &&
            lineEnd + 1 < input.length &&
            input[lineEnd + 1] == '\n'
        ) {
            2
        } else {
            1
        }
        var first = index
        while (first < lineEnd && input[first].isWhitespace()) first++
        val fenceLine = lineEnd - first >= 3 &&
            input[first] == '`' &&
            input[first + 1] == '`' &&
            input[first + 2] == '`'
        if (fenceLine) {
            inFence = !inFence
        } else if (!inFence && first == lineEnd && hasBreak) {
            lastBoundary = lineEnd + breakLength
        }
        if (!hasBreak) break
        index = lineEnd + breakLength
    }
    return lastBoundary
}

private fun parseMarkdownBlocksCached(input: String): List<MarkdownBlock> {
    if (input.isEmpty()) return emptyList()
    markdownBlockCache.get(input)?.let { return it }
    synchronized(markdownCacheLock) {
        markdownBlockCache.get(input)?.let { return it }
        val stable = stablePrefixCache.find(input)
        if (stable != null) {
            val boundary = stableBoundary(input, stable.stableLength)
            val prefixBlocks = if (boundary > stable.stableLength) {
                stable.stableBlocks + parseMarkdownBlocks(
                    input.substring(stable.stableLength, boundary),
                )
            } else {
                stable.stableBlocks
            }
            val tail = parseMarkdownBlocks(input.substring(boundary))
            stablePrefixCache.record(StableMarkdownPrefix(input, boundary, prefixBlocks))
            val blocks = if (tail.isEmpty()) prefixBlocks else prefixBlocks + tail
            if (boundary == input.length) {
                markdownBlockCache.put(input, input.length, blocks)
            }
            return blocks
        }
        val boundary = stableBoundary(input, 0)
        if (boundary == 0) {
            val blocks = parseMarkdownBlocks(input)
            stablePrefixCache.record(StableMarkdownPrefix(input, 0, emptyList()))
            markdownBlockCache.put(input, input.length, blocks)
            return blocks
        }
        val prefixBlocks = parseMarkdownBlocks(input.substring(0, boundary))
        val tail = parseMarkdownBlocks(input.substring(boundary))
        val blocks = if (tail.isEmpty()) prefixBlocks else prefixBlocks + tail
        stablePrefixCache.record(StableMarkdownPrefix(input, boundary, prefixBlocks))
        markdownBlockCache.put(input, input.length, blocks)
        return blocks
    }
}

private fun renderInlineMarkdownCached(
    text: String,
    codeBg: androidx.compose.ui.graphics.Color,
    codeFg: androidx.compose.ui.graphics.Color,
): AnnotatedString {
    val key = InlineMarkdownKey(text, codeBg, codeFg)
    inlineMarkdownCache.get(key)?.let { return it }
    val rendered = renderInlineMarkdown(text, codeBg, codeFg)
    inlineMarkdownCache.put(key, text.length, rendered)
    return rendered
}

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
    val inlineCodeBg = MaterialTheme.colorScheme.surfaceContainerHighest
    val inlineCodeFg = MaterialTheme.colorScheme.primary

    Column(
        modifier = modifier,
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        visibleBlocks.forEach { block ->
            when (block) {
                is MarkdownBlock.Heading -> {
                    val style = when (block.level) {
                        1 -> MaterialTheme.typography.titleMedium
                        2 -> MaterialTheme.typography.titleSmall
                        else -> MaterialTheme.typography.labelLarge
                    }
                    Text(
                        text = rememberInlineMarkdown(block.text, inlineCodeBg, inlineCodeFg),
                        style = style,
                    )
                }
                is MarkdownBlock.Bullet -> {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(start = 4.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            text = block.prefix,
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.primary,
                            fontWeight = FontWeight.SemiBold,
                        )
                        Text(
                            text = rememberInlineMarkdown(block.text, inlineCodeBg, inlineCodeFg),
                            style = MaterialTheme.typography.bodyMedium,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
                is MarkdownBlock.Paragraph -> {
                    Text(
                        text = rememberInlineMarkdown(block.text, inlineCodeBg, inlineCodeFg),
                        style = MaterialTheme.typography.bodyMedium,
                    )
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
                                    .background(MaterialTheme.colorScheme.primary),
                            )
                            Text(
                                text = rememberInlineMarkdown(block.text, inlineCodeBg, inlineCodeFg),
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(horizontal = 10.dp, vertical = 7.dp),
                            )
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
                        modifier = Modifier.padding(vertical = 4.dp),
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

    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(1.dp, borderColor),
        modifier = Modifier.fillMaxWidth(),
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
                HorizontalDivider(color = borderColor.copy(alpha = 0.6f))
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
    val dividerColor = borderColor.copy(alpha = 0.6f)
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
            Text(
                text = rememberInlineMarkdown(cell.ifBlank { " " }, inlineCodeBg, inlineCodeFg),
                style = if (isHeader) {
                    MaterialTheme.typography.labelMedium
                } else {
                    MaterialTheme.typography.bodySmall
                },
                fontWeight = if (isHeader) FontWeight.SemiBold else null,
                modifier = Modifier
                    .width(widths.getOrElse(index) { 120.dp })
                    .padding(horizontal = 10.dp, vertical = 7.dp),
            )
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

private fun renderInlineMarkdown(
    text: String,
    codeBg: androidx.compose.ui.graphics.Color,
    codeFg: androidx.compose.ui.graphics.Color,
): AnnotatedString = buildAnnotatedString {
    var i = 0
    while (i < text.length) {
        when {
            text.startsWith("**", i) -> {
                val end = text.indexOf("**", i + 2)
                if (end > i + 2) {
                    withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) {
                        append(text.substring(i + 2, end))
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
                            fontFamily = FontFamily.Monospace,
                            fontSize = 13.sp,
                            background = codeBg,
                            color = codeFg,
                        ),
                    ) {
                        append(" ${text.substring(i + 1, end)} ")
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
                    withStyle(SpanStyle(fontStyle = FontStyle.Italic)) {
                        append(text.substring(i + 1, end))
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
                    .padding(start = 12.dp, end = 4.dp, top = 2.dp, bottom = 2.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = language.ifBlank { "code" },
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    fontFamily = FontFamily.Monospace,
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
                        modifier = Modifier.size(14.dp),
                    )
                    Spacer(Modifier.width(4.dp))
                    Text(
                        text = if (copied) "Copied" else "Copy",
                        style = MaterialTheme.typography.labelSmall,
                    )
                }
            }
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
            SelectionContainer {
                Text(
                    text = code,
                    style = MaterialTheme.typography.bodySmall.copy(
                        fontFamily = FontFamily.Monospace,
                        lineHeight = 18.sp,
                    ),
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(12.dp),
                )
            }
        }
    }
}
