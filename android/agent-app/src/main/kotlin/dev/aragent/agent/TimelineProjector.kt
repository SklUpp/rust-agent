package dev.aragent.agent

import androidx.compose.runtime.Immutable
import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ChatTurnOutcome
import dev.aragent.core.chatui.ChatTurnSummary
import dev.aragent.core.chatui.ToolRun
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
import dev.aragent.core.json.stringOrNull


/** Wall clock (epoch ms); the single `nowMs` seam for projection. */
internal fun nowMs(): Long = System.currentTimeMillis()
/**
 * Snapshot-to-UI projection extracted from the ViewModel and screen:
 * engine timeline rows (`TimelineItem`) map to chat timeline items
 * here (messages, tool runs, turn notices, compaction notes,
 * attachments), and chat timeline items group into feed rows
 * (thinking merges, tool digests, turn footers) here. Unknown
 * timeline rows are tolerated by construction: the `when` is over
 * the sealed `TimelineItem` set and unrecognized snapshot content
 * (blank tool call ids, empty assistant bubbles, completed notices)
 * is skipped exactly as before.
 *
 * [nowMs] is the wall clock used only for notices/notes that carry
 * no engine timestamp; it is a constructor seam so projection stays
 * deterministic in tests.
 */
internal class TimelineProjector(
    private val nowMs: () -> Long = { System.currentTimeMillis() },
) {
    /** Maps the engine-folded snapshot timeline (`project_timeline`) to chat
     *  rows: empty assistant bubbles are skipped, plain completed notices
     *  disappear via [turnNotice], unresolved tool rows become interrupted
     *  placeholders, and interrupted turns get the trailing cancel message.
     *  The snapshot timeline is the sole restore path; there is no
     *  old-session event-replay fallback. */
    fun mapTimelineItems(
        items: List<TimelineItem>,
        interruptedTurns: List<String>,
        snapshotLastSeq: Long? = null,
        snapshotLastEventTs: Long? = null,
    ): ReplayTimelineResult {
        // Watermark prefers the engine snapshot scalars (`last_seq` /
        // `last_event_ts`, folded pre-projection over the raw journal
        // events): timeline rows alone undercount — a merged tool row
        // keeps its call-site seq/ts (the result's seq appears in no
        // row) and synthetic assistant rows project nothing, so a
        // timeline-derived cursor would let live events re-apply the
        // tail. The timeline-derived values remain only as the
        // fallback for older engines that send no scalars.
        var maxSeq = -1L
        var lastEventTs: Long? = null
        val messageSeqById = mutableMapOf<String, Long>()
        var entries: List<ChatTimelineItem> = emptyList()
        items.forEachIndexed { index, item ->
            val seqValue = when (item) {
                is TimelineItem.Message -> item.seq
                is TimelineItem.Tool -> item.seq
                is TimelineItem.Notice -> item.seq
                is TimelineItem.Compaction -> item.seq
            }
            val seq = seqValue.toString()
            val ts = when (item) {
                is TimelineItem.Message -> item.ts
                is TimelineItem.Tool -> item.ts
                is TimelineItem.Notice -> item.ts
                is TimelineItem.Compaction -> item.ts
            }
            if (seqValue > maxSeq) maxSeq = seqValue
            lastEventTs = ts
            when (item) {
                is TimelineItem.Message -> {
                    val role = item.role
                    val text = item.text
                    val thinking = item.thinking
                    if (role == "assistant" && text.isEmpty() && thinking.isEmpty()) {
                        return@forEachIndexed
                    }
                    val id = "event-$seq-$index"
                    val usage = item.usage?.let { u ->
                        AssistantUsage(
                            inputTokens = u.inputTokens,
                            outputTokens = u.outputTokens,
                            cacheReadTokens = u.cacheReadTokens,
                            cacheWriteTokens = u.cacheWriteTokens,
                            ttftMs = u.ttftMs,
                            durationMs = u.durationMs,
                            cost = u.cost,
                            premiumRequests = u.premiumRequests,
                        )
                    }
                    entries = entries + ChatTimelineItem.Message(
                        ChatMessage(
                            id = id,
                            role = role,
                            text = text,
                            thinking = thinking,
                            tokensIn = usage?.inputTokens,
                            tokensOut = usage?.outputTokens,
                            cacheRead = usage?.cacheReadTokens,
                            cacheWrite = usage?.cacheWriteTokens,
                            ttftMs = usage?.ttftMs,
                            durationMs = usage?.durationMs,
                            model = item.model?.takeIf { it.isNotBlank() },
                            cost = usage?.cost,
                            premiumRequests = usage?.premiumRequests,
                            createdAt = ts,
                            seq = seqValue,
                            turnId = item.turnId,
                            attachments = item.attachments.toUiAttachments()
                                .map { it.toChatAttachment() },
                        ),
                    )
                    messageSeqById[id] = seqValue
                }
                is TimelineItem.Tool -> {
                    val tool = snapshotToolRun(item) ?: return@forEachIndexed
                    entries = upsertTool(entries, tool)
                }
                is TimelineItem.Notice -> {
                    val id = "event-$seq-$index"
                    val notice = turnNotice(
                        status = item.status,
                        errorCode = item.error?.code?.name,
                        errorMessage = item.error?.message,
                        reason = item.reason,
                        id = id,
                        createdAt = ts,
                    )
                    if (notice != null) {
                        entries = entries + ChatTimelineItem.Message(notice)
                        messageSeqById[id] = seqValue
                    }
                }
                is TimelineItem.Compaction -> {
                    val id = "event-$seq-$index"
                    val note = compactionNote(
                        tokensBefore = item.tokensBefore,
                        tokensAfter = item.tokensAfter,
                        id = id,
                        createdAt = ts,
                    )
                    entries = entries + ChatTimelineItem.Message(note)
                    messageSeqById[id] = seqValue
                }
            }
        }
        interruptedTurns.forEach { turnId ->
            if (turnId.isNotBlank()) {
                entries = entries + ChatTimelineItem.Message(
                    ChatMessage(
                        id = "interrupted-$turnId",
                        role = "cancel",
                        text = "interrupted turn $turnId (no turn.finished)",
                        createdAt = snapshotLastEventTs ?: lastEventTs ?: nowMs(),
                    ),
                )
            }
        }
        return ReplayTimelineResult(entries, snapshotLastSeq ?: maxSeq, messageSeqById)
    }

    /** Subtle timeline note for a durable `session.compacted` event
     *  (engine `TimelineItem::Compaction` rows and live events alike):
     *  counts only — the summary text stays in the journal/snapshot. */
    fun compactionNote(
        tokensBefore: Long?,
        tokensAfter: Long?,
        id: String,
        createdAt: Long? = null,
    ): ChatMessage {
        val text = if (tokensBefore != null && tokensAfter != null && tokensBefore > 0L) {
            "Context compacted | $tokensBefore → $tokensAfter tokens"
        } else {
            "Context compacted"
        }
        return ChatMessage(
            id = id,
            role = "compaction",
            text = text,
            createdAt = createdAt ?: nowMs(),
        )
    }

    fun turnNotice(
        status: String,
        errorCode: String?,
        errorMessage: String?,
        reason: String?,
        id: String,
        createdAt: Long? = null,
    ): ChatMessage? {
        val message = if (errorCode != null || errorMessage != null) {
            listOfNotNull(errorCode, errorMessage).joinToString(": ")
        } else {
            null
        }
        val timestamp = createdAt ?: nowMs()
        // Status outranks the error object: a cancelled turn carrying
        // an error payload must classify as cancel (role "cancel"),
        // not as a failure (role "status") — otherwise the digest
        // outcome never shows the cancelled indicator.
        val cancelText = listOfNotNull(
            reason?.takeIf { it.isNotBlank() },
            message?.takeIf { it.isNotBlank() },
        ).firstOrNull()
        return when {
            status == "cancelled" || status == "canceled" -> ChatMessage(
                id = id,
                role = "cancel",
                text = cancelText ?: "cancelled",
                createdAt = timestamp,
            )
            status == "interrupted" -> ChatMessage(
                id = id,
                role = "cancel",
                // summarizeTurn derives Interrupted from the notice
                // text containing "interrupt" — guarantee the marker
                // regardless of reason wording.
                text = cancelText?.let {
                    if (it.startsWith("interrupted", ignoreCase = true)) it else "interrupted: $it"
                } ?: "interrupted",
                createdAt = timestamp,
            )
            !message.isNullOrBlank() -> ChatMessage(
                id = id,
                role = "status",
                text = message,
                createdAt = timestamp,
            )
            status == "failed" -> ChatMessage(
                id = id,
                role = "status",
                text = reason?.takeIf { it.isNotBlank() } ?: "failed",
                createdAt = timestamp,
            )
            else -> null
        }
    }
}

