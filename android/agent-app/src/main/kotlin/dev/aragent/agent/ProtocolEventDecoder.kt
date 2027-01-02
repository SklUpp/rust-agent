package dev.aragent.agent

import dev.aragent.core.diagnostics.DiagLog
import dev.aragent.core.json.longOrNull
import dev.aragent.core.json.objectOrNull
import dev.aragent.core.json.stringOrNull
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject

/**
 * Live-event decoding boundary extracted from the ViewModel. Every
 * non-overflow live event decodes through the generated `AgentEvent`
 * DTOs from `ProtocolDtos`; a frame that fails DTO decoding is
 * dropped, never reconstructed from flat fields. This unit owns:
 * generated-event decoding, durable-seq classification, the
 * delta/session/durable-seq fences, assistant-message
 * session-stats folding, RPC response error decoding, and the batch
 * dispatch loop that coalesces assistant deltas and guards stale
 * rewind batches before handing each typed event to the state's
 * handler.
 */
internal val DURABLE_EVENT_TYPE_MARKERS = listOf(
    "\"assistant.message\"",
    "\"tool.result\"",
    "\"turn.finished\"",
    "\"user.message\"",
    "\"session.compacted\"",
)

/** Cheap raw-payload sniff: does this drained frame mention a durable kind? */
internal fun looksDurablePayload(raw: String): Boolean =
    DURABLE_EVENT_TYPE_MARKERS.any { raw.contains(it) }

/** Pure assistant-delta fence: a delta is accepted only for the
 *  active session while its turn is running and started. Extracted
 *  from `canAcceptAssistantDelta` so the acceptance classes are
 *  unit-testable without a ViewModel. */
internal fun deltaFenceAccepts(
    eventSessionId: String?,
    activeSessionId: String?,
    running: Boolean,
    activeTurnStarted: Boolean,
): Boolean =
    activeSessionId != null &&
        running &&
        activeTurnStarted &&
        eventSessionId == activeSessionId

/** Pure session/suppression guard for non-delta live events:
 *  ignored when suppressed, or when the event names a session other
 *  than the active one. Session-less events are applyable to the
 *  active session (not ignored) unless suppressed. */
internal fun eventSessionIgnored(
    eventSessionId: String?,
    activeSessionId: String?,
    suppressed: Boolean,
): Boolean =
    suppressed || (eventSessionId != null && eventSessionId != activeSessionId)

/** Pure duplicate-seq check for durable live events: a seq at or
 *  below the replay watermark was already applied; a missing seq is
 *  never ignored by the watermark. */
internal fun durableSeqIgnored(seq: Long?, lastReplayedSeq: Long): Boolean =
    seq != null && seq <= lastReplayedSeq

/** Pure gap check: true when [seq] jumps past the
 *  contiguous next value after [lastReplayedSeq]. */
internal fun durableSeqGap(seq: Long?, lastReplayedSeq: Long): Boolean =
    seq != null && lastReplayedSeq >= 0 && seq > lastReplayedSeq + 1

/** Pure fence: ephemeral events drained after a snapshot
 *  whose watermark already passed their turn must not replay. The
 *  caller drops ephemerals while a snapshot open is in flight
 *  (`sessionBusy` window); durable kinds still flow via watermark. */
internal fun ephemeralAfterSnapshotOpen(sessionBusy: Boolean): Boolean = sessionBusy

/** Session that owns [this] event; null for the bridge's session-less
 *  ephemeral `bridge.overflow` marker. */
@Suppress("CyclomaticComplexMethod")
internal fun AgentEvent.sessionIdOrNull(): String? = when (this) {
    is AgentEvent.TurnStarted -> sessionId
    is AgentEvent.AssistantDelta -> sessionId
    is AgentEvent.AssistantReasoningDelta -> sessionId
    is AgentEvent.AssistantMessage -> sessionId
    is AgentEvent.UserMessage -> sessionId
    is AgentEvent.ToolStarted -> sessionId
    is AgentEvent.ToolUpdate -> sessionId
    is AgentEvent.ToolArgumentsDelta -> sessionId
    is AgentEvent.ToolResult -> sessionId
    is AgentEvent.ApprovalRequested -> sessionId
    is AgentEvent.AskRequested -> sessionId
    is AgentEvent.TurnFinished -> sessionId
    is AgentEvent.SessionRenamed -> sessionId
    is AgentEvent.SessionRewound -> sessionId
    is AgentEvent.ContextCompacted -> sessionId
    is AgentEvent.ContextMasked -> sessionId
    is AgentEvent.TtsrInjection -> sessionId
    is AgentEvent.RetryWait -> sessionId
    is AgentEvent.BridgeOverflow -> null
}

