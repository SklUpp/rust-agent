package dev.aragent.agent

import androidx.compose.runtime.Immutable
import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ChatTurnOutcome
import dev.aragent.core.chatui.ChatTurnSummary
import dev.aragent.core.chatui.Step
import dev.aragent.core.chatui.ToolRun
import dev.aragent.core.chatui.Turn
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
import dev.aragent.core.json.stringOrNull


/** Wall clock (epoch ms); the single `nowMs` seam for projection. */
internal fun nowMs(): Long = System.currentTimeMillis()

/** [ChatMessage.customType] marking an interrupted-turn cancel notice.
 *  Classification rides this explicit marker, never the notice text:
 *  a cancelled notice whose reason starts with "interrupted" stays
 *  Cancelled. */
private const val INTERRUPTED_NOTICE_TYPE = "interrupted"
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
    /** Cached historical feed prefix for [projectFeed]: every turn
     *  before the last one, reused while the active tail streams. */
    private var cachedHistoryKey: FeedHistoryKey? = null
    private var cachedHistoryTurns: List<Turn> = emptyList()
    private var cachedHistoryRows: List<TimelineRow> = emptyList()

    private data class FeedHistoryKey(
        val prefix: List<ChatTimelineItem>,
        val summaries: List<UiTurnSummary>,
        val running: Boolean,
    )

    /**
     * Projects [timeline] into turns and flat rows while reusing the
     * completed historical prefix (all turns before the last) during
     * streaming. The cache invalidates whenever the prefix, the turn
     * summaries, or the running flag changes (rewind, a new turn/steer
     * segment, late TurnSummary, turn start/finish); only the active
     * tail turn is recomputed per streamed update.
     */
    fun projectFeed(
        timeline: List<ChatTimelineItem>,
        running: Boolean,
        summaries: List<UiTurnSummary> = emptyList(),
    ): TimelineFeed {
        val segments = splitTimelineTurns(timeline)
        if (segments.isEmpty()) {
            cachedHistoryKey = null
            cachedHistoryTurns = emptyList()
            cachedHistoryRows = emptyList()
            return TimelineFeed(emptyList(), emptyList())
        }
        val summaryByTurnId = summaryIndexByTurnId(summaries)
        val tail = segments.last()
        val historyPrefix = timeline.subList(0, timeline.size - tail.size)
        val cached = cachedHistoryKey
        val historyValid = cached != null &&
            cached.running == running &&
            cached.summaries == summaries &&
            cached.prefix == historyPrefix
        if (!historyValid) {
            cachedHistoryTurns = segments.dropLast(1).map { segment ->
                buildTurnFromSegment(segment, active = false, summaryByTurnId)
            }
            cachedHistoryRows = buildTimelineRows(cachedHistoryTurns, running = false)
            cachedHistoryKey = FeedHistoryKey(
                prefix = historyPrefix.toList(),
                summaries = summaries.toList(),
                running = running,
            )
        }
        val tailTurn = buildTurnFromSegment(tail, active = running, summaryByTurnId)
        val tailRows = buildTimelineRows(listOf(tailTurn), running)
        return TimelineFeed(
            turns = cachedHistoryTurns + tailTurn,
            rows = mergeFeedRowsWithModelDivider(cachedHistoryRows, tailRows),
        )
    }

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
        val entries = ArrayList<ChatTimelineItem>(items.size + interruptedTurns.size)
        val toolIndexById = HashMap<String, Int>()
        var lastToolId: String? = null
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
                    // Only model-returned steps are steps: rows with text,
                    // reasoning, usage or tool calls stay in the projection
                    // (hidden ones still close with a footer). A blank
                    // usage-less row is a failed/empty attempt, not a step.
                    if (isBlankAssistantAttempt(
                            role = role,
                            text = text,
                            thinking = thinking,
                            hasUsage = item.usage != null,
                            hasToolCalls = item.toolCalls.isNotEmpty(),
                        )
                    ) {
                        return@forEachIndexed
                    }
                    val id = "event-$seq-$index"
                    val usage = item.usage?.let { u ->
                        AssistantUsage(
                            inputTokens = u.inputTokens,
                            outputTokens = u.outputTokens,
                            cacheReadTokens = u.cacheReadTokens,
                            ttftMs = u.ttftMs,
                            durationMs = u.durationMs,
                            generationMs = u.generationMs,
                            cost = u.cost,
                            premiumRequests = u.premiumRequests,
                        )
                    }
                    entries.add(
                        ChatTimelineItem.Message(
                            ChatMessage(
                                id = id,
                                role = role,
                                text = text,
                                thinking = thinking,
                                tokensIn = usage?.inputTokens,
                                tokensOut = usage?.outputTokens,
                                cacheRead = usage?.cacheReadTokens,
                                ttftMs = usage?.ttftMs,
                                durationMs = usage?.durationMs,
                                generationMs = usage?.generationMs,
                                model = item.model?.takeIf { it.isNotBlank() },
                                cost = usage?.cost,
                                premiumRequests = usage?.premiumRequests,
                                createdAt = ts,
                                seq = seqValue,
                                turnId = item.turnId,
                                stepIndex = item.stepIndex,
                                attachments = item.attachments.toUiAttachments()
                                    .map { it.toChatAttachment() },
                            ),
                        ),
                    )
                    messageSeqById[id] = seqValue
                }
                is TimelineItem.Tool -> {
                    val tool = snapshotToolRun(item, item.stepIndex) ?: return@forEachIndexed
                    val entry = ChatTimelineItem.Tool(tool)
                    val existing = toolIndexById[tool.id]
                    if (existing != null) {
                        entries[existing] = entry
                    } else {
                        toolIndexById[tool.id] = entries.size
                        entries.add(entry)
                    }
                    lastToolId = tool.id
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
                        entries.add(ChatTimelineItem.Message(notice))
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
                    entries.add(ChatTimelineItem.Message(note))
                    messageSeqById[id] = seqValue
                }
            }
        }
        interruptedTurns.forEach { turnId ->
            if (turnId.isNotBlank()) {
                entries.add(
                    ChatTimelineItem.Message(
                        ChatMessage(
                            id = "interrupted-$turnId",
                            role = "cancel",
                            text = "interrupted turn $turnId (no turn.finished)",
                            customType = INTERRUPTED_NOTICE_TYPE,
                            createdAt = snapshotLastEventTs ?: lastEventTs ?: nowMs(),
                        ),
                    ),
                )
            }
        }
        // Sole retention-budget owner for session load: the VM uses
        // this timeline as-is. keepId protects the last tool row even
        // if it alone exceeds the budget (bounded by one detailsJson).
        return ReplayTimelineResult(
            withDetailsRetentionBudget(entries, keepId = lastToolId.orEmpty()),
            snapshotLastSeq ?: maxSeq,
            messageSeqById,
        )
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
            "$tokensBefore → $tokensAfter"
        } else {
            ""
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
                // summarizeTurn classifies Interrupted from this explicit
                // marker, never from the notice text: a cancelled turn
                // whose reason happens to start with "interrupted" must
                // stay Cancelled.
                text = cancelText?.let {
                    if (it.startsWith("interrupted", ignoreCase = true)) it else "interrupted: $it"
                } ?: "interrupted",
                customType = INTERRUPTED_NOTICE_TYPE,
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

/** Feed projection result: grouped turns plus their flat feed rows. */
internal data class TimelineFeed(
    val turns: List<Turn>,
    val rows: List<TimelineRow>,
)

/** Typed-attachment mapping (blank kind/mime/data skipped, elided
 *  sentinel kept shell-only), capped at the effective attachment limit. */
internal fun List<Attachment>.toUiAttachments(): List<UiAttachment> =
    mapNotNull { it.toUiAttachmentOrNull() }.take(AttachmentLimitState.maxAttachments)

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

/** Maps one engine snapshot `tool` row; null when `call_id` is blank.
 *  [stepIndex] is threaded from the snapshot row once the generated DTO
 *  carries `step_index` (absent at this base, so callers default to 0). */
internal fun snapshotToolRun(item: TimelineItem.Tool, stepIndex: Int = 0): ToolRun? {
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
            turnId = item.turnId,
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
            detailsJson = item.details?.takeIf { it !is JsonNull }?.toString().orEmpty(),
            errorCode = item.error?.code?.name.orEmpty(),
            stepIndex = stepIndex,
        )
    } else {
        ToolRun(
            id = callId,
            name = name,
            args = args,
            argsSummary = toolArgsSummary(args, name),
            turnId = item.turnId,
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
            stepIndex = stepIndex,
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
    stepIndex: Int = 0,
    turnId: String = "",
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
        turnId = turnId,
        stepIndex = stepIndex,
    )
}