/** Projection result: chat rows, the replay watermark (`maxSeq`), and
 *  the message-id → seq index the ViewModel seeds its live map with. */
internal data class ReplayTimelineResult(
    val timeline: List<ChatTimelineItem>,
    val maxSeq: Long,
    val messageSeqById: Map<String, Long> = emptyMap(),
)

/** Typed-attachment mapping (blank kind/mime/data skipped, elided
 *  sentinel kept shell-only), capped at MAX_PENDING_ATTACHMENTS. */
internal fun List<Attachment>.toUiAttachments(): List<UiAttachment> =
    mapNotNull { it.toUiAttachmentOrNull() }.take(MAX_PENDING_ATTACHMENTS)

internal fun Attachment.toUiAttachmentOrNull(): UiAttachment? {
    if (kind.isBlank() || mime.isBlank() || dataBase64.isEmpty()) return null
    return UiAttachment(
        kind = kind,
        mime = mime,
        name = name.orEmpty(),
        dataBase64 = if (dataBase64 == ELIDED_ATTACHMENT_DATA) "" else dataBase64,
    )
}

internal const val MAX_ARGS_SUMMARY_CHARS = 80

internal fun toolResultText(ok: Boolean, content: String?, error: ApiError?): String {
    if (ok) return content.orEmpty().ifBlank { "ok" }
    return listOfNotNull(error?.code?.name, error?.message, content)
        .joinToString(": ").ifBlank { "tool failed" }
}

private val whitespaceRunRegex = Regex("\\s+")

