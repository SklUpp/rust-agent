package dev.aragent.core.chatui

/** Per-tool truncation axis for the one-line header input preview:
 *  - [TailPriority] (read): keep the tail/filename+extension;
 *  - [Middle] (edit/write/patterns): keep the path start and the
 *    filename+extension at the end around `…`;
 *  - [HeadPriority] (bash/eval): keep the start. */
internal enum class ToolInputTruncation {
    TailPriority,
    Middle,
    HeadPriority,
}

private const val MIN_TRUNCATE_FIT_MIDDLE = 4
private val HEAD_PRIORITY_TOOLS = setOf(
    "bash",
    "shell",
    "eval",
    "think",
    "task",
    "todo",
    "glob",
    "find",
    "grep",
    "ast_grep",
    "web_search",
    "web_fetch",
)

/** The project's per-tool header-input truncation rule. */
internal fun toolInputTruncation(toolName: String): ToolInputTruncation {
    val lower = toolName.lowercase()
    return when {
        lower == "read" -> ToolInputTruncation.TailPriority
        lower in HEAD_PRIORITY_TOOLS ||
            ToolRendererRegistry.specFor(toolName).commandMode != ToolCommandMode.None ->
            ToolInputTruncation.HeadPriority
        else -> ToolInputTruncation.Middle
    }
}

/** Truncates [text] to [maxChars] using [policy]'s axis. */
internal fun truncateToolInput(
    text: String,
    policy: ToolInputTruncation,
    maxChars: Int = COLLAPSED_INPUT_MAX_CHARS,
): String = when (policy) {
    ToolInputTruncation.TailPriority -> startTruncatePath(text, maxChars)
    ToolInputTruncation.HeadPriority -> endTruncate(text, maxChars)
    ToolInputTruncation.Middle -> middleTruncate(text, maxChars)
}

/** Truncates [text] under [policy] to the largest prefix/budget
 *  variant accepted by [fits], respecting the 52-char cap first. Pure
 *  except for the [fits] callback so the composable can measure real
 *  text widths. */
internal fun truncateToolInputToFit(
    text: String,
    policy: ToolInputTruncation,
    maxChars: Int = COLLAPSED_INPUT_MAX_CHARS,
    fits: (String) -> Boolean,
): String {
    val capped = truncateToolInput(text, policy, maxChars)
    if (fits(capped)) return capped
    val minChars = when (policy) {
        ToolInputTruncation.TailPriority, ToolInputTruncation.HeadPriority -> 1
        ToolInputTruncation.Middle -> MIN_TRUNCATE_FIT_MIDDLE
    }
    var low = minChars
    var high = capped.length - 1
    var best = if (policy == ToolInputTruncation.Middle) "…" else endTruncate(capped, 1)
    while (low <= high) {
        val mid = (low + high) / 2
        val candidate = truncateToolInput(capped, policy, mid)
        if (fits(candidate)) {
            best = candidate
            low = mid + 1
        } else {
            high = mid - 1
        }
    }
    return best
}
