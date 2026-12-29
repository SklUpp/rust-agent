package dev.aragent.core.chatui

import androidx.compose.runtime.Immutable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/*
 * JSON core and tool-argument access helpers extracted from
 * ToolPresentation.kt (Wave 3 decomposition slice K3, scout
 * EffectiveMagpie): JsonValue, tool details/args parsing, diff line
 * types/stats, JsonValue.Obj field accessors, and the streamed-args
 * preview helpers. Pure functions; only [DiffLine]'s `@Immutable`
 * annotation comes from Compose.
 */

internal sealed interface JsonValue {
    data class Str(val value: String) : JsonValue
    data class Scalar(val value: String) : JsonValue
    data class Arr(val items: List<JsonValue>) : JsonValue
    data class Obj(val entries: Map<String, JsonValue>) : JsonValue
}

/**
 * Complete-JSON parse of a tool details/args object via
 * kotlinx.serialization. Malformed, truncated, or non-object input
 * yields null so callers keep their previous fallbacks; streamed
 * (unterminated) argument previews are handled separately by
 * [partialStringField], not here.
 */
internal fun parseToolJsonObject(source: String): JsonValue.Obj? {
    val element = runCatching { Json.parseToJsonElement(source) }.getOrNull() ?: return null
    return element.toToolJsonValue() as? JsonValue.Obj
}

private fun JsonElement.toToolJsonValue(): JsonValue = when (this) {
    is JsonObject -> JsonValue.Obj(
        entries.associate { (key, value) -> key to value.toToolJsonValue() },
    )
    is JsonArray -> JsonValue.Arr(map { it.toToolJsonValue() })
    is JsonPrimitive -> if (isString) JsonValue.Str(content) else JsonValue.Scalar(content)
}

internal enum class DiffKind { Added, Removed, Context }

@Immutable
internal data class DiffLine(val text: String, val kind: DiffKind, val number: String? = null)

/** Added/removed line counts of a diff, counted over the rendered lines
 *  (the engine `details` carries no counters; OMP counts the same way). */
internal data class DiffStats(val added: Int, val removed: Int)

internal fun diffStatsOf(lines: List<DiffLine>?): DiffStats =
    DiffStats(
        added = lines?.count { it.kind == DiffKind.Added } ?: 0,
        removed = lines?.count { it.kind == DiffKind.Removed } ?: 0,
    )

/** ASCII diff stats (`+12/-3`): only non-zero parts joined by `/`;
 *  empty when the diff adds and removes nothing. */
internal fun formatDiffStats(stats: DiffStats): String {
    if (stats.added <= 0 && stats.removed <= 0) return ""
    val parts = ArrayList<String>(2)
    if (stats.added > 0) parts += "+${stats.added}"
    if (stats.removed > 0) parts += "-${stats.removed}"
    return parts.joinToString("/")
}

/** Suffix name kept for callers/tests; the [formatDiffStats]
 *  form (no leading space, ASCII `-`). */
internal fun formatDiffStatsSuffix(stats: DiffStats): String = formatDiffStats(stats)

internal fun formatDiffStatsSuffix(lines: List<DiffLine>?): String =
    formatDiffStats(diffStatsOf(lines))

/** First present entry among [keys] (camel/snake aliases tried in
 *  order) — the single normalization point for details shapes. */
private fun JsonValue.Obj.fieldOf(vararg keys: String): JsonValue? =
    keys.firstNotNullOfOrNull { entries[it] }

internal fun JsonValue.Obj.stringFieldOf(vararg keys: String): String? =
    (fieldOf(*keys) as? JsonValue.Str)?.value

internal fun JsonValue.Obj.boolFieldOf(vararg keys: String): Boolean? = when (val value = fieldOf(*keys)) {
    is JsonValue.Scalar -> value.value.trim().lowercase().toBooleanStrictOrNull()
    is JsonValue.Str -> value.value.trim().lowercase().toBooleanStrictOrNull()
    else -> null
}

/** True when any present alias is true (first-present doesn't mask later true aliases). */
internal fun JsonValue.Obj.anyBoolFieldOf(vararg keys: String): Boolean =
    keys.any { boolFieldOf(it) == true }

internal fun JsonValue.Obj.longFieldOf(vararg keys: String): Long? = when (val value = fieldOf(*keys)) {
    is JsonValue.Scalar -> value.value.trim().toDoubleOrNull()?.toLong()
    is JsonValue.Str -> value.value.trim().toDoubleOrNull()?.toLong()
    else -> null
}

internal fun JsonValue.Obj.arrayFieldOf(vararg keys: String): List<JsonValue>? =
    (fieldOf(*keys) as? JsonValue.Arr)?.items

internal fun inlineValue(value: JsonValue, multiline: Boolean = false): String = when (value) {
    is JsonValue.Str -> if (multiline) value.value else value.value.replace('\n', ' ').take(60)
    is JsonValue.Scalar -> value.value
    is JsonValue.Arr -> value.items.joinToString(prefix = "[", postfix = "]", limit = 4) {
        inlineValue(it)
    }
    is JsonValue.Obj -> value.entries.entries.joinToString(prefix = "{", postfix = "}", limit = 3) {
            (key, inner) -> "$key=${inlineValue(inner)}"
    }
}

internal fun parseToolArgs(raw: String): Map<String, JsonValue>? {
    val trimmed = raw.trim()
    if (trimmed.isEmpty() || trimmed[0] != '{') return null
    val parsed = parseToolJsonObject(trimmed) ?: return null
    return parsed.entries
}