internal fun toolArgsSummary(args: String, fallback: String): String {
    val compact = args.trim().replace(whitespaceRunRegex, " ")
    if (compact.isEmpty()) return fallback
    return if (compact.length <= MAX_ARGS_SUMMARY_CHARS) {
        compact
    } else {
        compact.take(MAX_ARGS_SUMMARY_CHARS - 1) + "…"
    }
}

/** Maps one engine snapshot `tool` row; null when `call_id` is blank. */
internal fun snapshotToolRun(item: TimelineItem.Tool): ToolRun? {
    val callId = item.callId.takeIf { it.isNotBlank() } ?: return null
    val name = item.name.takeIf { it.isNotBlank() } ?: "tool"
    val args = if (item.arguments is kotlinx.serialization.json.JsonNull) {
        ""
    } else {
        item.arguments.toString()
    }
    val ts = item.ts
    return if (item.finished) {
        ToolRun(
            id = callId,
            name = name,
            args = args,
            argsSummary = toolArgsSummary(args, name),
            output = toolResultText(item.ok, item.content, item.error),
            running = false,
            isError = !item.ok,
            truncated = item.truncated,
            createdAt = ts,
            // Snapshot `ts` is the call-site instant;
            // `finished_at` (additive engine field) the result.
            // Start derives from the engine-measured `duration_ms`
            // when reported (authoritative over the span); otherwise
            // the call-site ts stands as before.
            startedAt = item.durationMs?.let { d ->
                ((item.finishedAt ?: ts) - d).takeIf { it > 0L }
            } ?: ts,
            finishedAt = item.finishedAt ?: ts,
            durationMs = item.durationMs,
            editContextBefore = item.editContextBefore.orEmpty(),
            editContextAfter = item.editContextAfter.orEmpty(),
            detailsJson = (item.details as? JsonObject)?.toString().orEmpty(),
            errorCode = item.error?.code?.name.orEmpty(),
        )
    } else {
        ToolRun(
            id = callId,
            name = name,
            args = args,
            argsSummary = toolArgsSummary(args, name),
            // Unfinished snapshot row: no invented
            // "interrupted: <callId>" output text.
            // finishedAt = call ts keeps span
            // arithmetic defined; the pill guard
            // suppresses the resulting 0ms span.
            output = "",
            running = false,
            isError = true,
            truncated = false,
            createdAt = ts,
            startedAt = ts,
            finishedAt = ts,
            durationMs = item.durationMs,
            errorCode = "Cancelled",
        )
    }
}

/** Live `tool.result` with no prior row/`tool.started`: no start
 *  instant exists, so startedAt stays null and createdAt/finishedAt
 *  both collapse to the result ts (or [fallbackTs]). */
internal fun orphanToolResultRun(
    callId: String,
    knownName: String?,
    knownArgs: String,
    ok: Boolean,
    truncated: Boolean,
    text: String,
    errorCode: String,
    detailsJson: String,
    editContextBefore: String,
    editContextAfter: String,
    ts: Long?,
    fallbackTs: Long,
    durationMs: Long? = null,
): ToolRun {
    val name = knownName?.takeIf { it.isNotBlank() } ?: "tool"
    val finishedAt = ts ?: fallbackTs
    val startedAt = durationMs?.let { (finishedAt - it).takeIf { d -> d > 0L } }
    return ToolRun(
        id = callId,
        name = name,
        args = knownArgs,
        argsSummary = toolArgsSummary(knownArgs, name),
        output = text,
        running = false,
        isError = !ok,
        truncated = truncated,
        createdAt = finishedAt,
        startedAt = startedAt,
        finishedAt = finishedAt,
        durationMs = durationMs,
        editContextBefore = editContextBefore,
        editContextAfter = editContextAfter,
        detailsJson = detailsJson,
        errorCode = errorCode,
    )
}

/**
 * One row of the rendered feed after grouping: a timeline entry, a
 * turn footer, or an actions digest wrapping a run of tool calls.
 */
internal sealed interface TimelineRow {
    val key: String

    @Immutable
    data class Entry(
        val entry: ChatTimelineItem,
        val isLastAssistantText: Boolean = false,
        /** Consecutive merged thinking parts for this entry (empty unless
         *  the entry carries thinking); one stripe segment per part. */
        val thinkingParts: List<String> = emptyList(),
    ) : TimelineRow {
        override val key: String get() = entry.key
    }

    @Immutable
    data class TurnFooter(
        val lastEntryKey: String,
        val summary: ChatTurnSummary,
        val tools: List<ToolRun> = emptyList(),
    ) : TimelineRow {
        override val key: String get() = "turn-meta-$lastEntryKey"
    }

    /** Digest header for one run of 2+ consecutive tools, placed at
     *  the run's position in the feed. Flat rows: the header is its
     *  own LazyColumn item and every tool in the run follows as its
     *  own [DigestTool] item, so expanding one card never resizes a
     *  mega-item holding the whole run. */
    @Immutable
    data class TurnDigestHeader(
        val turnKey: String,
        val summary: ChatTurnSummary,
        val tools: List<ToolRun>,
    ) : TimelineRow {
        override val key: String get() = "digest-header-$turnKey"
    }

    /** One tool of a digest run (2+ tools only) as its own LazyColumn
     *  item; the feed filters these out while the run's header is
     *  collapsed (see [visibleDigestRows]). Single tools are plain
     *  [Entry] rows instead. */
    @Immutable
    data class DigestTool(
        val turnKey: String,
        val tool: ToolRun,
    ) : TimelineRow {
        override val key: String get() = "tool-${tool.id}"
    }
}

