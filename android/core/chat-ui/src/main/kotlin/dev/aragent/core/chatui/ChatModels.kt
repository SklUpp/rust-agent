package dev.aragent.core.chatui

import androidx.compose.runtime.Immutable
@Immutable
data class ChatMessage(
    val id: String,
    val role: String,
    val text: String,
    val thinking: String = "",
    val streaming: Boolean = false,
    val customType: String? = null,
    val tokensIn: Long? = null,
    val tokensOut: Long? = null,
    val cacheRead: Long? = null,
    val durationMs: Long? = null,
    val generationMs: Long? = null,
    val tokensPerSecond: Double? = null,
    val ttftMs: Long? = null,
    val cost: Double? = null,
    val premiumRequests: Long? = null,
    val stopReason: String? = null,
    val errorMessage: String? = null,
    val createdAt: Long? = null,
    val seq: Long? = null,
    val turnId: String = "",
    /** Model that produced this message (assistant only); null on legacy rows without event model. */
    val model: String? = null,
    val attachments: List<ChatAttachment> = emptyList(),
    /** Engine step ordinal inside the turn (1-based model request;
     *  0 = legacy row without a step ordinal). */
    val stepIndex: Int = 0,
)

/** One prompt attachment on a user bubble (`kind`: "image" renders a
 *  thumbnail, "file" a name chip). Wire/journal bounds live in the VM
 *  and the engine (`MAX_ATTACHMENTS`, 2 MiB decoded per file). */
@Immutable
data class ChatAttachment(
    val kind: String,
    val mime: String,
    val name: String = "",
    val dataBase64: String = "",
    /** Host staging reference for large attachments; empty when inline. */
    val stagedPath: String = "",
)

/** Actions exposed by the contextual message action bar and tool menu. */
data class MessageMenuActions(
    /** Copies the plain-text clipboard payload (assistant Markdown flattened). */
    val onCopy: (String) -> Unit,
    val onFork: (ChatMessage) -> Unit,
    val onQuote: ((ChatMessage) -> Unit)? = null,
    /** Destructive in-place rewind (user messages only); null hides it. */
    val onRewind: ((ChatMessage) -> Unit)? = null,
)

@Immutable
data class ToolRun(
    val id: String,
    val name: String,
    val args: String,
    val argsSummary: String = "",
    val output: String = "",
    val running: Boolean = true,
    val isError: Boolean = false,
    val truncated: Boolean = false,
    val createdAt: Long? = null,
    /** Wall-clock start (`tool.started` ts, or call-site ts on replay). */
    val startedAt: Long? = null,
    /** Wall-clock finish (`tool.result` ts); null while running. */
    val finishedAt: Long? = null,
    val editContextBefore: String = "",
    val editContextAfter: String = "",
    val detailsJson: String = "",
    val errorCode: String = "",
    /** Live output accumulated from engine `tool.update` delta chunks
     *  while [running]; cleared when the final [output] lands (the
     *  durable tool result stays authoritative). Empty for tools or
     *  ports that never stream. */
    val partialOutput: String = "",
    /** Raw streamed arguments tail accumulated from engine
     *  `tool.arguments_delta` chunks while the model is still emitting
     *  the call (before `assistant.message`/`tool.started`). Ephemeral
     *  preview only: empty once authoritative [args] land, and cleared
     *  on `tool.result`. Bounded by the VM (tail-capped). */
    val argsPreview: String = "",
    /** Engine-measured duration (`duration_ms` on the wire); null when
     *  the engine did not report one for this call. Authoritative over
     *  the [startedAt]/[finishedAt] span when present. */
    val durationMs: Long? = null,
    /** Turn that produced this call; empty on live rows whose wire
     *  event carries no turn id. */
    val turnId: String = "",
    /** Engine step ordinal inside the turn (1-based model request;
     *  0 = legacy row without a step ordinal). */
    val stepIndex: Int = 0,
)

/** Upstream-declared cost rates for one token class, as sent (units are
 *  the upstream's). A field is null when the upstream did not declare it. */
@Immutable
data class ChatModelCost(
    val input: Double? = null,
    val output: Double? = null,
    val cacheRead: Double? = null,
    val cacheWrite: Double? = null,
)