/** Durable journal seq carried by exactly the five watermarked live kinds;
 *  null for ephemeral events (including session.renamed and
 *  ttsr_injection, whose seqs are not replay watermark sources). */
internal fun AgentEvent.durableSeqOrNull(): Long? = when (this) {
    is AgentEvent.AssistantMessage -> seq
    is AgentEvent.UserMessage -> seq
    is AgentEvent.ToolResult -> seq
    is AgentEvent.TurnFinished -> seq
    is AgentEvent.ContextCompacted -> seq
    // Journaled but not a replay-watermark source (like ttsr_injection):
    // its seq must not advance the durable cursor or flag a gap.
    is AgentEvent.ContextMasked -> null
    else -> null
}

/** True for the bridge's ephemeral overflow marker (no seq/session): its
 *  dropped events are unrecoverable from the channel, so the caller resyncs
 *  the session instead of rendering or watermarking the marker. */
internal fun isBridgeOverflowEvent(event: JsonObject): Boolean = event.stringOrNull("type") == "bridge.overflow"

/** Raw-`type` twin of `durableSeqOrNull != null || isBridgeOverflowEvent`:
 *  the five watermarked wire kinds plus the overflow marker. Equivalent
 *  for fence filtering (a kind whose DTO fails to decode has no seq to
 *  watermark and is dropped by the decoder anyway); lets callers fence
 *  a batch without a throwaway decode. */
internal fun isDurableOrOverflowRaw(event: JsonObject): Boolean {
    val type = event.stringOrNull("type") ?: return false
    return type == "bridge.overflow" || type in DURABLE_WIRE_TYPES
}

/** Wire `type` strings of the five durable watermark kinds. */
internal val DURABLE_WIRE_TYPES: Set<String> = setOf(
    "assistant.message",
    "tool.result",
    "turn.finished",
    "user.message",
    "session.compacted",
)

/** [events] minus any bridge overflow markers, paired with whether any were
 *  present. Returns the input list unchanged when the batch is marker-free. */
internal fun stripBridgeOverflowMarkers(events: List<JsonObject>): Pair<List<JsonObject>, Boolean> {
    if (events.none(::isBridgeOverflowEvent)) return events to false
    return events.filterNot(::isBridgeOverflowEvent) to true
}

/** True when any marker in [events] reports dropped durable/control
 *  events (`durable_dropped > 0`): the bridge delivers such a
 *  marker at the head of the batch, and the caller must resync the
 *  authoritative snapshot immediately instead of applying the stale
 *  backlog behind it. Markers without the field (older engine) and
 *  ordinary-only bursts read false. */
internal fun hasDurableBridgeOverflow(events: List<JsonObject>): Boolean = events.any { event ->
    isBridgeOverflowEvent(event) && (event.longOrNull("durable_dropped") ?: 0L) > 0L
}

/** True only when the session.status result explicitly reports both
 *  `active` and `matched` true: the probed session is the engine's
 *  active session and its actor answered. A missing/undecodable
 *  result (older engine without the signal, string-typed booleans)
 *  is inconclusive and never confirms staleness — decoding enforces
 *  the strictness the former JsonObject helpers checked by hand. */
internal fun sessionStatusActiveMatch(result: SessionStatusResult?): Boolean =
    result?.active == true && result?.matched == true

/** Stale-running confirmation from a session.status result: an
 *  active, matched actor reporting `running=false`. A plain
 *  `running=false` without the active/match signal (mismatched or
 *  no active session, unanswered actor, older engine) is
 *  inconclusive, never stale. */
internal fun sessionStatusConfirmsStale(result: SessionStatusResult?): Boolean =
    sessionStatusActiveMatch(result) && result?.running == false