/** One timeline entry after consecutive-thinking merging, with the
 *  thinking parts (one stripe segment each) it carries. */
internal data class ThinkingSegment(
    val entry: ChatTimelineItem,
    val thinkingParts: List<String> = emptyList(),
)

internal fun ChatTimelineItem.isThinkingOnlyEntry(): Boolean {
    val message = (this as? ChatTimelineItem.Message)?.message ?: return false
    return message.role == "assistant" && message.thinking.isNotBlank() && message.text.isBlank()
}

/**
 * True only for the streaming row that now carries plain text:
 * while it streams, the bottom dock carries the text tail, so the
 * feed row (and its thinking block) must not linger at the top of
 * the turn. Thinking-only streaming rows (blank text) stay visible
 * while reasoning streams — including merged thinking-only
 * entries, whose text is blank and whose stable first-id key
 * differs from the streaming tail id — and finalized rows
 * (`streaming=false`) are never hidden, so the full card
 * (thinking plus text) reappears normally at turn end.
 */
internal fun TimelineRow.isHiddenStreamingTextRow(streamingMessageId: String?): Boolean {
    if (streamingMessageId == null) return false
    val entry = (this as? TimelineRow.Entry)?.entry ?: return false
    val message = (entry as? ChatTimelineItem.Message)?.message ?: return false
    return message.streaming && message.id == streamingMessageId && message.text.isNotBlank()
}

/**
 * True for a settled auxiliary block sitting above the streaming
 * text in the active turn: a thinking-only entry (merged segment
 * included), an operations digest header/tool, or a standalone
 * finished tool card. While the dock below the feed carries the
 * streaming text, these blocks stay hidden so they cannot ride
 * up against the top bar and collide with the text container as
 * the dock grows and the feed viewport shrinks. Running tools
 * stay visible (live progress), finished assistant text segments
 * stay visible (readable history), and at turn end every hidden
 * block reappears in its chronological feed position — expansion
 * state is hoisted by the caller, never stored in the rows.
 */
internal fun TimelineRow.isHiddenStreamingAuxiliaryRow(): Boolean =
    when (this) {
        is TimelineRow.Entry -> when (val item = entry) {
            is ChatTimelineItem.Message -> {
                val message = item.message
                message.text.isBlank() &&
                    (thinkingParts.isNotEmpty() || message.thinking.isNotBlank())
            }
            is ChatTimelineItem.Tool -> !item.tool.running
            is ChatTimelineItem.BashResult -> false
        }
        is TimelineRow.TurnDigestHeader -> tools.none { it.running }
        is TimelineRow.DigestTool -> !tool.running
        is TimelineRow.TurnFooter -> false
    }

/** [rows] minus the hidden streaming-text row and the settled
 *  auxiliary blocks above it in its own (active) turn — rows
 *  after the last user entry before the streaming row; blocks of
 *  earlier turns are never touched. Returns the input list
 *  itself when there is no streaming-text row to drop, so
 *  unchanged feeds keep identity. */
internal fun List<TimelineRow>.withoutStreamingTextRow(streamingMessageId: String?): List<TimelineRow> {
    if (streamingMessageId == null) return this
    val streamingIndex = indexOfFirst { it.isHiddenStreamingTextRow(streamingMessageId) }
    if (streamingIndex < 0) return this
    var turnStart = -1
    for (index in streamingIndex - 1 downTo 0) {
        val row = this[index]
        if (
            row is TimelineRow.Entry &&
            (row.entry as? ChatTimelineItem.Message)?.message?.role == "user"
        ) {
            turnStart = index
            break
        }
    }
    return filterIndexed { index, row ->
        index != streamingIndex &&
            !(index > turnStart && index < streamingIndex && row.isHiddenStreamingAuxiliaryRow())
    }
}

/** [rows] with collapsed digest tool rows removed: a [DigestTool]
 *  stays only while its run's header ([DigestTool.turnKey]) is in
 *  [expandedTurnKeys]. Headers and every other row always stay.
 *  Returns the input list itself when nothing is filtered out, so
 *  unchanged feeds keep identity. Expansion state lives in the
 *  caller (the feed hoists it), never in the projector output. */
internal fun List<TimelineRow>.visibleDigestRows(
    expandedTurnKeys: Set<String>,
): List<TimelineRow> {
    if (none { it is TimelineRow.DigestTool }) return this
    if (none { it is TimelineRow.DigestTool && it.turnKey !in expandedTurnKeys }) return this
    return filter { it !is TimelineRow.DigestTool || it.turnKey in expandedTurnKeys }
}

/**
 * Data revision driving follow-scroll: changes only on structural
 * timeline changes (append, tail identity/kind, finish timestamps)
 * — never on in-place content growth (streaming tokens), never on
 * digest expansion row-count changes, and never on the
 * running/streaming flag flips or summary arrival that mark turn
 * end. Those finalization flips hand the text back from the dock
 * to its feed card; counting them changed this revision and the
 * follow effect snapped to index 0 in the same frame the dock
 * vanished — the visible end-of-stream jerk to the very bottom.
 * [running] and [summaries] stay in the signature for call-site
 * stability but are deliberately excluded from the hash.
 * Content lengths are excluded so streaming does not retrigger
 * scroll-to-newest per token; the index-0 row growing is anchored
 * by reverse layout. Recomputed only when the timeline changes.
 */