@Immutable
data class ChatModelOption(
    val provider: String,
    val modelId: String,
    val displayName: String = "",
    /** Upstream-declared reasoning capability; null when undeclared. */
    val reasoning: Boolean? = null,
    /** Upstream-declared thinking effort levels; empty when undeclared. */
    val thinkingLevels: List<String> = emptyList(),
    /** Upstream input modalities ("text", "image", ...); empty when undeclared. */
    val inputModalities: List<String> = emptyList(),
    val contextWindow: Long? = null,
    val maxOutputTokens: Long? = null,
    val cost: ChatModelCost? = null,
) {
    val label: String
        get() = listOf(provider, modelId)
            .filter { it.isNotBlank() }
            .joinToString("/")

    val headline: String
        get() = displayName.ifBlank { modelId }

    // Tri-state: undeclared modalities (empty) permit vision;
    // explicit non-empty lists gate on containing "image".
    val supportsVision: Boolean
        get() = inputModalities.isEmpty() ||
            inputModalities.any { it.equals("image", ignoreCase = true) }
}

/** One slash-menu entry offered by the composer (name without `/`). */
data class ChatSlashCommand(
    val name: String,
    val description: String = "",
)

/** Fallback ladder for reasoning-capable models without declared levels. */
val DEFAULT_THINKING_LEVELS: List<String> = listOf("none", "low", "medium", "high")

/**
 * Selector levels for this model: hidden (empty) when reasoning is
 * explicitly unsupported; declared levels win; reasoning-capable
 * models without declared levels fall back to [DEFAULT_THINKING_LEVELS];
 * undeclared reasoning stays hidden (no evidence either way).
 */
fun ChatModelOption.effectiveThinkingLevels(): List<String> = when {
    reasoning == false -> emptyList()
    thinkingLevels.isNotEmpty() -> thinkingLevels
    reasoning == true -> DEFAULT_THINKING_LEVELS
    else -> emptyList()
}

/** Maximum length of a custom thinking level (mirrors the engine
 *  `turn.prompt` validation bound). */
const val MAX_CUSTOM_THINKING_LEVEL_CHARS = 64

/**
 * Normalizes a free-form thinking level: trimmed, or null when
 * blank, longer than [MAX_CUSTOM_THINKING_LEVEL_CHARS], or
 * containing control characters (the engine rejects all three).
 */
fun normalizeCustomThinkingLevel(level: String?): String? {
    val value = level?.trim()?.takeIf { it.isNotEmpty() }
    val valid = value != null &&
        value.length <= MAX_CUSTOM_THINKING_LEVEL_CHARS &&
        value.none { it.isISOControl() }
    return if (valid) value else null
}

/**
 * Single current-level resolution shared by status bar, model
 * picker and ViewModel: a valid declared selection wins, then a
 * valid custom level (kept only while declared or while the model
 * declares no ladder), then the ladder's first entry. Invalid
 * custom values never surface.
 */
fun resolveCurrentThinkingLevel(
    thinkingLevel: String?,
    customThinkingLevel: String?,
    levels: List<String>,
): String? {
    val selected = thinkingLevel?.trim()?.takeIf { it.isNotEmpty() }
    val custom = normalizeCustomThinkingLevel(customThinkingLevel)
    return when {
        selected != null && selected in levels -> selected
        custom != null && (custom in levels || levels.isEmpty()) -> custom
        else -> levels.firstOrNull()
    }
}

private val LOCALIZED_THINKING_LEVEL_KEYS: Set<String> =
    setOf("none", "minimal", "low", "medium", "high", "xhigh")

/**
 * Status-bar thinking selector options: hidden entirely when the model
 * declares `reasoning == false`; otherwise the declared/default ladder
 * plus a normalized custom value, deduped.
 */
fun chatThinkingMenuLevels(
    modelReasoning: Boolean?,
    declaredLevels: List<String>,
    customThinkingLevel: String?,
): List<String> {
    if (modelReasoning == false) return emptyList()
    val custom = normalizeCustomThinkingLevel(customThinkingLevel)
    return (declaredLevels + listOfNotNull(custom)).distinct()
}

/** Canonical localization key for a known thinking level; null for a
 *  free-form/custom value (rendered verbatim). */
internal fun thinkingLevelLabelKey(level: String): String? =
    level.trim().lowercase().takeIf { it in LOCALIZED_THINKING_LEVEL_KEYS }

/** Canonical localization key for a known permission mode; null for an
 *  unknown wire value (rendered verbatim). */
internal fun permissionModeLabelKey(mode: String): String? =
    mode.trim().lowercase().takeIf { it in CHAT_PERMISSION_MODES }