/** Verbatim string accessor: returns the first present string value, including empty strings. */
internal fun verbatimStringArg(args: Map<String, JsonValue>?, vararg keys: String): String? {
    if (args == null) return null
    for (key in keys) {
        val value = (args[key] as? JsonValue.Str)?.value
        if (value != null) return value
    }
    return null
}

/** Bound for the streamed-arguments preview shown on a running card
 *  (the VM already tail-caps the accumulated raw preview). */
private const val PARTIAL_ARGS_PREVIEW_MAX_CHARS = 4_000

/** Decoded string value of [key] from a *partial* JSON arguments text:
 *  an unterminated trailing string decodes up to end-of-input (an
 *  unfinished escape is dropped). Preview-only heuristic — complete
 *  args always go through [parseToolArgs]. Principle from OMP TS
 *  `partialJsonOf` / `rawTextInputFromPartialJson`
 *  (~/omp-work/.../modes/components/tool-execution.ts:130-149). */
internal fun partialStringField(raw: String, vararg keys: String): String? {
    for (key in keys) {
        val needle = "\"$key\""
        var searchFrom = 0
        while (true) {
            val at = raw.indexOf(needle, searchFrom)
            if (at < 0) break
            var i = at + needle.length
            while (i < raw.length && raw[i].isWhitespace()) i++
            if (i >= raw.length || raw[i] != ':') {
                searchFrom = at + needle.length
                continue
            }
            i++
            while (i < raw.length && raw[i].isWhitespace()) i++
            if (i >= raw.length || raw[i] != '"') {
                searchFrom = at + needle.length
                continue
            }
            i++
            val out = StringBuilder()
            var terminated = false
            while (i < raw.length) {
                val c = raw[i]
                when (c) {
                    '"' -> {
                        terminated = true
                        i++
                        break
                    }
                    '\\' -> {
                        if (i + 1 >= raw.length) {
                            i = raw.length
                            break
                        }
                        when (raw[i + 1]) {
                            '"' -> { out.append('"'); i += 2 }
                            '\\' -> { out.append('\\'); i += 2 }
                            '/' -> { out.append('/'); i += 2 }
                            'b' -> { out.append('\b'); i += 2 }
                            'f' -> { out.append('\u000C'); i += 2 }
                            'n' -> { out.append('\n'); i += 2 }
                            'r' -> { out.append('\r'); i += 2 }
                            't' -> { out.append('\t'); i += 2 }
                            'u' -> {
                                val hex = raw.substring(i + 2, minOf(i + 6, raw.length))
                                val code = hex.toIntOrNull(16)
                                if (code == null || hex.length < 4) {
                                    i = raw.length
                                    break
                                }
                                out.append(code.toChar())
                                i += 6
                            }
                            else -> { out.append(raw[i + 1]); i += 2 }
                        }
                    }
                    else -> { out.append(c); i++ }
                }
            }
            // Both a closed string and the streamed (unterminated) tail
            // are usable previews; an empty decode is not a hit.
            if (out.isNotEmpty() || terminated) return out.toString()
            searchFrom = at + needle.length
        }
    }
    return null
}

/** OMP TS `stripTrailingUnbalancedRemoval` (tool-execution.ts:48-69),
 *  adapted: drop a trailing run of removal/`@@` diff lines that has no
 *  later addition, so a half-streamed diff does not show removals whose
 *  replacement has not arrived yet. */
private fun stripTrailingUnbalancedRemoval(text: String): String {
    val lines = text.split("\n")
    var lastAddIdx = -1
    for (rev in lines.indices.reversed()) {
        if (lines[rev].startsWith("+")) {
            lastAddIdx = rev
            break
        }
    }
    var unbalanced = false
    for (idx in lastAddIdx + 1 until lines.size) {
        val line = lines[idx]
        if (line.startsWith("-") || line.startsWith("@@")) {
            unbalanced = true
            break
        }
    }
    if (!unbalanced) return text
    if (lastAddIdx < 0) return ""
    return lines.subList(0, lastAddIdx + 1).joinToString("\n")
}

/** Growing preview text for a running edit/write whose complete args
 *  have not landed yet (engine `tool.arguments_delta` tail in
 *  [ToolRun.argsPreview]): the decoded `content`/`newText` prefix when
 *  extractable, else the bounded raw tail. Null when authoritative
 *  args exist or the tool is not edit/write. */
internal fun partialArgsPreviewText(tool: ToolRun): String? {
    if (!tool.running || tool.args.isNotBlank()) return null
    val toolName = tool.name.lowercase()
    if (toolName != "edit" && toolName != "write") return null
    val raw = tool.argsPreview
    if (raw.isBlank()) return null
    val keys = if (toolName == "write") {
        listOf("content")
    } else {
        listOf("newText", "new_string", "new_text", "new", "newStr")
    }
    val decoded = keys.firstNotNullOfOrNull { partialStringField(raw, it) }
    val full = decoded ?: raw
    val bounded = if (full.length <= PARTIAL_ARGS_PREVIEW_MAX_CHARS) {
        full
    } else {
        val tail = full.takeLast(PARTIAL_ARGS_PREVIEW_MAX_CHARS)
        if (tail.isNotEmpty() && tail[0].code in 0xDC00..0xDFFF) tail.substring(1) else tail
    }
    if (decoded == null) return bounded
    // Only diff-shaped text gets the unbalanced-removal strip.
    val diffShaped = bounded.lineSequence().filter { it.isNotEmpty() }
        .all { it[0] == '+' || it[0] == '-' || it[0] == ' ' || it.startsWith("@@") }
    return if (diffShaped) stripTrailingUnbalancedRemoval(bounded) else bounded
}