internal fun timelineDataRevision(
    timeline: List<ChatTimelineItem>,
    running: Boolean,
    summaries: List<UiTurnSummary> = emptyList(),
): Long {
    var hash = timeline.size.toLong() * 31L
    fun mix(value: Long) {
        hash = hash * 31L + value
    }
    when (val last = timeline.lastOrNull()) {
        is ChatTimelineItem.Message -> {
            val message = last.message
            mix(message.id.hashCode().toLong())
            mix((message.seq ?: 0L) + (message.createdAt ?: 0L))
        }
        is ChatTimelineItem.Tool -> {
            val tool = last.tool
            mix(tool.id.hashCode().toLong())
            mix(if (tool.running) 1L else 0L)
            mix(tool.finishedAt ?: 0L)
        }
        is ChatTimelineItem.BashResult -> {
            mix(last.id.hashCode().toLong())
            mix(if (last.running) 1L else 0L)
        }
        null -> Unit
    }
    return hash
}

/** Scroll-space anchor offset (the `scrollOffset` argument of
 *  `requestScrollToItem`) that keeps an item at its captured layout
 *  offset after a dataset change. `LazyListItemInfo.offset` is the
 *  raw forward-layout offset relative to the lazy list start: in
 *  `reverseLayout` the first visible item has raw offset
 *  `-firstVisibleItemScrollOffset`, and `requestScrollToItem(item,
 *  S')` places that item at raw offset `-S'`. Preserving the raw
 *  offset therefore needs `S' = -itemRaw = S_first - (itemRaw -
 *  firstRaw)`; item sizes are irrelevant because raw offsets are
 *  start-edge coordinates. All values are captured before the
 *  toggle. */
internal fun anchorScrollOffsetPx(
    firstVisibleScrollOffset: Int,
    firstVisibleRawOffsetPx: Int,
    itemRawOffsetPx: Int,
): Int = firstVisibleScrollOffset - (itemRawOffsetPx - firstVisibleRawOffsetPx)

/** Lazy index of a digest header after its tool rows are inserted
 *  below it or removed: in the reversed feed list the tool rows sit
 *  at lower indices than the header, so expanding shifts the
 *  header up by the run size and collapsing shifts it back. */
internal fun indexAfterDigestToggle(
    headerIndex: Int,
    expanding: Boolean,
    toolCount: Int,
): Int = (headerIndex + if (expanding) toolCount else -toolCount).coerceAtLeast(0)

/**
 * Tool-run grouping: maximal runs of consecutive tool entries. Thinking-only
 * entries are skipped (non-breaking, not part of a run); any other entry
 * (assistant text included) breaks the run. Returns entry indices per run.
 */
internal fun toolRunIndices(entries: List<ChatTimelineItem>): List<List<Int>> {
    val runs = ArrayList<List<Int>>()
    val current = ArrayList<Int>()
    fun flush() {
        if (current.isNotEmpty()) {
            runs += current.toList()
            current.clear()
        }
    }
    entries.forEachIndexed { index, entry ->
        when {
            entry is ChatTimelineItem.Tool -> current += index
            entry.isThinkingOnlyEntry() -> Unit
            else -> flush()
        }
    }
    flush()
    return runs
}

/**
 * Merges consecutive thinking-only assistant messages into one entry whose
 * [ChatMessage.thinking] joins the parts with a blank line; the parts list
 * is preserved per segment for per-part rendering (stripes). Non-thinking
 * entries keep their own single thinking part (if any) on their segment.
 */
internal fun mergeConsecutiveThinking(entries: List<ChatTimelineItem>): List<ThinkingSegment> {
    val out = ArrayList<ThinkingSegment>(entries.size)
    // Thinking-only entries merge into ONE segment per text-delimited
    // phase: tool entries do not break the merge (a tool-heavy turn
    // otherwise spawns a thinking block per step). The merged segment
    // stays at the first thinking entry's position and keeps growing
    // in place as later thinking-only entries arrive. Assistant or
    // user text breaks the phase (reasoning after an answer is a new
    // phase with its own block).
    val pendingMessages = ArrayList<ChatMessage>()
    var pendingIndex = -1
    // The merged segment is materialized ONCE per phase (at the
    // phase break or the end): rebuilding the joined
    // thinking/parts/totals on every append was O(phase^2) per
    // projection and the intermediate segments were discarded
    // anyway. The placeholder only reserves the phase position in
    // [out]; it never escapes unflushed (phase breaks and the
    // final return flush first).
    fun flushThinkingSegment() {
        if (pendingIndex < 0) return
        out[pendingIndex] = ThinkingSegment(
            ChatTimelineItem.Message(mergeThinkingMessages(pendingMessages)),
            pendingMessages.map { it.thinking },
        )
    }
    fun addThinking(message: ChatMessage) {
        if (pendingIndex < 0) {
            pendingIndex = out.size
            out += ThinkingSegment(ChatTimelineItem.Message(message), listOf(message.thinking))
        }
        pendingMessages += message
    }
    for (entry in entries) {
        when {
            entry.isThinkingOnlyEntry() -> addThinking((entry as ChatTimelineItem.Message).message)
            entry is ChatTimelineItem.Tool -> {
                out += ThinkingSegment(entry, emptyList())
            }
            else -> {
                flushThinkingSegment()
                pendingMessages.clear()
                pendingIndex = -1
                val thinking = (entry as? ChatTimelineItem.Message)?.message?.thinking
                out += ThinkingSegment(entry, if (!thinking.isNullOrBlank()) listOf(thinking) else emptyList())
            }
        }
    }
    flushThinkingSegment()
    return out
}