/** Tonal family for the permission pill background, mapped from the
 *  wire mode by [permissionModeTone] so the color choice stays
 *  unit-testable without a composition. */
internal enum class PermissionModeTone { Danger, Warning, Primary, Neutral }

/** Menu active-item check: thinking levels compare verbatim; permission
 *  modes (wire values) compare case-insensitively. */
internal fun isDropdownOptionActive(
    option: String,
    current: String?,
    ignoreCase: Boolean = false,
): Boolean {
    if (current == null) return false
    return if (ignoreCase) {
        option.trim().equals(current.trim(), ignoreCase = true)
    } else {
        option == current
    }
}

/** Policy/persona refusal: the engine emits `ErrorCode::Denied`,
 *  decoded from the wire as `"Denied"` (ProtocolDtos enum `.name`).
 *  Deliberately NOT a benign skip — benign skips suppress ask bodies,
 *  which would hide the refusal reason. Digest failure math excludes
 *  Denied from failed counters and the errorsFixed ledger; the card
 *  renders it as its own monochrome status with the reason intact. */
fun ToolRun.isDenied(): Boolean =
    isError && errorCode.equals("denied", ignoreCase = true)

/** Logic-only benign-skip signal (digest failure counts, ask-body
 *  suppression): presentation treats benign-skip errors as failures
 *  (red border, error body). Policy denials are handled separately via
 *  [isDenied]. */
fun ToolRun.isBenignSkip(): Boolean {
    if (!isError) return false
    when (errorCode.lowercase()) {
        "cancelled", "canceled", "aborted", "interrupted" -> return true
        "denied", "commandfailed", "command_failed", "timeout", "invalidrequest",
        "invalid_request", "notfound", "not_found", "panic" -> return false
    }
    if (errorCode.isNotBlank()) return false
    val text = "$output $args".lowercase()
    val interruption = "interrupt" in text || "aborted" in text || "cancelled" in text ||
        "canceled" in text || "skipped" in text || "steering" in text
    val hardFailure = "failed" in text || "panic" in text || "exception" in text ||
        "denied" in text || "not found" in text
    return interruption && !hardFailure
}

/** Roman numeral for todo phase headers (OMP todo widget: `IX. Name | n/m`). */
fun romanPhaseLabel(index: Int): String {
    if (index <= 0) return index.toString()
    val table = listOf(
        1000 to "M", 900 to "CM", 500 to "D", 400 to "CD", 100 to "C",
        90 to "XC", 50 to "L", 40 to "XL", 10 to "X", 9 to "IX", 5 to "V", 4 to "IV", 1 to "I",
    )
    var remaining = index
    val result = StringBuilder()
    for ((amount, symbol) in table) {
        while (remaining >= amount) {
            result.append(symbol)
            remaining -= amount
        }
    }
    return result.toString()
}

sealed interface ChatTimelineItem {
    val key: String

    @Immutable
    data class Message(val message: ChatMessage) : ChatTimelineItem {
        override val key: String get() = message.id
    }

    @Immutable
    data class Tool(val tool: ToolRun) : ChatTimelineItem {
        override val key: String get() = "tool-${tool.id}"
    }

    @Immutable
    data class BashResult(
        val id: String,
        val command: String,
        val output: String = "",
        val running: Boolean = true,
        val exitCode: Int? = null,
        val isError: Boolean = false,
        /** `!!cmd` output stays out of the model context. */
        val excludedFromContext: Boolean = false,
    ) : ChatTimelineItem {
        override val key: String get() = "bash-$id"
    }
}

/** One turn of the chat feed: the user prompt, its ordered model-request
 *  steps, and the settled turn summary (null while the turn is active or
 *  has no summary). Feed rows emit one footer per step; turn boundaries
 *  still follow per-user-message segmentation. */
@Immutable
data class Turn(
    val turnId: String,
    val userMessage: ChatMessage? = null,
    val steps: List<Step> = emptyList(),
    val summary: ChatTurnSummary? = null,
)

/** One model request inside a [Turn]: [index] is the engine
 *  `step_index` (1-based; 0 = legacy/unknown) and [items] are the
 *  timeline entries belonging to it. [key] = `turnId#stepIndex`. */
@Immutable
data class Step(
    val index: Int,
    val items: List<ChatTimelineItem> = emptyList(),
    val turnId: String = "",
) {
    val key: String get() = "$turnId#$index"
}
