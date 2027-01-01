package dev.aragent.core.chatui

import dev.aragent.core.ui.formatDuration

/*
 * Details-derived header facts, failure flags, warnings, and arg-key
 * filtering extracted from ToolPresentation.kt. Pure functions over
 * details JSON; `rememberDetailsFactsLabels` stays in the hub
 * because it is Compose-bound.
 */

/** Localized wording for the compact [detailsFactsOf] header facts.
 *  Parameterized facts are lambdas over their numeric value
 *  ([failedAt] receives the 1-based index); the rest are plain
 *  strings. [Default] is the English wording the facts shipped
 *  with (`exit N`, `⏱ Ns`, `1 note`/`N notes`, …). */
internal data class DetailsFactsLabels(
    val exit: (Long) -> String = { code -> "exit $code" },
    val timedOut: String = "timed out",
    val cancelled: String = "cancelled",
    val timeoutOff: String = "⏱ off",
    val timeoutSeconds: (Long) -> String = { seconds -> "⏱ ${seconds}s" },
    val requestedSeconds: (Long) -> String = { seconds -> "req ${seconds}s" },
    val persistent: String = "persistent",
    val failedAt: (Long) -> String = { index -> "failed @$index" },
    val appliedCount: (Long) -> String = { count -> "applied $count" },
    val failedCount: (Long) -> String = { count -> "failed $count" },
    val replacements: (Long) -> String =
        { count -> if (count == 1L) "1 replacement" else "$count replacements" },
) {
    companion object {
        val Default: DetailsFactsLabels = DetailsFactsLabels()
    }
}

/**
 * Details-derived failure for shell/eval tools: the same engine
 * details fields [detailsFactsOf] projects as header facts
 * (nonzero `exitCode`/`exit_code`, true `timedOut`/`timed_out`,
 * true `cancelled`/`canceled`) also mark the tool failed even
 * when `isError` is false, so failed styling (red title/rail,
 * error body) and [toolStatusKind] do not depend on the error
 * flag alone. Gated to bash/shell/eval exactly like the facts —
 * in particular a cancelled `ask` never gains a details failure
 * here, and [ToolRun.isBenignSkip] semantics stay untouched.
 * Cheap pre-check: details carrying none of the failure keys
 * return false without a JSON parse.
 */
internal fun detailsFailureOf(toolName: String, detailsJson: String): Boolean {
    val segment = toolIdentity(toolName).normalizedName
    if (segment != "bash" && segment != "shell" && segment != "eval") return false
    if (detailsJson.isBlank()) return false
    if (!detailsJson.contains("exitCode") && !detailsJson.contains("exit_code") &&
        !detailsJson.contains("timedOut") && !detailsJson.contains("timed_out") &&
        !detailsJson.contains("cancelled") && !detailsJson.contains("canceled")
    ) {
        return false
    }
    return detailsFailureOf(toolName, parseToolJsonObject(detailsJson))
}

/** Root-taking overload for [detailsFailureOf] (parse-once). */
internal fun detailsFailureOf(toolName: String, root: JsonValue.Obj?): Boolean {
    val segment = toolIdentity(toolName).normalizedName
    if (segment != "bash" && segment != "shell" && segment != "eval") return false
    if (root == null) return false
    val code = root.longFieldOf("exitCode", "exit_code")
    if (code != null && code != 0L) return true
    if (root.boolFieldOf("timedOut", "timed_out") == true) return true
    if (root.boolFieldOf("cancelled", "canceled") == true) return true
    return false
}

/** [detailsFailureOf] for a whole [ToolRun]. */
internal fun toolDetailsFailed(tool: ToolRun): Boolean =
    detailsFailureOf(tool.name, tool.detailsJson)

/** Duration facts emitted by [formatDuration] (`131ms`, `1.2s`, `2m3s`). */
internal fun isDurationFact(fact: String): Boolean =
    Regex("""^\d+(\.\d+)?(ms|s|m\d*s?|h\d*m?|d\d*h?)$""").matches(fact)

internal fun toolDurationFallbackFact(
    toolName: String,
    durationMs: Long?,
    existingFacts: List<String>,
): String? {
    val duration = durationMs?.takeIf { it > 0L } ?: return null
    val shown = formatDuration(duration)
    return when {
        existingFacts.any { it == shown || isDurationFact(it) } -> null
        toolName == "bash" || toolName == "shell" -> shown
        toolName == "eval" && duration > EVAL_DURATION_FACT_MIN_MS -> shown
        else -> null
    }
}