private fun mergeThinkingMessages(messages: List<ChatMessage>): ChatMessage {
    if (messages.size == 1) return messages.first()
    val first = messages.first()
    fun sumLong(select: (ChatMessage) -> Long?): Long? {
        var acc: Long? = null
        for (message in messages) {
            val value = select(message)
            if (value != null) acc = (acc ?: 0L) + value
        }
        return acc
    }
    fun sumDouble(select: (ChatMessage) -> Double?): Double? {
        var acc: Double? = null
        for (message in messages) {
            val value = select(message)
            if (value != null) acc = (acc ?: 0.0) + value
        }
        return acc
    }
    // Phase-stable identity: ALWAYS the first message id. The feed
    // filters by membership (thinkingParts size), never by this id,
    // so the LazyColumn key must not flip first→streaming→first as
    // deltas land (that disposed/recreated the row = flicker and
    // lost ThinkingBlock saveable state).
    return first.copy(
        text = "",
        thinking = messages.joinToString("\n\n") { it.thinking },
        streaming = messages.any { it.streaming },
        tokensIn = sumLong { it.tokensIn },
        tokensOut = sumLong { it.tokensOut },
        cacheRead = sumLong { it.cacheRead },
        cacheWrite = sumLong { it.cacheWrite },
        durationMs = sumLong { it.durationMs },
        tokensPerSecond = null,
        ttftMs = messages.firstNotNullOfOrNull { it.ttftMs },
        cost = sumDouble { it.cost },
        premiumRequests = sumLong { it.premiumRequests },
        stopReason = messages.lastOrNull { it.stopReason != null }?.stopReason,
        errorMessage = messages.lastOrNull { it.errorMessage != null }?.errorMessage,
        turnId = messages.firstOrNull { it.turnId.isNotBlank() }?.turnId.orEmpty(),
        model = messages.firstNotNullOfOrNull { it.model?.takeIf { model -> model.isNotBlank() } },
        attachments = messages.flatMap { it.attachments },
    )
}

/**
 * Splits a flat timeline into turns beginning at each user message. A turn's
 * metadata footer is emitted after its last entry once the turn is inactive.
 * Leading non-user entries share a leading turn so replayed/legacy timelines
 * still show their metadata.
 */
internal fun buildTimelineRows(
    timeline: List<ChatTimelineItem>,
    running: Boolean,
    summaries: List<UiTurnSummary> = emptyList(),
): List<TimelineRow> {
    if (timeline.isEmpty()) return emptyList()
    // First summary per turn id wins (mirrors the former
    // firstOrNull lookup); the map keeps per-turn lookup O(1)
    // instead of rescanning summaries for every turn.
    val summaryByTurnId = HashMap<String, UiTurnSummary>(summaries.size)
    for (summary in summaries) {
        if (summary.turnId !in summaryByTurnId) summaryByTurnId[summary.turnId] = summary
    }
    val turns = ArrayList<MutableList<ChatTimelineItem>>()
    var current = ArrayList<ChatTimelineItem>()
    for (entry in timeline) {
        val startsTurn = entry is ChatTimelineItem.Message && entry.message.role == "user"
        if (startsTurn && current.isNotEmpty()) {
            val segmentTurnId = current.firstOrNull {
                it is ChatTimelineItem.Message && it.message.role == "user"
            }?.let { (it as ChatTimelineItem.Message).message.turnId }.orEmpty()
            val entryTurnId = (entry as? ChatTimelineItem.Message)?.message?.turnId.orEmpty()
            // An absorbed steer journals its user.message into the running
            // turn (same turnId): it continues the segment instead of
            // splitting a new footer. Blank ids (legacy/optimistic) split
            // as before.
            if (
                segmentTurnId.isBlank() ||
                entryTurnId.isBlank() ||
                entryTurnId != segmentTurnId
            ) {
                turns += current
                current = ArrayList()
            }
        }
        current += entry
    }
    if (current.isNotEmpty()) turns += current
    val rows = ArrayList<TimelineRow>(timeline.size + turns.size)
    turns.forEachIndexed { index, originalTurn ->
        val active = running && index == turns.lastIndex
        val turn = coalesceConsecutiveTodoTools(originalTurn)
        val merged = mergeConsecutiveThinking(turn)
        val entries = merged.map { it.entry }
        val lastAssistantTextIndex = if (active) {
            -1
        } else {
            entries.indices.lastOrNull { entryIndex ->
                val candidate = entries[entryIndex] as? ChatTimelineItem.Message ?: return@lastOrNull false
                candidate.message.isAssistantTurnMessage() &&
                    candidate.message.text.isNotBlank() &&
                    !candidate.message.streaming
            } ?: -1
        }
        val backend = if (active) null else turn.firstOrNull {
            it is ChatTimelineItem.Message && it.message.role == "user"
        }?.let { (it as ChatTimelineItem.Message).message.turnId }
            ?.takeIf { it.isNotBlank() }
            ?.let { tid -> summaryByTurnId[tid] }
        val segmentSummary = if (active) null else summarizeTurn(turn, backend)
        val segmentTools = turn.filterIsInstance<ChatTimelineItem.Tool>().map { it.tool }
        // Actions runs: consecutive tools (thinking-only entries do not
        // break a run; assistant text does). Prototype rule
        // (isList = count > 1): only runs of 2+ become a flat digest
        // (header first, then one DigestTool row per tool). A single
        // tool stays a standalone Entry row — its own card, no
        // digest header, nothing to collapse.
        val runs = toolRunIndices(entries).filter { it.size > 1 }
        val digestByFirst = runs.associateBy { run -> run.first() }
        val swallowed = runs.flatten().toSet()
        entries.forEachIndexed { i, entry ->
            digestByFirst[i]?.let { runIndices ->
                val tools = runIndices.map { runIndex ->
                    (entries[runIndex] as ChatTimelineItem.Tool).tool
                }
                val turnKey = tools.first().id
                rows += TimelineRow.TurnDigestHeader(
                    turnKey = turnKey,
                    summary = segmentSummary ?: ChatTurnSummary(),
                    tools = tools,
                )
                tools.forEach { tool ->
                    rows += TimelineRow.DigestTool(
                        turnKey = turnKey,
                        tool = tool,
                    )
                }
            }
            if (i !in swallowed) {
                rows += TimelineRow.Entry(
                    entry,
                    isLastAssistantText = i == lastAssistantTextIndex,
                    thinkingParts = merged[i].thinkingParts,
                )
            }
        }
        if (!active) {
            segmentSummary?.let { summary ->
                rows += TimelineRow.TurnFooter(
                    turn.last().key,
                    summary,
                    tools = segmentTools,
                )
            }
        }
    }
    return rows
}

