package dev.aragent.core.ui

sealed interface MarkdownBlock {
    data class Paragraph(val text: String) : MarkdownBlock
    data class Heading(val level: Int, val text: String) : MarkdownBlock
    data class Bullet(val prefix: String, val text: String) : MarkdownBlock
    data class CodeFence(val language: String, val code: String) : MarkdownBlock
    /** CommonMark 4-space indented code block (no info string, no fence). */
    data class IndentedCode(val code: String) : MarkdownBlock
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

private val markdownHeading = Regex("""^(#{1,6})\s+(.+)$""")

private val markdownBullet = Regex("""^([-*+•]|\d+\.)\s+(.+)$""")

private const val MIN_FENCE_LENGTH = 3
private const val INDENTED_CODE_COLUMNS = 4

/** Fence opener at the start of [trimmed]: `` ` `` or `~` repeated at
 *  least [MIN_FENCE_LENGTH] times. Returns `(char, runLength)` or null. */
private fun fenceOpener(trimmed: String): Pair<Char, Int>? {
    val first = trimmed.firstOrNull()
    val run = if (first == null) 0 else trimmed.takeWhile { it == first }.length
    val isFenceChar = first == '`' || first == '~'
    // Backtick fence info strings may not contain backticks (the run
    // already consumed the maximal prefix, so any further backtick in
    // the info disqualifies it as an opener).
    val hasBacktickInfo = first == '`' && trimmed.substring(run).contains('`')
    val validRun = first != null && isFenceChar && run >= MIN_FENCE_LENGTH
    val valid = validRun && !hasBacktickInfo
    return if (first != null && valid) first to run else null
}

private fun startsOtherMarkdownBlock(line: String): Boolean {
    val trimmed = line.trimStart()
    val (indent, fenceStart) = fenceIndentColumns(line, 0, line.length)
    val fenceText = line.substring(fenceStart)
    return (indent <= MARKDOWN_MAX_FENCE_INDENT && fenceOpener(fenceText) != null) ||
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
    var fenceChar = '`'
    var fenceLength = MIN_FENCE_LENGTH
    var fenceIndent = 0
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
        val (indent, fenceStart) = fenceIndentColumns(rawLine, 0, rawLine.length)
        val fenceText = rawLine.substring(fenceStart)
        val fence = if (indent <= MARKDOWN_MAX_FENCE_INDENT) fenceOpener(fenceText) else null
        // A closer carries no info string: a longer fenced line with a
        // language (````markdown inside ```) is content, not a closer.
        val fenceMatches = fence != null &&
            fence.first == fenceChar &&
            fence.second >= fenceLength &&
            fenceText.substring(fence.second).isBlank()
        if (fence != null && (!inFence || fenceMatches)) {
            if (!inFence) {
                flushParagraph()
                inFence = true
                fenceChar = fence.first
                fenceLength = fence.second
                fenceIndent = indent
                fenceLang = fenceText.substring(fence.second).trim()
                fenceBuf.clear()
            } else {
                blocks += MarkdownBlock.CodeFence(
                    language = fenceLang,
                    code = fenceBuf.joinToString("\n"),
                )
                inFence = false
                fenceChar = '`'
                fenceLength = MIN_FENCE_LENGTH
                fenceIndent = 0
                fenceLang = ""
                fenceBuf.clear()
            }
            idx++
            continue
        }
        if (inFence) {
            fenceBuf += stripFenceIndent(rawLine, fenceIndent)
            idx++
            continue
        }
        if (rawLine.isBlank()) {
            flushParagraph()
            idx++
            continue
        }
        if (paragraphBuf.isEmpty() && indent >= INDENTED_CODE_COLUMNS) {
            val codeLines = mutableListOf<String>()
            while (idx < lines.size) {
                val candidate = lines[idx]
                if (candidate.isBlank()) {
                    codeLines += ""
                    idx++
                    continue
                }
                val (candidateIndent, _) = fenceIndentColumns(candidate, 0, candidate.length)
                if (candidateIndent < INDENTED_CODE_COLUMNS) break
                codeLines += stripFenceIndent(candidate, INDENTED_CODE_COLUMNS)
                idx++
            }
            while (codeLines.isNotEmpty() && codeLines.last().isEmpty()) {
                codeLines.removeAt(codeLines.lastIndex)
            }
            if (codeLines.isNotEmpty()) {
                blocks += MarkdownBlock.IndentedCode(codeLines.joinToString("\n"))
            }
            continue
        }
        val headingMatch = markdownHeading.matchEntire(trimmed)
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
                    val cells = splitMarkdownTableRow(candidate)
                    rows += List(header.size) { index -> cells.getOrElse(index) { "" } }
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
        val bulletMatch = markdownBullet.matchEntire(trimmed)
        if (bulletMatch != null) {
            flushParagraph()
            blocks += MarkdownBlock.Bullet(
                prefix = when (bulletMatch.groupValues[1]) {
                    "-", "*", "+", "•" -> "•"
                    else -> bulletMatch.groupValues[1]
                },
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

/** Inline Markdown link `[label](url)` parsed by [parseMarkdownLinkAt]. */
data class MarkdownLink(val label: String, val url: String, val nextIndex: Int)

/**
 * Parse a `[label](url)` link starting at [start] (which must point at `[`).
 * Returns null when no well-formed link starts there: the label must be
 * non-empty and single-line, the destination non-empty without whitespace.
 * Inline markup in the label is returned verbatim for the renderer.
 */
fun parseMarkdownLinkAt(text: String, start: Int): MarkdownLink? {
    val closeLabel = if (start in text.indices && text[start] == '[') {
        findLinkLabelEnd(text, start + 1)
    } else {
        -1
    }
    val closeUrl = if (
        closeLabel >= 0 &&
        closeLabel + 1 < text.length &&
        text[closeLabel + 1] == '('
    ) {
        findLinkDestinationEnd(text, closeLabel + 2)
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

/** Index of the `)` closing a link destination starting at [start], or -1
 *  when unterminated. Parentheses inside the destination (for example
 *  `javascript:alert(1)`) must balance so the outer `)` is found. */
private fun findLinkDestinationEnd(text: String, start: Int): Int {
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

private const val LINK_LABEL_INVALID = -2

/** Index of the `]` closing a link label starting at [labelStart], or -1
 *  when the label is unterminated, spans lines, or runs past the text end. */
private fun findLinkLabelEnd(text: String, labelStart: Int): Int {
    var index = labelStart
    var depth = 0
    var end = -1
    while (index < text.length && end == -1) {
        when (text[index]) {
            '\\' -> index++
            '[' -> depth++
            ']' -> if (depth == 0) end = index else depth--
            '\n', '\r' -> end = LINK_LABEL_INVALID
        }
        index++
    }
    return if (end == LINK_LABEL_INVALID) -1 else end
}

/** Only absolute `http://` and `https://` links are clickable in chat. */
fun isClickableMarkdownUrl(url: String): Boolean {
    val lower = url.lowercase()
    return (lower.startsWith("http://") && url.length > "http://".length) ||
        (lower.startsWith("https://") && url.length > "https://".length)
}