/**
 * One row of the rendered feed after grouping: a timeline entry, a
 * turn footer, or the turn's single actions digest wrapping every
 * tool call of the turn.
 */
internal sealed interface TimelineRow {
    val key: String

    @Immutable
    data class Entry(
        val entry: ChatTimelineItem,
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

    /** Actions-list header of one contiguous tool run, emitted at the
     *  run's first tool. Flat rows: the header is its own LazyColumn
     *  item and every tool of the run follows as its own [DigestTool]
     *  item, so expanding one card never resizes a mega-item holding
     *  the whole run. A lone tool stays a standalone tool card. */
    @Immutable
    data class TurnDigestHeader(
        val turnKey: String,
        val summary: ChatTurnSummary,
        val tools: List<ToolRun>,
    ) : TimelineRow {
        override val key: String get() = "digest-header-$turnKey"
    }

    /** One tool of the turn's actions digest as its own LazyColumn
     *  item; the feed filters these out while the header is
     *  collapsed (see [visibleDigestRows]). Every tool row of a
     *  turn uses this shape — there are no standalone tool entries. */
    @Immutable
    data class DigestTool(
        val turnKey: String,
        val tool: ToolRun,
    ) : TimelineRow {
        override val key: String get() = "tool-${tool.id}"
    }

    /** Inline model-change divider inserted before the first assistant
     *  message whose model differs from the previous assistant message's
     *  model; [anchorKey] is that message's row key (stable across
     *  streaming updates and cached prefix reuse). */
    @Immutable
    data class ModelDivider(
        val model: String,
        val anchorKey: String,
    ) : TimelineRow {
        override val key: String get() = "model-divider-$anchorKey"
    }
}

/** Model carried by an assistant message row; null for non-assistant
 *  rows and legacy assistant rows without a model. */
internal fun TimelineRow.assistantModelOrNull(): String? {
    val message = ((this as? TimelineRow.Entry)?.entry as? ChatTimelineItem.Message)?.message
    return message
        ?.takeIf { it.role == "assistant" }
        ?.model
        ?.takeIf { it.isNotBlank() }
}

private fun TimelineRow.isCompactionNotice(): Boolean =
    this is TimelineRow.Entry && entry.isCompactionEntry()

/** Inserts the model-switch notice under the footer of the turn that just
 *  ended (after any compaction notices already there); without a footer
 *  it sits before the new turn's user prompt instead of drifting to the
 *  end of the feed. */
private fun insertModelDividerAfterFooter(
    target: ArrayList<TimelineRow>,
    divider: TimelineRow.ModelDivider,
) {
    val footerIndex = target.indexOfLast { it is TimelineRow.TurnFooter }
    if (footerIndex >= 0) {
        var insertAt = footerIndex + 1
        while (insertAt < target.size && target[insertAt].isCompactionNotice()) insertAt++
        target.add(insertAt, divider)
        return
    }
    val lastUserIndex = target.indexOfLast { row ->
        row is TimelineRow.Entry &&
            (row.entry as? ChatTimelineItem.Message)?.message?.role == "user"
    }
    target.add(if (lastUserIndex >= 0) lastUserIndex else target.size, divider)
}

private data class ModelDividerRow(
    val model: String?,
    val turnId: String?,
    val startsNewTurn: Boolean,
)

private fun modelDividerRow(
    row: TimelineRow,
    lastAssistantTurnId: String?,
): ModelDividerRow {
    val message = ((row as? TimelineRow.Entry)?.entry as? ChatTimelineItem.Message)?.message
    val turnId = message
        ?.takeIf { it.role == "assistant" }
        ?.turnId
        ?.takeIf { it.isNotBlank() }
    val startsNewTurn = message?.role == "user" &&
        (
            message.turnId.isBlank() ||
                lastAssistantTurnId == null ||
                message.turnId != lastAssistantTurnId
            )
    return ModelDividerRow(
        model = row.assistantModelOrNull(),
        turnId = turnId,
        startsNewTurn = startsNewTurn,
    )
}

private fun isCrossTurnSwitch(
    newTurnSinceAssistant: Boolean,
    lastAssistantTurnId: String?,
    turnId: String?,
): Boolean = newTurnSinceAssistant ||
    (lastAssistantTurnId != null && turnId != null && lastAssistantTurnId != turnId)

/** Inserts [TimelineRow.ModelDivider] before an assistant row whenever
 *  its model differs from the previous assistant row's model. A switch
 *  across turns lands under the previous turn footer; a switch inside
 *  one turn stays directly before the assistant row. Existing row
 *  objects (and keys) are reused untouched; the input list is returned
 *  as-is when no divider is needed. */
internal fun insertModelDividers(rows: List<TimelineRow>): List<TimelineRow> {
    var result: ArrayList<TimelineRow>? = null
    var lastModel: String? = null
    var lastAssistantTurnId: String? = null
    var newTurnSinceAssistant = false
    for (index in rows.indices) {
        val row = rows[index]
        val info = modelDividerRow(row, lastAssistantTurnId)
        if (info.startsNewTurn) newTurnSinceAssistant = true
        if (info.model != null && lastModel != null && info.model != lastModel) {
            val target = result ?: ArrayList<TimelineRow>(rows.size + 1).also {
                it.addAll(rows.subList(0, index))
                result = it
            }
            val divider = TimelineRow.ModelDivider(model = info.model, anchorKey = row.key)
            if (isCrossTurnSwitch(newTurnSinceAssistant, lastAssistantTurnId, info.turnId)) {
                insertModelDividerAfterFooter(target, divider)
            } else {
                target += divider
            }
        }
        if (info.model != null) {
            lastModel = info.model
            newTurnSinceAssistant = false
        }
        if (info.turnId != null) lastAssistantTurnId = info.turnId
        result?.add(row)
    }
    return result ?: rows
}

/** Concatenates cached historical feed rows with freshly built tail
 *  rows, inserting a model-change divider at the boundary when the
 *  first tail assistant model differs from the last historical
 *  assistant model. The cached prefix rows are never modified or
 *  copied; only the new combined list (and optional divider) allocates. */
internal fun mergeFeedRowsWithModelDivider(
    historyRows: List<TimelineRow>,
    tailRows: List<TimelineRow>,
): List<TimelineRow> {
    val lastHistoryIndex = historyRows.indexOfLast { it.assistantModelOrNull() != null }
    val lastModel = if (lastHistoryIndex >= 0) {
        historyRows[lastHistoryIndex].assistantModelOrNull()
    } else {
        null
    }
    val firstTailIndex = tailRows.indexOfFirst { it.assistantModelOrNull() != null }
    val firstTailModel = if (firstTailIndex >= 0) {
        tailRows[firstTailIndex].assistantModelOrNull()
    } else {
        null
    }
    val changedModel = firstTailModel?.takeIf { lastModel != null && it != lastModel }
    return if (changedModel != null && firstTailIndex >= 0) {
        val divider = TimelineRow.ModelDivider(
            model = changedModel,
            anchorKey = tailRows[firstTailIndex].key,
        )
        val lastHistoryTurnId = historyRows.lastOrNull { it.assistantModelOrNull() != null }
            ?.let { row ->
                ((row as? TimelineRow.Entry)?.entry as? ChatTimelineItem.Message)
                    ?.message?.turnId?.takeIf { it.isNotBlank() }
            }
        val firstTailTurnId = ((tailRows[firstTailIndex] as? TimelineRow.Entry)
            ?.entry as? ChatTimelineItem.Message)
            ?.message?.turnId?.takeIf { it.isNotBlank() }
        val sameTurn = lastHistoryTurnId != null &&
            firstTailTurnId != null &&
            lastHistoryTurnId == firstTailTurnId
        val combined = ArrayList<TimelineRow>(historyRows.size + tailRows.size + 1)
        if (sameTurn) {
            combined.addAll(historyRows)
            combined.addAll(tailRows.subList(0, firstTailIndex))
            combined += divider
            combined.addAll(tailRows.subList(firstTailIndex, tailRows.size))
        } else {
            combined.addAll(historyRows)
            combined += divider
            combined.addAll(tailRows)
        }
        combined
    } else {
        historyRows + tailRows
    }
}

/** One timeline entry after consecutive-thinking merging, with the
 *  thinking parts (one stripe segment each) it carries. */
internal data class ThinkingSegment(
    val entry: ChatTimelineItem,
    val thinkingParts: List<String> = emptyList(),
)

internal fun ChatTimelineItem.isCompactionEntry(): Boolean {
    val message = (this as? ChatTimelineItem.Message)?.message ?: return false
    return message.role == "compaction"
}

internal fun ChatTimelineItem.isThinkingOnlyEntry(): Boolean {
    val message = (this as? ChatTimelineItem.Message)?.message ?: return false
    return message.role == "assistant" && message.thinking.isNotBlank() && message.text.isBlank()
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

/** Tool call id carried by a timeline row (a digest tool), or null
 *  for non-tool rows. */
internal fun TimelineRow.toolCallIdOrNull(): String? = when (this) {
    is TimelineRow.DigestTool -> tool.id
    is TimelineRow.Entry -> (entry as? ChatTimelineItem.Tool)?.tool?.id
    else -> null
}

/** Link target for an approval's `call_id`: the turn's actions
 *  digest to expand plus the tool row's stable key. */
internal data class ApprovalScrollTarget(
    val digestTurnKey: String?,
    val rowKey: String,
)

/** Resolves the timeline location for [callId]; null when blank or not
 *  present in [rows] (nothing to expand or scroll to). */
internal fun resolveApprovalScrollTarget(
    rows: List<TimelineRow>,
    callId: String,
): ApprovalScrollTarget? {
    val id = callId.trim()
    return id.takeIf { it.isNotEmpty() }
        ?.let { targetId -> rows.firstOrNull { it.toolCallIdOrNull() == targetId } }
        ?.let { row ->
            ApprovalScrollTarget(
                digestTurnKey = (row as? TimelineRow.DigestTool)?.turnKey,
                rowKey = row.key,
            )
        }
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

/** Step ordinal carried by one projected entry (0 = legacy/synthetic). */
private fun ChatTimelineItem.stepIndexOf(): Int = when (this) {
    is ChatTimelineItem.Message -> message.stepIndex
    is ChatTimelineItem.Tool -> tool.stepIndex
    is ChatTimelineItem.BashResult -> 0
}

/**
 * Merges consecutive thinking-only assistant messages into one entry whose
 * [ChatMessage.thinking] joins the parts with a blank line; the parts list
 * is preserved per segment for per-part rendering (stripes). Non-thinking
 * entries keep their own single thinking part (if any) on their segment.
 * Thinking never merges across a step boundary; entries without a step
 * ordinal (0, synthetic/legacy) attach to the current step and never break it.
 */
internal fun mergeConsecutiveThinking(entries: List<ChatTimelineItem>): List<ThinkingSegment> {
    val out = ArrayList<ThinkingSegment>(entries.size)
    // Thinking-only entries merge into ONE segment per text-delimited,
    // step-delimited phase: tool entries within the same step do not break
    // the merge. The merged segment stays at the first thinking entry's
    // position and keeps growing in place as later thinking-only entries
    // arrive. Assistant or user text breaks the phase (reasoning after an
    // answer is a new phase with its own block).
    val pendingMessages = ArrayList<ChatMessage>()
    var pendingIndex = -1
    var pendingStep = 0
    var currentStep = 0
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
        pendingMessages.clear()
        pendingIndex = -1
        pendingStep = 0
    }
    fun addThinking(message: ChatMessage, step: Int) {
        if (pendingIndex < 0) {
            pendingIndex = out.size
            pendingStep = step
            out += ThinkingSegment(ChatTimelineItem.Message(message), listOf(message.thinking))
        }
        pendingMessages += message
    }
    for (entry in entries) {
        val ownStep = entry.stepIndexOf()
        if (ownStep > 0) currentStep = ownStep
        val effectiveStep = if (ownStep > 0) ownStep else currentStep
        when {
            entry.isThinkingOnlyEntry() -> {
                if (pendingIndex >= 0 && pendingStep != effectiveStep) flushThinkingSegment()
                addThinking((entry as ChatTimelineItem.Message).message, effectiveStep)
            }
            entry is ChatTimelineItem.Tool -> {
                if (pendingIndex >= 0 && pendingStep != effectiveStep) flushThinkingSegment()
                out += ThinkingSegment(entry, emptyList())
            }
            else -> {
                flushThinkingSegment()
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
        // Cache read is a property of the last request only; merging
        // display segments must never sum it.
        cacheRead = messages.last().cacheRead,
        durationMs = sumLong { it.durationMs },
        generationMs = sumLong { it.generationMs },
        tokensPerSecond = null,
        ttftMs = messages.firstNotNullOfOrNull { it.ttftMs },
        cost = sumDouble { it.cost },
        premiumRequests = sumLong { it.premiumRequests },
        stopReason = messages.lastOrNull { it.stopReason != null }?.stopReason,
        errorMessage = messages.lastOrNull { it.errorMessage != null }?.errorMessage,
        turnId = messages.firstOrNull { it.turnId.isNotBlank() }?.turnId.orEmpty(),
        model = messages.firstNotNullOfOrNull { it.model?.takeIf { model -> model.isNotBlank() } },
        attachments = messages.flatMap { it.attachments },
        stepIndex = messages.firstOrNull { it.stepIndex > 0 }?.stepIndex ?: first.stepIndex,
    )
}

/** Splits a flat timeline into per-user-message turn segments. An
 *  absorbed steer journals its user.message into the running turn (same
 *  turnId): it continues the segment instead of splitting a new footer.
 *  Blank ids (legacy/optimistic) split as before. Leading non-user
 *  entries share a leading turn so replayed/legacy timelines still show
 *  their metadata. */
private fun ChatTimelineItem.turnIdOrBlank(): String = when (this) {
    is ChatTimelineItem.Message -> message.turnId
    is ChatTimelineItem.Tool -> tool.turnId
    is ChatTimelineItem.BashResult -> ""
}

private fun startsTurnSegment(
    entry: ChatTimelineItem,
    currentTurnId: String,
    hasCurrent: Boolean,
    currentHasUser: Boolean,
): Boolean {
    val entryTurnId = entry.turnIdOrBlank()
    // A stray turn id on an advisor/tool row inside a leading
    // no-user span must not create a user-less segment.
    val turnChanged = currentHasUser &&
        currentTurnId.isNotBlank() &&
        entryTurnId.isNotBlank() &&
        entryTurnId != currentTurnId
    if (turnChanged) return true
    val startsUserMessage = entry is ChatTimelineItem.Message && entry.message.role == "user"
    return startsUserMessage && hasCurrent &&
        (
            currentTurnId.isBlank() ||
                entryTurnId.isBlank() ||
                entryTurnId != currentTurnId
            )
}

private fun splitTimelineTurns(timeline: List<ChatTimelineItem>): List<List<ChatTimelineItem>> {
    if (timeline.isEmpty()) return emptyList()
    val turns = ArrayList<List<ChatTimelineItem>>()
    var current = ArrayList<ChatTimelineItem>()
    var currentTurnId = ""
    var currentHasUser = false
    for (entry in timeline) {
        if (startsTurnSegment(entry, currentTurnId, current.isNotEmpty(), currentHasUser)) {
            turns += current
            current = ArrayList()
            currentTurnId = ""
            currentHasUser = false
        }
        val entryTurnId = entry.turnIdOrBlank()
        if (entryTurnId.isNotBlank()) currentTurnId = entryTurnId
        if (entry is ChatTimelineItem.Message && entry.message.role == "user") {
            currentHasUser = true
        }
        current += entry
    }
    if (current.isNotEmpty()) turns += current
    return turns
}

/**
 * Splits a flat timeline into [Turn] objects beginning at each user
 * message. A turn's metadata footer summary is populated after its last
 * entry once the turn is inactive. Each turn's [Step]s group entries
 * strictly by `stepIndex`; entries without an ordinal (0, synthetic or
 * legacy) attach to the current step and never break it. Leading
 * non-user entries share a leading turn so replayed/legacy timelines
 * still show their metadata.
 */
internal fun buildTurns(
    timeline: List<ChatTimelineItem>,
    running: Boolean,
    summaries: List<UiTurnSummary> = emptyList(),
): List<Turn> {
    val segments = splitTimelineTurns(timeline)
    if (segments.isEmpty()) return emptyList()
    val summaryByTurnId = summaryIndexByTurnId(summaries)
    return segments.mapIndexed { index, originalTurn ->
        val active = running && index == segments.lastIndex
        buildTurnFromSegment(originalTurn, active, summaryByTurnId)
    }
}

/** First summary per turn id wins (mirrors the former firstOrNull
 *  lookup); the map keeps per-turn lookup O(1) instead of rescanning
 *  summaries for every turn. */
private fun summaryIndexByTurnId(
    summaries: List<UiTurnSummary>,
): Map<String, UiTurnSummary> {
    val summaryByTurnId = HashMap<String, UiTurnSummary>(summaries.size)
    for (summary in summaries) {
        if (summary.turnId !in summaryByTurnId) summaryByTurnId[summary.turnId] = summary
    }
    return summaryByTurnId
}

/** Builds one [Turn] from a user-message-delimited timeline segment.
 *  [active] suppresses its footer summary while the turn streams; a
 *  settled turn looks up the engine summary by its resolved turn id. */
private fun buildTurnFromSegment(
    originalTurn: List<ChatTimelineItem>,
    active: Boolean,
    summaryByTurnId: Map<String, UiTurnSummary>,
): Turn {
    val turn = coalesceConsecutiveTodoTools(originalTurn)
    val userEntryIndex = turn.indexOfFirst {
        it is ChatTimelineItem.Message && it.message.role == "user"
    }
    val userMessage = (turn.getOrNull(userEntryIndex) as? ChatTimelineItem.Message)?.message
    val stepEntries = if (userEntryIndex >= 0) {
        turn.filterIndexed { entryIndex, _ -> entryIndex != userEntryIndex }
    } else {
        turn
    }
    val userTurnId = userMessage?.turnId.orEmpty()
    val turnId = userTurnId.takeIf { it.isNotBlank() }
        ?: turn.firstNotNullOfOrNull { entry ->
            (entry as? ChatTimelineItem.Message)?.message?.turnId?.takeIf { it.isNotBlank() }
        }.orEmpty()
    val backend = if (active) {
        null
    } else {
        turnId.takeIf { it.isNotBlank() }?.let { summaryByTurnId[it] }
    }
    val summary = if (active) null else summarizeTurn(turn, backend)
    return Turn(
        turnId = turnId,
        userMessage = userMessage,
        steps = groupSteps(turnId, stepEntries),
        summary = summary,
    )
}

/** Strict step-key grouping within one turn: every positive `stepIndex`
 *  is its own [Step]; entries without one attach to the current step. */
private fun groupSteps(turnId: String, entries: List<ChatTimelineItem>): List<Step> {
    if (entries.isEmpty()) return emptyList()
    val byStep = LinkedHashMap<Int, MutableList<ChatTimelineItem>>()
    var currentStep = 0
    for (entry in entries) {
        val ownStep = entry.stepIndexOf()
        if (ownStep > 0) currentStep = ownStep
        val effectiveStep = if (ownStep > 0) ownStep else currentStep
        byStep.getOrPut(effectiveStep) { ArrayList() } += entry
    }
    return byStep.map { (stepIndex, items) ->
        Step(index = stepIndex, items = items, turnId = turnId)
    }
}

/**
 * Derives flat feed rows from projected [turns]. Tools form an
 * actions digest per contiguous run within one turn: a
 * [TimelineRow.TurnDigestHeader] plus its [TimelineRow.DigestTool]
 * rows appear where the run started, while a lone tool stays a
 * standalone [TimelineRow.Entry] card. Runs never merge across
 * assistant text, thinking entries, compaction notices or turn
 * boundaries, so each turn's tools stay in its own segment and
 * messages keep chronological order around them. Every model request
 * step (assistant call/response) owns one footer: parallel tool calls
 * of one request share it, while separate sequential requests are
 * separated by their own footers (the latest active step waits until
 * the turn settles).
 */
internal fun buildTimelineRows(
    turns: List<Turn>,
    running: Boolean,
): List<TimelineRow> {
    if (turns.isEmpty()) return emptyList()
    val rows = ArrayList<TimelineRow>()
    turns.forEachIndexed { turnIndex, turn ->
        val active = running && turnIndex == turns.lastIndex
        val onlyStep = turn.steps.size == 1
        val mergedByStep = turn.steps.map { step ->
            step to mergeConsecutiveThinking(step.items)
        }
        turn.userMessage?.let { message ->
            rows += TimelineRow.Entry(ChatTimelineItem.Message(message))
        }
        // Mid-turn compaction notices stay at their chronological position;
        // only notices trailing every non-compaction entry of the turn defer
        // past the last step footer (so the footer closes the request before
        // the change).
        val mergedEntries = mergedByStep.flatMap { (_, merged) -> merged }
        val trailingStart = mergedEntries.indexOfLast { !it.entry.isCompactionEntry() } + 1
        var seenEntries = 0
        var pendingRun = ArrayList<Pair<ChatTimelineItem.Tool, List<String>>>()
        var currentHeaderSummary: ChatTurnSummary? = null
        fun flushRun() {
            if (pendingRun.isEmpty()) return
            if (pendingRun.size == 1) {
                val (entry, parts) = pendingRun.single()
                rows += TimelineRow.Entry(entry, thinkingParts = parts)
            } else {
                val tools = pendingRun.map { it.first.tool }
                val runKey = tools.first().id
                rows += TimelineRow.TurnDigestHeader(
                    turnKey = runKey,
                    summary = currentHeaderSummary ?: ChatTurnSummary(),
                    tools = tools,
                )
                tools.forEach { tool ->
                    rows += TimelineRow.DigestTool(turnKey = runKey, tool = tool)
                }
            }
            pendingRun = ArrayList()
        }
        mergedByStep.forEachIndexed { stepIndex, (step, merged) ->
            val lastStep = stepIndex == turn.steps.lastIndex
            val stepSummary = if (onlyStep) {
                turn.summary ?: summarizeTurn(step.items)
            } else {
                summarizeTurn(step.items)
            }
            val footerSummary = (stepSummary ?: ChatTurnSummary(turnId = turn.turnId))
                .copy(turnId = turn.turnId)
            currentHeaderSummary = footerSummary
            merged.forEach { segment ->
                val entry = segment.entry
                val parts = segment.thinkingParts
                val position = seenEntries++
                when {
                    entry.isCompactionEntry() -> {
                        flushRun()
                        if (position < trailingStart) {
                            rows += TimelineRow.Entry(entry)
                        }
                    }
                    entry is ChatTimelineItem.Tool ->
                        pendingRun.add(entry to parts)
                    else -> {
                        flushRun()
                        if (!entry.isBlankAssistantEmission(parts)) {
                            rows += TimelineRow.Entry(entry, thinkingParts = parts)
                        }
                    }
                }
            }
            flushRun()
            val emitFooter = !(active && lastStep) &&
                (onlyStep || step.hasStepRequest())
            appendStepFooter(rows, step, footerSummary, emitFooter)
        }
        // Trailing compaction notices follow the last step footer so the
        // reader sees "request finished -> compaction -> next".
        mergedEntries.drop(trailingStart).forEach { segment ->
            rows += TimelineRow.Entry(segment.entry)
        }
    }
    return insertModelDividers(rows)
}

private fun appendStepFooter(
    rows: MutableList<TimelineRow>,
    step: Step,
    summary: ChatTurnSummary,
    emit: Boolean,
) {
    if (!emit) return
    val lastEntryKey = step.items.lastOrNull { !it.isCompactionEntry() }?.key ?: step.key
    rows += TimelineRow.TurnFooter(
        lastEntryKey,
        summary,
        tools = step.items.filterIsInstance<ChatTimelineItem.Tool>().map { it.tool },
    )
}

/** Any step that owns model/tool work (even when the model returned
 *  tool calls with no visible assistant text) closes with its footer. */
private fun Step.hasStepRequest(): Boolean = items.any { entry ->
    when (entry) {
        is ChatTimelineItem.Tool -> true
        is ChatTimelineItem.Message -> entry.message.role == "user" ||
            entry.message.isAssistantTurnMessage()
        else -> false
    }
}

/**
 * Flat-timeline entry point: projects [timeline] into turns and derives
 * the rows from them (single grouping implementation for both).
 */
internal fun buildTimelineRows(
    timeline: List<ChatTimelineItem>,
    running: Boolean,
    summaries: List<UiTurnSummary> = emptyList(),
): List<TimelineRow> = buildTimelineRows(
    buildTurns(timeline, running, summaries),
    running,
)

/**
 * Assistant rows with no text, no thinking, no parts, no attachments,
 * and no error carry nothing to render: skip them at emission so no
 * empty gap appears between the digest and the next card. Entry
 * indices and tool-run computation stay untouched (skip is emission
 * only, like swallowed digest tools).
 */
private fun ChatTimelineItem.isBlankAssistantEmission(thinkingParts: List<String>): Boolean {
    val message = (this as? ChatTimelineItem.Message)?.message ?: return false
    return message.isAssistantTurnMessage() &&
        message.text.isBlank() &&
        message.thinking.isBlank() &&
        thinkingParts.isEmpty() &&
        message.attachments.isEmpty() &&
        message.errorMessage == null
}

private fun isTodoToolEntry(entry: ChatTimelineItem): Boolean =
    entry is ChatTimelineItem.Tool && entry.tool.name.equals("todo", ignoreCase = true)

/**
 * Collapses consecutive todo tool rows within one step to the
 * latest state only: intermediate snapshots (0/3, 1/3, 2/3) must
 * not spam the feed/actions group. Thinking-only entries do not
 * break a tool run, so they are transparent
 * here too; any other entry or a step boundary starts a new run. The
 * kept entry carries the LATEST todo's content/status but the FIRST
 * todo's tool id: expansion state is keyed by tool id
 * (`expandedDigestKeys` holds the first todo's id; a digest
 * header's `turnKey` is its first tool's id), so re-id-ing to the
 * latest would collapse a group the user already expanded the moment
 * the next todo lands. Returns [entries] itself when nothing is
 * coalesced.
 */
private fun coalesceConsecutiveTodoTools(
    entries: List<ChatTimelineItem>,
): List<ChatTimelineItem> {
    val removed = BooleanArray(entries.size)
    val anchoredIdByKeptIndex = HashMap<Int, String>()
    var pendingTodoIndex = -1
    var pendingTodoStep = -1
    var firstTodoId: String? = null
    var currentStep = 0
    var anyRemoved = false
    entries.forEachIndexed { index, entry ->
        val ownStep = entry.stepIndexOf()
        if (ownStep > 0) currentStep = ownStep
        val effectiveStep = if (ownStep > 0) ownStep else currentStep
        when {
            isTodoToolEntry(entry) -> {
                if (pendingTodoIndex >= 0 && pendingTodoStep != effectiveStep) {
                    pendingTodoIndex = -1
                    firstTodoId = null
                }
                val toolId = (entry as ChatTimelineItem.Tool).tool.id
                if (pendingTodoIndex >= 0) {
                    removed[pendingTodoIndex] = true
                    anyRemoved = true
                    anchoredIdByKeptIndex[index] = firstTodoId ?: toolId
                } else {
                    firstTodoId = toolId
                }
                pendingTodoIndex = index
                pendingTodoStep = effectiveStep
            }
            entry.isThinkingOnlyEntry() -> {
                if (pendingTodoIndex >= 0 && pendingTodoStep != effectiveStep) {
                    pendingTodoIndex = -1
                    pendingTodoStep = -1
                    firstTodoId = null
                }
            }
            else -> {
                pendingTodoIndex = -1
                pendingTodoStep = -1
                firstTodoId = null
            }
        }
    }
    return if (!anyRemoved) {
        entries
    } else {
        entries.mapIndexedNotNull { index, entry ->
            val anchoredId = anchoredIdByKeptIndex[index]
            when {
                removed[index] -> null
                anchoredId != null && entry is ChatTimelineItem.Tool ->
                    entry.copy(tool = entry.tool.copy(id = anchoredId))
                else -> entry
            }
        }
    }
}

private fun summarizeTurn(entries: List<ChatTimelineItem>, backend: UiTurnSummary? = null): ChatTurnSummary? {
    var startedAt: Long? = null
    var finishedAt: Long? = null
    var hasAssistant = false
    var assistantRequests = 0
    var hasFailed = false
    var hasCancelled = false
    var hasInterrupted = false
    var tokensIn: Long? = null
    var tokensOut: Long? = null
    var lastRequestTokensIn: Long? = null
    var lastRequestTokensOut: Long? = null
    var lastRequestCacheRead: Long? = null
    var lastRequestDurationMs: Long? = null
    var lastRequestGenerationMs: Long? = null
    var requestDurationMs: Long? = null
    var generationMs: Long? = null
    var timedTokensOut: Long? = null
    var timedGenerationMs: Long? = null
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
                        if (message.customType == INTERRUPTED_NOTICE_TYPE) {
                            hasInterrupted = true
                        } else {
                            hasCancelled = true
                        }
                    }
                    message.isAssistantTurnMessage() -> {
                        hasAssistant = true
                        assistantRequests++
                        if (message.errorMessage != null || message.stopReason == "error") {
                            hasFailed = true
                        }
                        message.tokensIn?.let { tokensIn = (tokensIn ?: 0L) + it }
                        message.tokensOut?.let { tokensOut = (tokensOut ?: 0L) + it }
                        // Last request wins even when it reported no
                        // usage: a previous request's numbers or the
                        // engine aggregate must not stand in for it.
                        lastRequestTokensIn = message.tokensIn
                        lastRequestTokensOut = message.tokensOut
                        lastRequestCacheRead = message.cacheRead
                        lastRequestDurationMs = message.durationMs
                        lastRequestGenerationMs = message.generationMs
                        message.durationMs?.let { requestDurationMs = (requestDurationMs ?: 0L) + it }
                        message.generationMs?.let { span ->
                            generationMs = (generationMs ?: 0L) + span
                            timedGenerationMs = (timedGenerationMs ?: 0L) + span
                            message.tokensOut?.let { tokens ->
                                timedTokensOut = (timedTokensOut ?: 0L) + tokens
                            }
                        }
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
    // Engine TurnSummary is authoritative whenever present and settled
    // (status != "open"): timestamps, status outcome and usage are used
    // verbatim — no local max() — because the engine folds the same
    // journal including synthetic/compaction rows, and a snapshot-time
    // partial must not be blended with a differently-scoped local sum.
    // Only `hasAssistant` stays local (derived from projected bubbles).
    // The footer describes one model request, not a sum over the
    // turn's tool loop: mixing summed uncached input with the last
    // request's cache-read showed ~5k input and ~5k cache at once.
    // Single-request turns still use the authoritative backend summary;
    // multi-step turns use the last assistant request's metrics (engine
    // summary only covers fields that request did not report). The
    // journaled TurnSummary keeps its aggregate usage for session stats.
    // Multi-step means multiple LLM requests (assistant usage steps),
    // never the turn's tool-call count: one assistant step may execute
    // many tools, while each assistant message is one request.
    val multiStep = assistantRequests > 1
    // Timed throughput needs both numerator and span from the same
    // request; a half-reported pair must not suppress the legacy path.
    val lastTimedTokensOut = if (lastRequestGenerationMs != null && lastRequestTokensOut != null) {
        lastRequestTokensOut
    } else {
        null
    }
    val lastTimedGenerationMs = if (lastTimedTokensOut != null) lastRequestGenerationMs else null
    val engine = backend?.takeIf { it.status != "open" }
    return when {
        engine != null -> ChatTurnSummary(
            turnId = engine.turnId,
            startedAt = engine.startedAt,
            finishedAt = engine.finishedAt,
            hasAssistant = hasAssistant,
            tokensIn = if (multiStep) lastRequestTokensIn else engine.tokensIn,
            tokensOut = if (multiStep) lastRequestTokensOut else engine.tokensOut,
            // Cache read always describes the last single LLM request,
            // never the engine's cross-step aggregate.
            cacheRead = lastRequestCacheRead,
            // Summed durations/speeds never describe one request; when
            // the final request omitted timing, leave speed hidden.
            requestDurationMs = if (multiStep) lastRequestDurationMs else engine.durationMs,
            generationMs = if (multiStep) lastRequestGenerationMs else engine.generationMs,
            timedTokensOut = if (multiStep) lastTimedTokensOut else timedTokensOut,
            timedGenerationMs = if (multiStep) lastTimedGenerationMs else timedGenerationMs,
            cost = engine.cost,
            premiumRequests = engine.premiumRequests,
            outcome = outcomeForStatus(engine.status)
                ?: localOutcome(hasFailed, hasInterrupted, hasCancelled),
        )
        // Legacy fallback (no engine summary, or an unsettled "open" row):
        // derive everything from the projected timeline.
        !hasAssistant && startedAt == null && finishedAt == null -> null
        else -> ChatTurnSummary(
            turnId = backend?.turnId.orEmpty(),
            startedAt = startedAt,
            finishedAt = finishedAt,
            hasAssistant = hasAssistant,
            tokensIn = if (multiStep) lastRequestTokensIn else tokensIn,
            tokensOut = if (multiStep) lastRequestTokensOut else tokensOut,
            cacheRead = lastRequestCacheRead,
            requestDurationMs = if (multiStep) lastRequestDurationMs else requestDurationMs,
            generationMs = if (multiStep) lastRequestGenerationMs else generationMs,
            timedTokensOut = if (multiStep) lastTimedTokensOut else timedTokensOut,
            timedGenerationMs = if (multiStep) lastTimedGenerationMs else timedGenerationMs,
            cost = cost,
            premiumRequests = premiumRequests,
            outcome = localOutcome(hasFailed, hasInterrupted, hasCancelled),
        )
    }
}

private fun outcomeForStatus(status: String): ChatTurnOutcome? = when (status) {
    "completed" -> ChatTurnOutcome.Completed
    "failed" -> ChatTurnOutcome.Failed
    "cancelled" -> ChatTurnOutcome.Cancelled
    "interrupted" -> ChatTurnOutcome.Interrupted
    else -> null
}

private fun localOutcome(
    hasFailed: Boolean,
    hasInterrupted: Boolean,
    hasCancelled: Boolean,
): ChatTurnOutcome = when {
    hasFailed -> ChatTurnOutcome.Failed
    hasInterrupted -> ChatTurnOutcome.Interrupted
    hasCancelled -> ChatTurnOutcome.Cancelled
    else -> ChatTurnOutcome.Completed
}

private fun isBlankAssistantAttempt(
    role: String,
    text: String,
    thinking: String,
    hasUsage: Boolean,
    hasToolCalls: Boolean,
): Boolean {
    if (role != "assistant" || text.isNotEmpty() || thinking.isNotEmpty()) return false
    return !hasUsage && !hasToolCalls
}

private fun ChatMessage.isAssistantTurnMessage(): Boolean =
    role != "user" && role != "status" && role != "cancel" && role != "compaction"

private val SUBAGENT_PROGRESS_PREFIX = Regex("""^\[[0-9a-fA-F]{6,}\]\s*""")

/** Replaces the engine's `[short-id] ` prefix on subagent progress lines
 *  with the local arrival time, so the streaming task window shows when
 *  each child tool line arrived instead of an opaque session hash. */
internal fun formatSubagentProgressLines(text: String, timeMs: Long): String {
    if (!SUBAGENT_PROGRESS_PREFIX.containsMatchIn(text)) return text
    val trailingNewline = text.endsWith("\n")
    val formatter = DateTimeFormatter.ofPattern("HH:mm:ss")
        .withZone(ZoneId.systemDefault())
    val label = formatter.format(Instant.ofEpochMilli(timeMs))
    val out = text.lineSequence().joinToString("\n") { line ->
        if (SUBAGENT_PROGRESS_PREFIX.containsMatchIn(line)) {
            line.replaceFirst(SUBAGENT_PROGRESS_PREFIX, "[$label] ")
        } else {
            line
        }
    }
    return if (trailingNewline) "$out\n" else out
}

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