private fun isTodoToolEntry(entry: ChatTimelineItem): Boolean =
    entry is ChatTimelineItem.Tool && entry.tool.name.equals("todo", ignoreCase = true)

/**
 * Collapses consecutive todo tool rows within one turn to the
 * latest state only: intermediate snapshots (0/3, 1/3, 2/3) must
 * not spam the feed/actions group. Thinking-only entries do not
 * break a tool run (see [toolRunIndices]), so they are transparent
 * here too; any other entry starts a new run. The latest todo
 * entry is kept verbatim; returns [entries] itself when nothing
 * is coalesced.
 */
private fun coalesceConsecutiveTodoTools(
    entries: List<ChatTimelineItem>,
): List<ChatTimelineItem> {
    if (entries.size < 2) return entries
    val removed = BooleanArray(entries.size)
    var pendingTodoIndex = -1
    var anyRemoved = false
    entries.forEachIndexed { index, entry ->
        when {
            isTodoToolEntry(entry) -> {
                if (pendingTodoIndex >= 0) {
                    removed[pendingTodoIndex] = true
                    anyRemoved = true
                }
                pendingTodoIndex = index
            }
            entry.isThinkingOnlyEntry() -> Unit
            else -> pendingTodoIndex = -1
        }
    }
    if (!anyRemoved) return entries
    return entries.filterIndexed { index, _ -> !removed[index] }
}