/** Overflow stale-running probe gate: both quiet windows must have
 *  elapsed — no accepted live event and no overflow probe/marker
 *  within [quietMs]. A marker receipt stamps [lastProbeMs] (see the
 *  poll loop), so repeated markers keep deferring the probe by a
 *  full window instead of probing on every poll, without the
 *  marker itself counting as accepted-event liveness. */
internal fun overflowProbeEligible(
    nowMs: Long,
    lastLiveEventMs: Long,
    lastProbeMs: Long,
    quietMs: Long,
): Boolean =
    nowMs - lastLiveEventMs >= quietMs && nowMs - lastProbeMs >= quietMs

/** Engine percent when present, else recomputed from used/window
 *  with the engine's integer math; null when no window is known. */
internal fun resolvedContextPercent(percent: Int?, usedTokens: Long?, window: Long?): Int? =
    if (percent != null || usedTokens == null || window == null || window <= 0L) {
        percent
    } else {
        ((usedTokens * 100L) / window).coerceIn(0L, 100L).toInt()
    }

/** Decoded `context` object: authoritative percent/used tokens plus the
 *  engine-reported window and the optional estimated breakdown (null
 *  on older payloads). The window is carried verbatim — never derived
 *  from the truncated percent — so end-of-turn refresh divides by the
 *  exact window the engine reported. */
internal data class ContextStateUpdate(
    val percent: Int?,
    val usedTokens: Long,
    val window: Long? = null,
    val breakdown: ContextBreakdown? = null,
)

/** DTO form of the live `context` object: null when the event carries
 *  no context object at all. */
internal fun contextUpdate(context: ContextUsage?): ContextStateUpdate? {
    context ?: return null
    val percent = resolvedContextPercent(context.percent, context.usedTokens, context.window)
    return ContextStateUpdate(
        percent = percent,
        usedTokens = context.usedTokens,
        window = context.window,
        breakdown = context.breakdown,
    )
}

internal data class AssistantUsage(
    val inputTokens: Long? = null,
    val outputTokens: Long? = null,
    val cacheReadTokens: Long? = null,
    val reasoningTokens: Long? = null,
    val ttftMs: Long? = null,
    val durationMs: Long? = null,
    val generationMs: Long? = null,
    val cost: Double? = null,
    val premiumRequests: Long? = null,
)


/** Lenient live-event decode: live frames carry fields beyond the
 *  generated DTOs, so unknown keys must not fail the decode. Returns
 *  null on mismatch; callers drop the event — flat fields are never
 *  used to reconstruct a generated variant. `bridge.overflow` is a
 *  generated session-less `AgentEvent.BridgeOverflow` variant, but the
 *  poll loop still strips it before this decoder. */
private val liveEventJson = Json { ignoreUnknownKeys = true }

internal fun decodeAgentEvent(event: JsonObject): AgentEvent? =
    runCatching { liveEventJson.decodeFromJsonElement<AgentEvent>(event) }
        .onFailure { error ->
            DiagLog.w(
                "decoder",
                "decode_agent_event_failed",
                "agent event decode failed",
                mapOf(
                    "err" to error.javaClass.simpleName,
                    "type" to (event.stringOrNull("type") ?: ""),
                ),
                error,
            )
        }
        .getOrNull()

internal fun ModelUsage.toAssistantUsage(): AssistantUsage = AssistantUsage(
    inputTokens = inputTokens,
    outputTokens = outputTokens,
    cacheReadTokens = cacheReadTokens,
    reasoningTokens = reasoningTokens,
    ttftMs = ttftMs,
    durationMs = durationMs,
    generationMs = generationMs,
    cost = cost,
    premiumRequests = premiumRequests,
)

/** `totalTokens` contribution of one request, mirroring the engine
 *  SessionStats definition (input + output + cache-read; cache writes
 *  are folded into input upstream, and reasoning is a subset of output
 *  and never added separately). Null when the usage carries no token
 *  fields at all. */
internal fun usageTotalTokens(usage: AssistantUsage): Long? {
    val parts = listOfNotNull(
        usage.inputTokens,
        usage.outputTokens,
        usage.cacheReadTokens,
    )
    return if (parts.isEmpty()) null else parts.sum()
}