/**
 * Compact header facts projected from engine `details` only, via
 * [parseToolJsonObject] (camel/snake normalized once in the helpers
 * above). All wording comes from [labels]
 * ([DetailsFactsLabels.Default] unless a localized set is passed);
 * the forms in parentheses below are the Default renderings.
 * Present-and-non-default fields only; absent fields render
 * nothing — never parsed from output text, never invented:
 * - bash/shell: nonzero `exitCode`/`exit_code` (`exit N`), true
 *   `timedOut`/`timed_out` (`timed out`), true `cancelled`
 *   (`cancelled`), and `wallTimeMs`/`wall_time_ms`/`durationMs`/
 *   `duration_ms` as a compact duration. Timeout fields are
 *   intentionally hidden from the slot (§6).
 * - eval: wall duration above 200ms only (`formatDuration`).
 * - edit (batch): `failedIndex`/`failed_index` (`failed @N`,
 *   1-based).
 * - apply_patch / resolve / write: nonempty `failed` array
 *   (`failed N`).
 * Service-bookkeeping fields (applied counts, replacement
 *   counts, note counts, parse-error counts) are never facts:
 *   counts live in header meta only.
 * Every other tool, or unparseable/absent details: empty.
 */
internal fun detailsFactsOf(
    toolName: String,
    detailsJson: String,
    labels: DetailsFactsLabels = DetailsFactsLabels.Default,
    args: Map<String, JsonValue>? = null,
): List<String> = detailsFactsOf(toolName, parseToolJsonObject(detailsJson), labels, args)

/** Unified warnings projection from engine `details` (owner plan):
 *  numeric fields stay numeric logic here; textual notes/warnings/
 *  parseErrors become footer lines. Unknown tools -> empty. */
@Suppress("LongMethod", "CyclomaticComplexMethod")
internal fun buildToolWarnings(toolName: String, root: JsonValue.Obj?): ToolWarnings {
    if (root == null) return ToolWarnings()
    fun stringsOf(key: String): List<String> =
        (root.entries[key] as? JsonValue.Arr)?.items
            ?.mapNotNull { (it as? JsonValue.Str)?.value?.takeIf { s -> s.isNotBlank() } }
            .orEmpty()
    fun longOf(key: String): Long = root.longFieldOf(key) ?: 0L
    return when (toolName) {
        "read" -> {
            // Warnings raise the badge; informational notes stay in the
            // footer text beneath them.
            val warnings = stringsOf("warnings")
            val notes = stringsOf("notes")
            ToolWarnings(badgeCount = warnings.size, lines = warnings + notes)
        }
        "edit", "apply_patch", "write" -> {
            val perFile = (root.entries["perFileResults"] as? JsonValue.Arr)?.items.orEmpty()
            var total = 0
            val lines = ArrayList<String>()
            for (item in perFile) {
                val obj = item as? JsonValue.Obj ?: continue
                val w = (obj.entries["warnings"] as? JsonValue.Arr)?.items
                    ?.mapNotNull { (it as? JsonValue.Str)?.value?.takeIf { s -> s.isNotBlank() } }
                    .orEmpty()
                total += w.size
                lines += w
            }
            val rootWarnings = stringsOf("warnings")
            total += rootWarnings.size
            lines += rootWarnings
            ToolWarnings(badgeCount = total, lines = lines)
        }
        "glob" -> {
            val count = longOf("count")
            val limit = longOf("limit")
            // New engine details carry explicit flags: byte-elided
            // output (< limit visible lines) is truncated, and an
            // exact-fill at limit with limitReached=false is not.
            // Legacy journals without either flag keep count>=limit.
            val limitReachedFlag = root.boolFieldOf("limitReached")
            val truncatedFlag = root.boolFieldOf("truncated")
            val hasFlags = limitReachedFlag != null || truncatedFlag != null
            val truncated = if (hasFlags) {
                limitReachedFlag == true || truncatedFlag == true
            } else {
                limit > 0 && count >= limit
            }
            val warningLines = when {
                !truncated -> emptyList()
                limitReachedFlag == true -> listOf("limit reached ($count)")
                hasFlags -> listOf("output truncated")
                else -> listOf("limit reached ($count)")
            }
            ToolWarnings(
                isTruncated = truncated,
                lines = warningLines,
            )
        }
        "grep" -> {
            val skipped = longOf("skippedUnreadable") + longOf("oversizedFiles") + longOf("cappedFiles")
            val truncated = root.anyBoolFieldOf("limitReached", "outputTruncated")
            ToolWarnings(
                badgeCount = skipped.toInt().coerceAtLeast(0),
                lines = buildList {
                    if (longOf("skippedUnreadable") > 0) add("${longOf("skippedUnreadable")} skipped")
                    if (longOf("oversizedFiles") > 0) add("${longOf("oversizedFiles")} oversized")
                    if (longOf("cappedFiles") > 0) add("${longOf("cappedFiles")} capped")
                    if (truncated) add("truncated")
                },
                isTruncated = truncated,
            )
        }
        "ast_grep" -> {
            val parseErrors = longOf("parseErrorsTotal")
            val truncated = root.anyBoolFieldOf("limitReached")
            ToolWarnings(
                badgeCount = parseErrors.toInt().coerceAtLeast(0),
                lines = buildList {
                    if (parseErrors > 0) add("$parseErrors parse errors")
                    if (truncated) add("truncated")
                },
                isTruncated = truncated,
            )
        }
        "ast_edit" -> {
            val errors = stringsOf("parseErrors")
            ToolWarnings(badgeCount = errors.size, lines = errors)
        }
        else -> ToolWarnings()
    }
}

