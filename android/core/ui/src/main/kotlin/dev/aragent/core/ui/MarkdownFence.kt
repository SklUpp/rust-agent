package dev.aragent.core.ui

/** CommonMark treats a tab as advancing to the next 4-column tab stop. */
internal const val MARKDOWN_TAB_STOP = 4

/** A fence opener may be indented at most this many columns. */
internal const val MARKDOWN_MAX_FENCE_INDENT = 3

/** Returns `(columns, firstNonWhitespaceIndex)` for [start]..[end]. */
internal fun fenceIndentColumns(input: String, start: Int, end: Int): Pair<Int, Int> {
    var columns = 0
    var first = start
    while (first < end && input[first].isWhitespace()) {
        columns = when (input[first]) {
            '\t' -> columns + (MARKDOWN_TAB_STOP - columns % MARKDOWN_TAB_STOP)
            else -> columns + 1
        }
        first++
    }
    return columns to first
}

/** CommonMark opening-fence indentation in columns. */
internal fun leadingFenceIndent(line: String): Int =
    fenceIndentColumns(line, 0, line.length).first

/** Removes up to [maxSpaces] leading spaces from a fence content line
 *  (CommonMark 4.5: an indented opening fence strips its indentation). */
internal fun stripFenceIndent(line: String, maxSpaces: Int): String {
    var remove = 0
    while (remove < maxSpaces && remove < line.length && line[remove] == ' ') remove++
    return line.substring(remove)
}