internal fun addOptionalTokens(current: Long?, delta: Long?): Long? =
    if (delta == null) current else (current ?: 0L) + delta

/** Folds one live `assistant.message` into the session counters:
 *  message/tool-call counts always increment; token, cost,
 *  premium-request, and duration totals accumulate only the
 *  fields the event reported (absent fields leave totals — null
 *  on a fresh session — untouched instead of forcing zero). */
internal fun accumulateAssistantStats(
    stats: UiSessionStats,
    usage: AssistantUsage?,
    toolCallCount: Int,
): UiSessionStats {
    var next = stats.copy(
        assistantMessages = stats.assistantMessages + 1,
        toolCalls = stats.toolCalls + toolCallCount,
    )
    if (usage != null) {
        next = next.copy(
            tokensIn = addOptionalTokens(next.tokensIn, usage.inputTokens),
            tokensOut = addOptionalTokens(next.tokensOut, usage.outputTokens),
            // Cache read describes the latest request only; never sum it
            // across UI events.
            cacheReadTokens = usage.cacheReadTokens ?: next.cacheReadTokens,
            lastRequestTokensIn = usage.inputTokens ?: next.lastRequestTokensIn,
            reasoningTokens = addOptionalTokens(next.reasoningTokens, usage.reasoningTokens),
            totalTokens = addOptionalTokens(next.totalTokens, usageTotalTokens(usage)),
            cost = if (usage.cost != null) (next.cost ?: 0.0) + usage.cost else next.cost,
            premiumRequests = addOptionalTokens(next.premiumRequests, usage.premiumRequests),
            durationMs = addOptionalTokens(next.durationMs, usage.durationMs),
        )
    }
    return next
}

/** One decoded tool call from an `assistant.message` payload. */
internal data class ToolCallInfo(
    val name: String,
    val args: String,
)


/** Sentinel the engine's snapshot parcel-budget elision substitutes
 *  for an attachment payload (`ELIDED_ATTACHMENT_DATA` in
 *  `domain.rs`): the `blob:` prefix is never valid base64, and the
 *  parser maps it to empty data while keeping the attachment shell,
 *  so thumbnails render their placeholder instead of attempting a
 *  bogus decode. Empty/missing data still skips the entry entirely. */
internal const val ELIDED_ATTACHMENT_DATA = "blob:elided"

/** Typed `result` decode: null when absent or malformed, so callers
 *  keep their old missing-result fallback behavior. A malformed or
 *  partially-signalled result (string-typed booleans, missing
 *  required fields) fails decoding instead of being half-trusted. */
internal inline fun <reified T> JsonObject.resultOrNull(): T? =
    objectOrNull("result")?.let { result ->
        runCatching { Json.decodeFromJsonElement<T>(result) }
            .onFailure { error ->
                DiagLog.w(
                    "decoder",
                    "decode_result_failed",
                    "response result decode failed",
                    mapOf("err" to error.javaClass.simpleName),
                    error,
                )
            }
            .getOrNull()
    }

internal fun responseError(response: JsonObject, quiet: Boolean = false): String {
    val error = response.objectOrNull("error")
    val result = if (error == null) {
        "request failed"
    } else {
        val code = error.stringOrNull("code")
        val message = error.stringOrNull("message")
        listOfNotNull(code, message).joinToString(": ").ifBlank { "request failed" }
    }
    if (quiet) {
        DiagLog.d("decoder", "request_failed", "request failed: $result")
    } else {
        DiagLog.e("decoder", "request_failed", "request failed: $result")
    }
    return result
}

internal fun responseErrorCode(response: JsonObject): String? =
    response.objectOrNull("error")?.stringOrNull("code")

/** Builds the synthetic error response [sendRequest] falls back to on
 *  an unparseable runtime reply (kept here so the ViewModel's request
 *  helper stays a thin transport call). */
internal fun invalidRuntimeResponse(): JsonObject = buildJsonObject {
    put("ok", false)
    putJsonObject("error") {
        put("code", "Internal")
        put("message", "invalid runtime response")
    }
}

