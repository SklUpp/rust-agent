package dev.aragent.core.ui

/** CommonMark treats a tab as advancing to the next 4-column tab stop. */
internal const val MARKDOWN_TAB_STOP = 4

/** A fence opener may be indented at most this many columns. */
internal const val MARKDOWN_MAX_FENCE_INDENT = 3

/** Returns `(columns, firstNonWhitespaceIndex)` for [start]..[end].
 *  CommonMark indentation is spaces/tabs only; tabs advance to the next
 *  4-column tab stop. */
internal fun fenceIndentColumns(input: String, start: Int, end: Int): Pair<Int, Int> {
    var columns = 0
    var first = start
    while (first < end) {
        when (input[first]) {
            ' ' -> columns += 1
            '\t' -> columns += MARKDOWN_TAB_STOP - columns % MARKDOWN_TAB_STOP
            else -> return columns to first
        }
        first++
    }
    return columns to first
}

/** CommonMark opening-fence indentation in columns. */
internal fun leadingFenceIndent(line: String): Int =
    fenceIndentColumns(line, 0, line.length).first

/** Removes up to [maxColumns] columns of leading space/tab indentation from
 *  a fence or indented-code content line (CommonMark 4.4/4.5). A tab that
 *  crosses the limit leaves its remaining columns as spaces. */
internal fun stripFenceIndent(line: String, maxColumns: Int): String {
    var columns = 0
    var index = 0
    while (index < line.length && columns < maxColumns) {
        when (line[index]) {
            ' ' -> {
                columns++
                index++
            }
            '\t' -> {
                val next = columns + (MARKDOWN_TAB_STOP - columns % MARKDOWN_TAB_STOP)
                if (next <= maxColumns) {
                    columns = next
                    index++
                } else {
                    val remaining = next - maxColumns
                    return " ".repeat(remaining) + line.substring(index + 1)
                }
            }
            else -> break
        }
    }
    return line.substring(index)
}