/** Root-taking overload for [detailsFactsOf] (parse-once). */
internal fun detailsFactsOf(
    toolName: String,
    root: JsonValue.Obj?,
    labels: DetailsFactsLabels = DetailsFactsLabels.Default,
    args: Map<String, JsonValue>? = null,
): List<String> {
    if (root == null) return emptyList()
    // Shared identity normalization (see [toolIdentity]): resolution
    // devices dispatch on their canonical write/apply_patch branch,
    // other names keep the last-segment normalization as before.
    val identity = toolIdentity(toolName, args)
    val name = if (identity.xdDevice != null) identity.canonicalName else identity.normalizedName
    val facts = ArrayList<String>()
    fun exitFact() {
        val code = root.longFieldOf("exitCode", "exit_code")
        if (code != null && code != 0L) facts += labels.exit(code)
    }
    fun timedOutFact() {
        if (root.boolFieldOf("timedOut", "timed_out") == true) facts += labels.timedOut
    }
    fun cancelledFact() {
        if (root.boolFieldOf("cancelled", "canceled") == true) facts += labels.cancelled
    }
    when (name) {
        "bash", "shell" -> {
            exitFact()
            timedOutFact()
            cancelledFact()
            val duration = root.longFieldOf("wallTimeMs", "wall_time_ms", "durationMs", "duration_ms")
            if (duration != null && duration > 0L) facts += formatDuration(duration)
        }
        "eval" -> {
            val duration = root.longFieldOf("wallTimeMs", "wall_time_ms", "durationMs", "duration_ms")
            if (duration != null && duration > EVAL_DURATION_FACT_MIN_MS) facts += formatDuration(duration)
        }
        "read" -> Unit
        "edit" -> {
            val failedIndex = root.longFieldOf("failedIndex", "failed_index")
            if (failedIndex != null) facts += labels.failedAt(failedIndex + 1)
        }
        "apply_patch", "resolve", "write" -> {
            // Flat engine shapes first, then the nested
            // xdev/sourceResultDetails resolve shapes (see
            // [xdDetailsArrayOf]): same counts either way.
            val failed = xdFailedCountOf(root)
            if (failed > 0) facts += labels.failedCount(failed.toLong())
        }
        "ast_edit" -> Unit
        else -> Unit
    }
    return facts
}

/** [argFacts] (from args) + [detailsFacts] (from details), exact
 *  duplicates dropped (first wins). A details timeout token
 *  supersedes the args timeout token: details carry the effective
 *  (clamped) value, args the requested one. */
internal fun mergeFacts(argFacts: List<String>, detailsFacts: List<String>): List<String> {
    if (detailsFacts.isEmpty()) return argFacts
    val detailsTimeout = detailsFacts.any { it.startsWith("⏱ ") }
    val merged = ArrayList<String>(argFacts.size + detailsFacts.size)
    for (fact in argFacts) {
        if (fact in detailsFacts) continue
        if (detailsTimeout && fact.startsWith("⏱ ")) continue
        if (fact !in merged) merged += fact
    }
    for (fact in detailsFacts) {
        if (fact !in merged) merged += fact
    }
    return merged
}

/** Arg keys already declared by the header line ([collapsedInput], full
 *  untruncated text), so the expanded block must not repeat them. */
internal fun headerDeclaredArgKeys(
    toolName: String,
    args: Map<String, JsonValue>?,
    collapsedInput: String,
): Set<String> {
    if (args.isNullOrEmpty() || collapsedInput.isBlank()) return emptySet()
    val pathKeys = setOf("path", "file_path", "file", "filename")
    return when (toolName) {
        "todo", "think" -> emptySet()
        "bash", "shell" -> setOf("command", "cmd")
        "web_search" -> setOf("query")
        "git" -> setOf("op")
        "eval" -> if ((args["language"] as? JsonValue.Str)?.value?.isNotBlank() == true) {
            setOf("language")
        } else {
            emptySet()
        }
        "ask" -> setOf("questions", "question")
        "edit", "apply_patch", "read", "write" -> pathKeys
        "ast_edit" -> {
            val hasPath = pathKeys.any { key ->
                (args[key] as? JsonValue.Str)?.value?.isNotBlank() == true
            }
            if (hasPath) pathKeys else pathKeys + setOf("pat", "pattern", "query")
        }
        "glob" -> setOf("pattern")
        "grep" -> setOf("pattern", "path")
        "ast_grep" -> setOf("pat", "pattern")
        else -> {
            val target = toolTargetSummary(toolName, args)
            if (target != null) {
                setOf("path", "file_path", "file", "filename", "pattern", "pat", "query", "url", "command")
                    .filter { key ->
                        (args[key] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() }
                            ?.let { target.contains(it) } == true
                    }
                    .toSet()
            } else {
                val firstKey = collapsedInput.substringBefore(": ").trim()
                val value = (args[firstKey] as? JsonValue.Str)?.value
                if (firstKey.isNotEmpty() && value != null && !value.contains('\n') && value.length <= 60 && collapsedInput == "$firstKey: $value") {
                    setOf(firstKey)
                } else {
                    emptySet()
                }
            }
        }
    }
}