/**
 * Batch dispatch boundary for live events. Owns the ordering rules
 * the poll loop relies on — consecutive assistant deltas and
 * consecutive reasoning deltas each coalesce into one append per
 * run (reasoning flushes pending text first, text flushes pending
 * reasoning first), and stale (pre-rewind-epoch) batches are
 * dropped wholesale — and delegates each accepted event to the
 * host's state handler. Returns true when at least one event was
 * accepted for the active session (fence-passing delta, or a
 * handler apply that was not ignored); the poll loop uses this —
 * never raw batch observation — as liveness for the stale-running
 * quiet window.
 */
internal class ProtocolEventDecoder(
    private val canAcceptDelta: (String) -> Boolean,
    private val appendDelta: (String) -> Unit,
    private val appendReasoning: (String) -> Unit,
    private val isStaleBatch: (batchEpoch: Long, eventSessionId: String?) -> Boolean,
    private val applyEvent: (AgentEvent) -> Boolean,
    /** Called for an `ask.requested` frame that fails strict DTO decode
     *  with an extractable request id, after the stale-batch check. The
     *  host applies its session/suppression guard and cancels the engine
     *  ask so it does not wait forever without a renderable card. */
    private val onMalformedAsk: (requestId: String, sessionId: String?) -> Unit = { _, _ -> },
) {
    /** Metadata-aware append callbacks (turn id + 1-based step ordinal).
     *  When null, the legacy text-only callbacks are used. Set by the host
     *  after construction so the constructor keeps its stable shape. */
    var appendDeltaMeta: ((String, String, Int) -> Unit)? = null
    var appendReasoningMeta: ((String, String, Int) -> Unit)? = null
    fun applyEvents(events: List<JsonObject>, batchEpoch: Long): Boolean {
        if (events.isEmpty()) return false
        val applier = BatchApplier(batchEpoch)
        for (raw in events) applier.accept(raw)
        return applier.finish()
    }

    /** One drained batch: consecutive deltas of one kind (and
     *  consecutive `tool.update` chunks for one call) coalesce into a
     *  single append per run; switching kinds flushes the pending run
     *  first, preserving append order. */
    private inner class BatchApplier(private val batchEpoch: Long) {
        private var acceptedAny = false
        private val deltaBuffer = StringBuilder()
        private var deltaTurnId = ""
        private var deltaStepIndex = 0
        private val reasoningBuffer = StringBuilder()
        private var reasoningTurnId = ""
        private var reasoningStepIndex = 0
        private val toolUpdates = ToolUpdateCoalescer { event ->
            val accepted = applyEvent(event)
            if (accepted) acceptedAny = true
            accepted
        }

        fun accept(raw: JsonObject) {
            val event = decodeAgentEvent(raw)
            if (event == null) {
                acceptMalformed(raw)
                return
            }
            dispatch(event)
        }

        fun finish(): Boolean {
            flushAllStreaming()
            return acceptedAny
        }

        private fun acceptMalformed(raw: JsonObject) {
            // A malformed/unknown frame never applies; if it claimed to
            // be a delta, flush pending runs like any other non-delta
            // boundary so ordering stays conservative.
            val rawType = raw.stringOrNull("type")
            if (rawType == "ask.requested") {
                val sessionId = raw.stringOrNull("session_id")
                val requestId = raw.stringOrNull("request_id")?.takeIf { it.isNotBlank() }
                if (requestId != null && !isStaleBatch(batchEpoch, sessionId)) {
                    onMalformedAsk(requestId, sessionId)
                }
            }
            if (rawType == "assistant.delta" ||
                rawType == "assistant.reasoning_delta" ||
                rawType == "tool.update"
            ) {
                flushAllStreaming()
            }
        }

        private fun dispatch(event: AgentEvent) {
            when (event) {
                is AgentEvent.AssistantDelta -> acceptDelta(event)
                is AgentEvent.AssistantReasoningDelta -> acceptReasoning(event)
                is AgentEvent.ToolUpdate -> {
                    flushDeltas()
                    flushReasoning()
                    if (!staleBatch(event)) toolUpdates.append(event)
                }
                else -> {
                    flushAllStreaming()
                    if (staleBatch(event)) return
                    if (applyEvent(event)) acceptedAny = true
                }
            }
        }

        private fun acceptDelta(event: AgentEvent.AssistantDelta) {
            toolUpdates.flush()
            if (!canAcceptDelta(event.sessionId)) {
                flushDeltas()
                flushReasoning()
                return
            }
            acceptedAny = true
            flushReasoning()
            if (event.text.isEmpty()) return
            val stepChanged = event.turnId != deltaTurnId || event.stepIndex != deltaStepIndex
            if (deltaBuffer.isNotEmpty() && stepChanged) flushDeltas()
            if (deltaBuffer.isEmpty()) {
                deltaTurnId = event.turnId
                deltaStepIndex = event.stepIndex
            }
            deltaBuffer.append(event.text)
        }

        private fun acceptReasoning(event: AgentEvent.AssistantReasoningDelta) {
            flushDeltas()
            toolUpdates.flush()
            if (!canAcceptDelta(event.sessionId)) return
            acceptedAny = true
            if (event.text.isEmpty()) return
            val stepChanged = event.turnId != reasoningTurnId ||
                event.stepIndex != reasoningStepIndex
            if (reasoningBuffer.isNotEmpty() && stepChanged) flushReasoning()
            if (reasoningBuffer.isEmpty()) {
                reasoningTurnId = event.turnId
                reasoningStepIndex = event.stepIndex
            }
            reasoningBuffer.append(event.text)
        }

        private fun staleBatch(event: AgentEvent): Boolean {
            // Batch was drained before suppression began (parsed during
            // suspension): its events — durable (assistant.message,
            // tool.result, …) and ephemeral (approval.requested,
            // ask.requested, turn.started, …) alike — predate the rewind
            // reload and must not be applied on top of it. Pre-rewind
            // approval/ask would otherwise surface after unsuppress.
            // Every event reaching this guard from a mismatched-epoch
            // batch is pre-bump for the target session: assistant.delta /
            // reasoning_delta are consumed above (fenced by
            // canAcceptDelta), and the only other delta is
            // tool.arguments_delta, whose handler has no seq fence —
            // exempting it would let a stale pre-rewind fragment create a
            // phantom preview row.
            return isStaleBatch(batchEpoch, event.sessionIdOrNull())
        }

        private fun flushDeltas() {
            if (deltaBuffer.isEmpty()) return
            val text = deltaBuffer.toString()
            val turnId = deltaTurnId
            val stepIndex = deltaStepIndex
            deltaBuffer.setLength(0)
            deltaTurnId = ""
            deltaStepIndex = 0
            val meta = appendDeltaMeta
            if (meta != null) meta(text, turnId, stepIndex) else appendDelta(text)
        }

        private fun flushReasoning() {
            if (reasoningBuffer.isEmpty()) return
            val text = reasoningBuffer.toString()
            val turnId = reasoningTurnId
            val stepIndex = reasoningStepIndex
            reasoningBuffer.setLength(0)
            reasoningTurnId = ""
            reasoningStepIndex = 0
            val meta = appendReasoningMeta
            if (meta != null) meta(text, turnId, stepIndex) else appendReasoning(text)
        }

        private fun flushAllStreaming() {
            flushDeltas()
            flushReasoning()
            toolUpdates.flush()
        }
    }
}

/** Coalesces a consecutive run of `tool.update` chunks for one
 *  (session, call) pair before handing it to the host handler. */
private class ToolUpdateCoalescer(
    private val onFlush: (AgentEvent.ToolUpdate) -> Boolean,
) {
    private val buffer = StringBuilder()
    private var sessionId = ""
    private var callId = ""

    fun append(event: AgentEvent.ToolUpdate) {
        if (event.text.isEmpty()) {
            flush()
            onFlush(event)
            return
        }
        if (buffer.isNotEmpty() && (sessionId != event.sessionId || callId != event.callId)) {
            flush()
        }
        sessionId = event.sessionId
        callId = event.callId
        buffer.append(event.text)
    }

    fun flush() {
        if (buffer.isEmpty() || callId.isEmpty()) {
            clear()
            return
        }
        val text = buffer.toString()
        val session = sessionId
        val call = callId
        clear()
        onFlush(AgentEvent.ToolUpdate(session, call, text))
    }

    private fun clear() {
        buffer.setLength(0)
        sessionId = ""
        callId = ""
    }
}