private fun summarizeTurn(entries: List<ChatTimelineItem>, backend: UiTurnSummary? = null): ChatTurnSummary? {
    var startedAt: Long? = null
    var finishedAt: Long? = null
    var hasAssistant = false
    var hasFailed = false
    var hasCancelled = false
    var hasInterrupted = false
    var tokensIn: Long? = null
    var tokensOut: Long? = null
    var cacheRead: Long? = null
    var cacheWrite: Long? = null
    var requestDurationMs: Long? = null
    var cost: Double? = null
    var premiumRequests: Long? = null
    fun record(ts: Long?) {
        if (ts == null || ts <= 0L) return
        val start = startedAt
        if (start == null || ts < start) startedAt = ts
        val finish = finishedAt
        if (finish == null || ts > finish) finishedAt = ts
    }
    for (entry in entries) {
        when (entry) {
            is ChatTimelineItem.Message -> {
                val message = entry.message
                record(message.createdAt)
                when {
                    message.role == "status" -> hasFailed = true
                    message.role == "cancel" -> {
                        if (message.text.startsWith("interrupted", ignoreCase = true)) {
                            hasInterrupted = true
                        } else {
                            hasCancelled = true
                        }
                    }
                    message.isAssistantTurnMessage() -> {
                        hasAssistant = true
                        if (message.errorMessage != null || message.stopReason == "error") {
                            hasFailed = true
                        }
                        message.tokensIn?.let { tokensIn = (tokensIn ?: 0L) + it }
                        message.tokensOut?.let { tokensOut = (tokensOut ?: 0L) + it }
                        message.cacheRead?.let { cacheRead = (cacheRead ?: 0L) + it }
                        message.cacheWrite?.let { cacheWrite = (cacheWrite ?: 0L) + it }
                        message.durationMs?.let { requestDurationMs = (requestDurationMs ?: 0L) + it }
                        message.cost?.let { cost = (cost ?: 0.0) + it }
                        message.premiumRequests?.let { premiumRequests = (premiumRequests ?: 0L) + it }
                    }
                }
            }
            is ChatTimelineItem.Tool -> {
                record(entry.tool.createdAt)
                record(entry.tool.finishedAt)
            }
            is ChatTimelineItem.BashResult -> Unit
        }
    }
    if (!hasAssistant && startedAt == null && finishedAt == null) return null
    val outcome = backend?.let { summary ->
        when (summary.status) {
            "completed" -> ChatTurnOutcome.Completed
            "failed" -> ChatTurnOutcome.Failed
            "cancelled" -> ChatTurnOutcome.Cancelled
            "interrupted" -> ChatTurnOutcome.Interrupted
            else -> null
        }
    } ?: when {
        hasFailed -> ChatTurnOutcome.Failed
        hasInterrupted -> ChatTurnOutcome.Interrupted
        hasCancelled -> ChatTurnOutcome.Cancelled
        else -> ChatTurnOutcome.Completed
    }
    // Backend snapshot is a snapshot-time fold (not refreshed on
    // turn.finished): a turn open at fetch time can carry partial
    // values while the local sum has the fuller count. Zero backend
    // values still never override local sums; otherwise each numeric
    // field takes max(backend positive, local) and stays null when
    // neither reported. Timestamps keep backend-first (0 is already
    // an invalid timestamp handled by the local min/max above).
    return ChatTurnSummary(
        startedAt = backend?.startedAt ?: startedAt,
        finishedAt = backend?.finishedAt ?: finishedAt,
        hasAssistant = hasAssistant,
        tokensIn = maxPositiveLong(backend?.tokensIn, tokensIn),
        tokensOut = maxPositiveLong(backend?.tokensOut, tokensOut),
        cacheRead = maxPositiveLong(backend?.cacheReadTokens, cacheRead),
        cacheWrite = maxPositiveLong(backend?.cacheWriteTokens, cacheWrite),
        requestDurationMs = maxPositiveLong(backend?.durationMs, requestDurationMs),
        cost = maxPositiveDouble(backend?.cost, cost),
        premiumRequests = maxPositiveLong(backend?.premiumRequests, premiumRequests),
        outcome = outcome,
    )
}

private fun maxPositiveLong(backend: Long?, local: Long?): Long? =
    if (backend != null && backend > 0L) {
        if (local == null) backend else maxOf(backend, local)
    } else {
        local
    }

private fun maxPositiveDouble(backend: Double?, local: Double?): Double? =
    if (backend != null && backend > 0.0) {
        if (local == null) backend else maxOf(backend, local)
    } else {
        local
    }

private fun ChatMessage.isAssistantTurnMessage(): Boolean =
    role != "user" && role != "status" && role != "cancel" && role != "compaction"

/** Floating-todo-bar row parsed from the latest `todo` tool with state. */
internal data class TodoUiItem(
    val content: String,
    val status: String,
    val phase: String = "",
    val phaseIndex: Int = 0,
    val blocker: String = "",
)

/** Parses the latest `todo` tool call carrying phases/tasks (details JSON
 *  preferred, output-embedded JSON as fallback) into bar rows. */
internal fun latestTodoItems(timeline: List<ChatTimelineItem>): List<TodoUiItem> {
    // Prefer the newest todo call that already carries structured state
    // (details or output); a running call without state falls back to
    // the previous finished snapshot instead of blanking the banner.
    val tool = timeline.lastOrNull {
        it is ChatTimelineItem.Tool &&
            it.tool.name.equals("todo", ignoreCase = true) &&
            (it.tool.output.isNotBlank() || it.tool.detailsJson.isNotBlank())
    } as? ChatTimelineItem.Tool ?: return emptyList()
    val fromDetails = tool.tool.detailsJson.takeIf { it.isNotBlank() }?.let { text ->
        runCatching { Json.parseToJsonElement(text) as? JsonObject }.getOrNull()
    }?.takeIf { it["phases"] is JsonArray }
    val root = fromDetails ?: run {
        val start = tool.tool.output.indexOf('{')
        val end = tool.tool.output.lastIndexOf('}')
        if (start < 0 || end <= start) return emptyList()
        runCatching {
            Json.parseToJsonElement(tool.tool.output.substring(start, end + 1)) as? JsonObject
        }.getOrNull() ?: return emptyList()
    }
    val phases = root["phases"] as? JsonArray ?: return emptyList()
    val result = ArrayList<TodoUiItem>()
    for ((phaseIndex, phase) in phases.withIndex()) {
        val phaseObject = phase as? JsonObject ?: continue
        val phaseName = (phaseObject["name"] as? JsonPrimitive)?.contentOrNull ?: ""
        val tasks = phaseObject["tasks"] as? JsonArray ?: continue
        for (task in tasks) {
            val obj = task as? JsonObject ?: continue
            val content = (obj["content"] as? JsonPrimitive)?.contentOrNull
                ?.takeIf { it.isNotBlank() } ?: continue
            val status = (obj["status"] as? JsonPrimitive)?.contentOrNull ?: "pending"
            val blocker = (obj["blocker"] as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() } ?: ""
            result += TodoUiItem(content = content, status = status, phase = phaseName, phaseIndex = phaseIndex, blocker = blocker)
        }
    }
    return result
}
