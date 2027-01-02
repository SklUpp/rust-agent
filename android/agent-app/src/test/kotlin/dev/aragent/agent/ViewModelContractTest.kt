package dev.aragent.agent

import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatTimelineItem
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.UUID

/**
 * Characterization tests pinning CURRENT AgentChatViewModel behavior
 * (extracted pure helpers, behavior-identical moves) before the
 * Phase 2/3 contract changes. Each test names the VM lines it pins.
 */
class ViewModelContractTest {

    @Test
    fun drillContextRejectsBlankOrSelfParent() {
        assertNull(drillContext(null, "s-sub-1", "explorer"))
        assertNull(drillContext("", "s-sub-1", "explorer"))
        assertNull(drillContext("s-sub-1", "s-sub-1", "explorer"))
        assertEquals(
            DrillInContext(parentId = "s-parent", childId = "s-sub-1", roleLabel = "explorer"),
            drillContext("s-parent", "s-sub-1", "explorer"),
        )
    }

    @Test
    fun drillStackAfterPopReturnsParentContextAndRemainder() {
        val first = DrillInContext("s-root", "s-sub-a", "explorer")
        val second = DrillInContext("s-sub-a", "s-sub-b", "reviewer")
        val (remaining, popped) = drillStackAfterPop(listOf(first, second))
        assertEquals(listOf(first), remaining)
        assertEquals(second, popped)
        val (emptyRemaining, emptyPopped) = drillStackAfterPop(emptyList())
        assertTrue(emptyRemaining.isEmpty())
        assertNull(emptyPopped)
    }

    @Test
    fun shedDetailsJsonKeepsOnlyChildSessionId() {
        val taskDetails = """{"child_session_id":"s-sub-abc123","status":"completed"}"""
        assertEquals("""{"child_session_id":"s-sub-abc123"}""", shedDetailsJson(taskDetails))
        assertEquals("", shedDetailsJson("""{"quality":"high"}"""))
        assertEquals("", shedDetailsJson(""))
    }

    private fun obj(raw: String) = Json.parseToJsonElement(raw).jsonObject

    // Fixture 1 — interrupted snapshot tool row (finished=false).
    // Pins snapshotToolRun unfinished branch.
    @Test
    fun interruptedSnapshotToolRowBecomesCancelledPlaceholder() {
        val tool = snapshotToolRun(
            TimelineItem.Tool(
                seq = 1, ts = 111, turnId = "t", callId = "c1", name = "bash",
                ok = false, finished = false,
            ),
        )

        assertNotNull(tool)
        assertEquals("c1", tool!!.id)
        assertEquals("bash", tool.name)
        assertFalse(tool.running)
        assertTrue(tool.isError)
        assertEquals("", tool.output)
        assertEquals("Cancelled", tool.errorCode)
        assertEquals("t", tool.turnId)
        assertEquals(0, tool.stepIndex)
        assertEquals(111L, tool.startedAt)
        assertEquals(111L, tool.finishedAt)
        assertEquals(111L, tool.createdAt)
        assertFalse(tool.truncated)
    }

    @Test
    fun interruptedSnapshotToolRowUsesCallTsForAllInstants() {
        val tool = snapshotToolRun(
            TimelineItem.Tool(
                seq = 1, ts = 111, turnId = "t", callId = "c1", name = "bash",
                ok = false, finished = false,
            ),
        )

        assertNotNull(tool)
        assertEquals(111L, tool!!.createdAt)
        assertEquals(111L, tool.startedAt)
        assertEquals(111L, tool.finishedAt)
    }

    // Fixture 3 — result-only snapshot tool row carries no name.
    // Pins the `?: "tool"` name fallback in snapshotToolRun.
    @Test
    fun resultOnlySnapshotToolRowDefaultsNameToTool() {
        val tool = snapshotToolRun(
            TimelineItem.Tool(
                seq = 1, ts = 222, turnId = "t", callId = "c2", name = "",
                content = "done", ok = true, finished = true,
            ),
        )

        assertNotNull(tool)
        assertEquals("tool", tool!!.name)
        assertFalse(tool.running)
        assertFalse(tool.isError)
        assertEquals("done", tool.output)
        assertEquals("tool", tool.argsSummary)
        assertEquals(222L, tool.startedAt)
        assertEquals(222L, tool.finishedAt)
    }

    @Test
    fun blankSnapshotToolNameAlsoDefaultsToToolAndBlankCallIdIsDropped() {
        val blankName = snapshotToolRun(
            TimelineItem.Tool(
                seq = 1, ts = 1, turnId = "t", callId = "c3", name = "  ",
                ok = true, finished = true,
            ),
        )
        assertEquals("tool", blankName!!.name)

        val dropped = snapshotToolRun(
            TimelineItem.Tool(
                seq = 1, ts = 1, turnId = "t", callId = "  ", name = "bash",
                ok = false, finished = false,
            ),
        )
        assertNull(dropped)
    }

    // Pins snapshotToolRun details passthrough for every non-null
    // JsonElement (object, array, primitive); only JsonNull/absent
    // collapse to the empty string.
    @Test
    fun finishedSnapshotToolRowPreservesNonObjectDetailsVerbatim() {
        val arrayDetails = snapshotToolRun(
            TimelineItem.Tool(
                seq = 1, ts = 10, turnId = "t", callId = "c4", name = "bash",
                ok = true, finished = true,
                details = Json.parseToJsonElement("""[{"a":1}]"""),
            ),
        )
        assertEquals("""[{"a":1}]""", arrayDetails!!.detailsJson)

        val primitiveDetails = snapshotToolRun(
            TimelineItem.Tool(
                seq = 1, ts = 10, turnId = "t", callId = "c5", name = "bash",
                ok = true, finished = true,
                details = JsonPrimitive("raw"),
            ),
        )
        assertEquals("\"raw\"", primitiveDetails!!.detailsJson)

        val objectDetails = snapshotToolRun(
            TimelineItem.Tool(
                seq = 1, ts = 10, turnId = "t", callId = "c6", name = "bash",
                ok = true, finished = true,
                details = obj("""{"x":1}"""),
            ),
        )
        assertEquals("""{"x":1}""", objectDetails!!.detailsJson)

        val nullDetails = snapshotToolRun(
            TimelineItem.Tool(
                seq = 1, ts = 10, turnId = "t", callId = "c7", name = "bash",
                ok = true, finished = true,
                details = JsonNull,
            ),
        )
        assertEquals("", nullDetails!!.detailsJson)

        val absentDetails = snapshotToolRun(
            TimelineItem.Tool(
                seq = 1, ts = 10, turnId = "t", callId = "c8", name = "bash",
                ok = true, finished = true,
                details = null,
            ),
        )
        assertEquals("", absentDetails!!.detailsJson)
    }

    // Fixture 2 — assistant.delta without an existing message id.
    // Pins appendedAssistantDelta id generation.
    @Test
    fun assistantDeltaWithoutIdGeneratesUuidShapedStreamingBubble() {
        val (timeline, id) = appendedAssistantDelta(
            timeline = emptyList(),
            existingId = null,
            delta = "hello",
            fallbackTs = 4242L,
        )

        assertTrue(id.isNotBlank())
        assertEquals(id, UUID.fromString(id).toString())
        assertEquals(1, timeline.size)
        val message = (timeline.single() as ChatTimelineItem.Message).message
        assertEquals(id, message.id)
        assertEquals("assistant", message.role)
        assertEquals("hello", message.text)
        assertTrue(message.streaming)
        assertEquals(4242L, message.createdAt)
    }

    @Test
    fun assistantDeltaWithoutIdGeneratesDistinctIdsAcrossCalls() {
        val first = appendedAssistantDelta(emptyList(), null, "a", fallbackTs = 1L).second
        val second = appendedAssistantDelta(emptyList(), null, "b", fallbackTs = 1L).second

        assertFalse(first == second)
    }

    @Test
    fun assistantDeltaWithExistingIdAppendsWithoutGenerating() {
        val existing = ChatTimelineItem.Message(
            ChatMessage(id = "m1", role = "assistant", text = "he", createdAt = 10L),
        )
        val (timeline, id) = appendedAssistantDelta(
            timeline = listOf(existing),
            existingId = "m1",
            delta = "llo",
            fallbackTs = 20L,
            newId = { error("must not generate an id for an existing bubble") },
        )

        assertEquals("m1", id)
        val message = (timeline.single() as ChatTimelineItem.Message).message
        assertEquals("hello", message.text)
        assertTrue(message.streaming)
        assertEquals(10L, message.createdAt)
    }

    @Test
    fun assistantDeltaWithMissingExistingIdLeavesTimelineUnchanged() {
        val (timeline, id) = appendedAssistantDelta(
            timeline = emptyList(),
            existingId = "gone",
            delta = "x",
            fallbackTs = 1L,
        )

        assertEquals("gone", id)
        assertTrue(timeline.isEmpty())
    }

    // Fixture 4 — live tool.result with no prior tool.started/row.
    // Pins orphanToolResultRun.
    @Test
    fun orphanToolResultHasNoStartAndCreatedEqualsFinishedAtEventTs() {
        val tool = orphanToolResultRun(
            callId = "c9",
            knownName = null,
            knownArgs = "",
            ok = true,
            truncated = false,
            text = "out",
            errorCode = "",
            detailsJson = "",
            editContextBefore = "",
            editContextAfter = "",
            ts = 777L,
            fallbackTs = 999L,
        )

        assertEquals("c9", tool.id)
        assertEquals("tool", tool.name)
        assertFalse(tool.running)
        assertFalse(tool.isError)
        assertEquals("out", tool.output)
        assertNull(tool.startedAt)
        assertEquals(777L, tool.createdAt)
        assertEquals(777L, tool.finishedAt)
    }

    @Test
    fun orphanToolResultWithoutTsUsesFallbackForBothCreatedAndFinished() {
        val tool = orphanToolResultRun(
            callId = "c9",
            knownName = null,
            knownArgs = "",
            ok = false,
            truncated = true,
            text = "boom",
            errorCode = "Denied",
            detailsJson = "{}",
            editContextBefore = "before",
            editContextAfter = "after",
            ts = null,
            fallbackTs = 999L,
        )

        assertNull(tool.startedAt)
        assertEquals(999L, tool.createdAt)
        assertEquals(999L, tool.finishedAt)
        assertTrue(tool.isError)
        assertTrue(tool.truncated)
        assertEquals("Denied", tool.errorCode)
        assertEquals("{}", tool.detailsJson)
        assertEquals("before", tool.editContextBefore)
        assertEquals("after", tool.editContextAfter)
    }

    @Test
    fun orphanToolResultUsesKnownNameAndArgsWhenPresent() {
        val tool = orphanToolResultRun(
            callId = "c10",
            knownName = "read",
            knownArgs = "{}",
            ok = true,
            truncated = false,
            text = "ok",
            errorCode = "",
            detailsJson = "",
            editContextBefore = "",
            editContextAfter = "",
            ts = 5L,
            fallbackTs = 9L,
        )

        assertEquals("read", tool.name)
        assertEquals("{}", tool.args)
        assertEquals("{}", tool.argsSummary)
    }

    @Test
    fun finishedSnapshotToolRowPropagatesEngineDuration() {
        val tool = snapshotToolRun(
            TimelineItem.Tool(
                seq = 1, ts = 1_000, turnId = "t", callId = "c9", name = "bash",
                content = "done", ok = true, finished = true,
                finishedAt = 2_000, durationMs = 250,
            ),
        )

        assertNotNull(tool)
        assertEquals(250L, tool!!.durationMs)
        assertEquals(2_000L, tool.finishedAt)
        // Start derives from the engine duration, not the call-site ts.
        assertEquals(1_750L, tool.startedAt)
        assertEquals(1_000L, tool.createdAt)
    }

    @Test
    fun orphanToolResultPropagatesEngineDuration() {
        val tool = orphanToolResultRun(
            callId = "c10", knownName = "bash", knownArgs = "",
            ok = true, truncated = false, text = "done", errorCode = "",
            detailsJson = "", editContextBefore = "", editContextAfter = "",
            ts = 5_000L, fallbackTs = 9L, durationMs = 400L,
        )

        assertEquals(400L, tool.durationMs)
        assertEquals(4_600L, tool.startedAt)
        assertEquals(5_000L, tool.finishedAt)
    }

    // Fixture 5 — assistant.message finalization. Pins the DTO-
    // authoritative model/usage mapping in both creation branches
    // (assistantChatMessage) and the existing streaming-message
    // branch (ChatMessage.withFinalAssistantMessage). Snake_case
    // usage spellings are pinned at the DTO decoder in
    // ProtocolEventDecoderTest.
    private fun assistantMessageDto(
        model: String?,
        usage: ModelUsage? = null,
        stepIndex: Int = 0,
    ): AgentEvent.AssistantMessage = AgentEvent.AssistantMessage(
        sessionId = "s1",
        seq = 7L,
        ts = 100L,
        turnId = "t1",
        text = "hi",
        reasoning = "think",
        usage = usage,
        model = model,
        stepIndex = stepIndex,
    )

    @Test
    fun assistantChatMessageSetsModelAndUsageFromDto() {
        val usage = ModelUsage(
            inputTokens = 10L,
            ttftMs = 5L,
            durationMs = 50L,
            cost = 0.25,
            premiumRequests = 2L,
        )
        val message = assistantChatMessage(
            id = "m1",
            decoded = assistantMessageDto(model = "gpt-x", usage = usage, stepIndex = 2),
            usage = usage.toAssistantUsage(),
            fallbackTs = 999L,
        )

        assertEquals("gpt-x", message.model)
        assertFalse(message.streaming)
        assertEquals("hi", message.text)
        assertEquals("think", message.thinking)
        assertEquals(10L, message.tokensIn)
        assertEquals(5L, message.ttftMs)
        assertEquals(50L, message.durationMs)
        assertEquals(0.25, message.cost!!, 0.0)
        assertEquals(2L, message.premiumRequests)
        assertEquals(100L, message.createdAt)
        assertEquals(7L, message.seq)
        assertEquals("t1", message.turnId)
        assertEquals(2, message.stepIndex)
        // Blank/absent event model creates a model-less bubble.
        val blank = assistantChatMessage(
            id = "m2",
            decoded = assistantMessageDto(model = " "),
            usage = null,
            fallbackTs = 999L,
        )
        assertNull(blank.model)
        assertNull(assistantChatMessage("m3", assistantMessageDto(null), null, 999L).model)
    }

    @Test
    fun finalizedStreamingMessageOverwritesModelFromDto() {
        val streaming = ChatMessage(
            id = "m0",
            role = "assistant",
            text = "hel",
            thinking = "th",
            streaming = true,
            tokensIn = 99L,
            model = "old-model",
            createdAt = 50L,
            seq = 3L,
            turnId = "t1",
        )
        val usage = ModelUsage(outputTokens = 3L)

        val finalized = streaming.withFinalAssistantMessage(
            decoded = assistantMessageDto(model = "new-model", usage = usage, stepIndex = 3),
            usage = usage.toAssistantUsage(),
            fallbackTs = 999L,
        )

        assertEquals("new-model", finalized.model)
        assertFalse(finalized.streaming)
        assertEquals("hi", finalized.text)
        assertEquals("think", finalized.thinking)
        // Reported usage wins; unreported fields keep bubble values.
        assertEquals(3L, finalized.tokensOut)
        assertEquals(99L, finalized.tokensIn)
        assertEquals(100L, finalized.createdAt)
        assertEquals(7L, finalized.seq)
        assertEquals(3, finalized.stepIndex)
    }

    @Test
    fun orphanToolResultCarriesStepIndex() {
        val tool = orphanToolResultRun(
            callId = "c1",
            knownName = "read",
            knownArgs = "{}",
            ok = true,
            truncated = false,
            text = "ok",
            errorCode = "",
            detailsJson = "",
            editContextBefore = "",
            editContextAfter = "",
            ts = 100L,
            fallbackTs = 999L,
            stepIndex = 3,
        )
        assertEquals(3, tool.stepIndex)
    }

    @Test
    fun finalizedStreamingMessageKeepsModelWhenDtoModelAbsent() {
        val streaming = ChatMessage(
            id = "m0",
            role = "assistant",
            text = "hel",
            streaming = true,
            model = "old-model",
            createdAt = 50L,
            seq = 3L,
        )

        val finalized = streaming.withFinalAssistantMessage(
            decoded = assistantMessageDto(model = null),
            usage = null,
            fallbackTs = 999L,
        )

        assertEquals("old-model", finalized.model)
        assertEquals("t1", finalized.turnId)
        assertEquals(100L, finalized.createdAt)
        // Blank event model also preserves the existing model.
        val blankModel = streaming.withFinalAssistantMessage(
            decoded = assistantMessageDto(model = " "),
            usage = null,
            fallbackTs = 999L,
        )
        assertEquals("old-model", blankModel.model)
    }

    // Fixture — bridge.overflow wire marker (crates/aragent-android
    // bridge.rs): ephemeral, no seq/session. Pins that the marker is
    // detected and stripped before applyEvents (never rendered or
    // watermarked); the poll loop resyncs instead.
    @Test
    fun bridgeOverflowMarkerIsDetectedAndStripped() {
        val marker = obj("""{"v":1,"kind":"event","type":"bridge.overflow","dropped":3,"ts":123}""")
        val delta = obj("""{"type":"assistant.delta","text":"hi"}""")
        val resultEvent = obj("""{"type":"tool.result","seq":7}""")

        assertTrue(isBridgeOverflowEvent(marker))
        assertFalse(isBridgeOverflowEvent(delta))
        assertFalse(isBridgeOverflowEvent(resultEvent))

        val (live, stripped) = stripBridgeOverflowMarkers(listOf(delta, marker, resultEvent))
        assertTrue(stripped)
        assertEquals(listOf(delta, resultEvent), live)
    }

    @Test
    fun markerFreeBatchPassesThroughUnchanged() {
        val events =
            listOf(
                obj("""{"type":"assistant.delta","text":"hi"}"""),
                obj("""{"type":"tool.result","seq":7}"""),
            )

        val (live, stripped) = stripBridgeOverflowMarkers(events)

        assertFalse(stripped)
        assertEquals(events, live)
    }

    // Pins the stale-running probe gate on the typed
    // SessionStatusResult: a plain running=false is NOT stale
    // confirmation — only an active+matched running=false is
    // (sessionStatusConfirmsStale). Mismatch/no-active and an
    // unanswered actor stay inconclusive; malformed wire shapes
    // (string-typed booleans, missing fields) fail DTO decoding
    // upstream and are pinned in ProtocolDtosTest.
    @Test
    fun sessionStatusConfirmsStaleOnlyForActiveMatchedIdle() {
        // Idle active actor for the probed session: stale confirmed.
        assertTrue(
            sessionStatusConfirmsStale(
                SessionStatusResult(running = false, turnId = null, active = true, matched = true),
            ),
        )
        // Running matched actor: live, never stale.
        assertFalse(
            sessionStatusConfirmsStale(
                SessionStatusResult(running = true, turnId = "t1", active = true, matched = true),
            ),
        )
    }

    @Test
    fun sessionStatusMismatchOrNoActiveIsInconclusiveNotStale() {
        // Mismatched session id (another session is active) and no
        // active session at all share this wire shape: running=false
        // WITHOUT the active/match signal must not confirm stale.
        assertFalse(
            sessionStatusConfirmsStale(
                SessionStatusResult(running = false, turnId = null, active = false, matched = false),
            ),
        )
        // Matched id but actor never answered: still inconclusive.
        assertFalse(
            sessionStatusConfirmsStale(
                SessionStatusResult(running = false, turnId = null, active = false, matched = true),
            ),
        )
        assertFalse(
            sessionStatusActiveMatch(
                SessionStatusResult(running = false, active = false, matched = true),
            ),
        )
        assertFalse(
            sessionStatusActiveMatch(
                SessionStatusResult(running = false, active = true, matched = false),
            ),
        )
    }

    @Test
    fun sessionStatusAbsentResultIsInconclusive() {
        assertFalse(sessionStatusConfirmsStale(null))
        assertFalse(sessionStatusActiveMatch(null))
        assertFalse(
            sessionStatusConfirmsStale(
                SessionStatusResult(running = false, turnId = null, active = false, matched = false),
            ),
        )
    }

    // (a) Accepted-vs-ignored live-event classification: the poll
    // loop bumps liveness only when applyEvents accepted >=1 event,
    // and acceptance is exactly these fences (extracted pure helpers
    // used by canAcceptAssistantDelta / applyEvent /
    // acceptDurableEvent). Each ignored class below must NOT count
    // as liveness; the accepted shapes must.
    @Test
    fun deltaFenceAcceptsOnlyActiveSessionRunningTurn() {
        assertTrue(deltaFenceAccepts("s1", "s1", running = true, activeTurnStarted = true))
        // Other session / session-less delta: ignored.
        assertFalse(deltaFenceAccepts("s2", "s1", running = true, activeTurnStarted = true))
        assertFalse(deltaFenceAccepts(null, "s1", running = true, activeTurnStarted = true))
        // No active session, idle turn, or turn not started: ignored.
        assertFalse(deltaFenceAccepts("s1", null, running = true, activeTurnStarted = true))
        assertFalse(deltaFenceAccepts("s1", "s1", running = false, activeTurnStarted = true))
        assertFalse(deltaFenceAccepts("s1", "s1", running = true, activeTurnStarted = false))
    }

    @Test
    fun eventSessionIgnoredCoversOtherSessionAndSuppression() {
        // Accepted: active session, and session-less (applyable).
        assertFalse(eventSessionIgnored("s1", "s1", suppressed = false))
        assertFalse(eventSessionIgnored(null, "s1", suppressed = false))
        // Ignored: other session, no-active mismatch, suppressed
        // (including session-less while its session is suppressed).
        assertTrue(eventSessionIgnored("s2", "s1", suppressed = false))
        assertTrue(eventSessionIgnored("s1", null, suppressed = false))
        assertTrue(eventSessionIgnored("s1", "s1", suppressed = true))
        assertTrue(eventSessionIgnored(null, "s1", suppressed = true))
    }

    @Test
    fun durableSeqIgnoredCoversDuplicateAndMissingSeq() {
        assertFalse(durableSeqIgnored(6L, lastReplayedSeq = 5L))
        assertTrue(durableSeqIgnored(5L, lastReplayedSeq = 5L))
        assertTrue(durableSeqIgnored(4L, lastReplayedSeq = 5L))
        assertFalse(durableSeqIgnored(null, lastReplayedSeq = 5L))
    }

    @Test
    fun durableWatermarkStepIgnoresNonDurableAndFlagsJumpWithoutIgnoringIt() {
        val nonDurable = durableWatermarkStep(null, lastReplayedSeq = 5L)
        assertFalse(nonDurable.ignored)
        assertEquals(5L, nonDurable.watermark)
        assertFalse(nonDurable.jumped)

        val contiguous = durableWatermarkStep(6L, lastReplayedSeq = 5L)
        assertFalse(contiguous.ignored)
        assertEquals(6L, contiguous.watermark)
        assertFalse(contiguous.jumped)

        // A jump is diagnostic only: non-watermark journal rows occupy
        // seqs without emitting durable events, so the event still applies.
        val jump = durableWatermarkStep(8L, lastReplayedSeq = 5L)
        assertFalse(jump.ignored)
        assertEquals(8L, jump.watermark)
        assertTrue(jump.jumped)

        val duplicate = durableWatermarkStep(5L, lastReplayedSeq = 5L)
        assertTrue(duplicate.ignored)
        assertEquals(5L, duplicate.watermark)
        assertFalse(duplicate.jumped)

        val first = durableWatermarkStep(1L, lastReplayedSeq = -1L)
        assertEquals(1L, first.watermark)
        assertFalse(first.jumped)
    }

    @Test
    fun typedEventMetadataMapsSessionAndDurableWatermark() {
        val assistant = AgentEvent.AssistantMessage(
            sessionId = "s1", seq = 7, ts = 100, turnId = "t1", text = "hi",
        )
        assertEquals("s1", assistant.sessionIdOrNull())
        assertEquals(7L, assistant.durableSeqOrNull())
        val delta = AgentEvent.AssistantDelta(sessionId = "s1", turnId = "t1", text = "hi")
        assertEquals("s1", delta.sessionIdOrNull())
        assertNull(delta.durableSeqOrNull())
        val renamed = AgentEvent.SessionRenamed(sessionId = "s1", seq = 11, ts = 220, title = "New")
        assertEquals("s1", renamed.sessionIdOrNull())
        assertNull(renamed.durableSeqOrNull())
        val ttsr = AgentEvent.TtsrInjection(sessionId = "s1", seq = 13, ts = 240, turnId = "t1")
        assertEquals("s1", ttsr.sessionIdOrNull())
        assertNull(ttsr.durableSeqOrNull())
        val rewound = AgentEvent.SessionRewound(sessionId = "s1", targetSeq = 5)
        assertEquals("s1", rewound.sessionIdOrNull())
        assertNull(rewound.durableSeqOrNull())
    }

    @Test
    fun staleEpochBatchForRewoundSessionIsIgnored() {
        val controller = RewindController()
        val batchEpoch = controller.epoch
        controller.begin("s1")
        // Drained before the rewind began: stale for the target only.
        assertTrue(controller.isStaleBatch(batchEpoch, "s1"))
        assertFalse(controller.isStaleBatch(controller.epoch, "s1"))
        assertFalse(controller.isStaleBatch(batchEpoch, "s2"))
        assertFalse(controller.isStaleBatch(batchEpoch, null))
        assertTrue(controller.isSuppressed("s1"))
    }

    // (b) Overflow marker quiet-window restart: a marker stamps
    // lastOverflowProbeMs at receipt (poll loop), so repeated
    // markers defer the first probe by a full quiet window each
    // time — no per-poll probe storm — while the marker itself
    // never counts as accepted-event liveness (lastLive untouched).
    @Test
    fun overflowMarkerRestartsQuietWindowWithoutLivenessBump() {
        val quiet = 30_000L
        var lastProbeMs = 100_000L // first marker receipt time
        val lastLiveMs = 0L // no accepted event: liveness stays ancient
        assertFalse(overflowProbeEligible(129_999L, lastLiveMs, lastProbeMs, quiet))
        assertTrue(overflowProbeEligible(130_000L, lastLiveMs, lastProbeMs, quiet))
        // Second marker 20s later pushes eligibility out again.
        lastProbeMs = 120_000L
        assertFalse(overflowProbeEligible(149_999L, lastLiveMs, lastProbeMs, quiet))
        assertTrue(overflowProbeEligible(150_000L, lastLiveMs, lastProbeMs, quiet))
    }

    @Test
    fun overflowProbeEligibleRequiresBothQuietWindows() {
        val quiet = 30_000L
        // Accepted event recently bumped liveness: probe waits even
        // though the probe/marker timestamp is ancient.
        assertFalse(overflowProbeEligible(169_999L, 140_000L, 100_000L, quiet))
        assertTrue(overflowProbeEligible(170_000L, 140_000L, 100_000L, quiet))
        // After an (inconclusive) probe attempt stamps lastProbeMs,
        // the next probe is a full quiet window later, not next poll:
        // the fence releases and the pending resync stays retryable
        // exactly at the window edge (probe timeout semantics (c):
        // engine timeout shape is matched-not-active, asserted
        // inconclusive in sessionStatusMismatchOrNoActive... above).
        assertFalse(overflowProbeEligible(229_999L, 0L, 200_000L, quiet))
        assertTrue(overflowProbeEligible(230_000L, 0L, 200_000L, quiet))
    }

    // Fixture — live turn.finished summary upsert. Pins
    // applyTurnFinishedSummary + TurnSummary.toUiTurnSummary: a settled
    // backend summary replaces local bubble sums verbatim; a null summary
    // keeps the local fallback list untouched.
    private fun turnFinishedSummaryDto() = TurnSummary(
        turnId = "turn-1",
        startedAt = 10L,
        finishedAt = 90L,
        status = "completed",
        usage = ModelUsage(
            inputTokens = 999L,
            outputTokens = 888L,
            cacheReadTokens = 777L,
            reasoningTokens = 66L,
            ttftMs = 55L,
            durationMs = 44L,
            generationMs = 33L,
            cost = 0.75,
            premiumRequests = 3L,
        ),
        seqStart = 1L,
        seqEnd = 12L,
        toolCalls = 4L,
        toolErrors = 1L,
        model = "gpt-s",
    )

    private fun turnFinishedEvent(summary: TurnSummary?) = AgentEvent.TurnFinished(
        sessionId = "s1",
        seq = 7L,
        ts = 200L,
        turnId = "turn-1",
        status = TurnStatus.Completed,
        summary = summary,
    )

    private fun localBubbleTimeline() = listOf(
        ChatTimelineItem.Message(
            ChatMessage(id = "u1", role = "user", text = "hi", turnId = "turn-1"),
        ),
        ChatTimelineItem.Message(
            ChatMessage(
                id = "a1", role = "assistant", text = "done", turnId = "turn-1",
                tokensIn = 100L, tokensOut = 20L, cacheRead = 30L,
                durationMs = 40L, cost = 0.5, premiumRequests = 2L,
            ),
        ),
    )

    @Test
    fun turnFinishedSummaryOverridesLocalBubbleSumsVerbatim() {
        val event = turnFinishedEvent(turnFinishedSummaryDto())
        val summaries = applyTurnFinishedSummary(emptyList(), event.summary)

        assertEquals(
            UiTurnSummary(
                turnId = "turn-1",
                status = "completed",
                startedAt = 10L,
                finishedAt = 90L,
                tokensIn = 999L,
                tokensOut = 888L,
                cacheReadTokens = 777L,
                reasoningTokens = 66L,
                ttftMs = 55L,
                durationMs = 44L,
                generationMs = 33L,
                cost = 0.75,
                premiumRequests = 3L,
                seqStart = 1L,
                seqEnd = 12L,
                toolCalls = 4L,
                toolErrors = 1L,
                model = "gpt-s",
            ),
            summaries.single(),
        )

        val localFooter = buildTimelineRows(
            timeline = localBubbleTimeline(),
            running = false,
            summaries = emptyList(),
        ).filterIsInstance<TimelineRow.TurnFooter>().single().summary
        assertEquals(100L, localFooter.tokensIn)
        assertEquals(20L, localFooter.tokensOut)

        val backendFooter = buildTimelineRows(
            timeline = localBubbleTimeline(),
            running = false,
            summaries = summaries,
        ).filterIsInstance<TimelineRow.TurnFooter>().single().summary
        assertEquals(999L, backendFooter.tokensIn)
        assertEquals(888L, backendFooter.tokensOut)
        // Cache read always describes the last request; the backend
        // summary aggregate (777) never reaches the footer.
        assertEquals(30L, backendFooter.cacheRead)
        assertEquals(44L, backendFooter.requestDurationMs)
        assertEquals(33L, backendFooter.generationMs)
        assertEquals(0.75, backendFooter.cost!!, 0.0)
        assertEquals(3L, backendFooter.premiumRequests)
    }

    @Test
    fun turnFinishedSummaryReplacesSameTurnIdAndAppendsNewTurn() {
        val event = turnFinishedEvent(turnFinishedSummaryDto())
        val existing = listOf(
            UiTurnSummary(turnId = "turn-0", status = "completed", tokensIn = 1L),
            UiTurnSummary(turnId = "turn-1", status = "open", tokensIn = 111L, tokensOut = 222L),
        )

        val replaced = applyTurnFinishedSummary(existing, event.summary)
        assertEquals(listOf("turn-0", "turn-1"), replaced.map { it.turnId })
        assertEquals(1L, replaced[0].tokensIn)
        assertEquals(999L, replaced[1].tokensIn)
        assertEquals("completed", replaced[1].status)

        val appended = applyTurnFinishedSummary(
            listOf(UiTurnSummary(turnId = "turn-0", status = "completed")),
            event.summary,
        )
        assertEquals(listOf("turn-0", "turn-1"), appended.map { it.turnId })
    }

    @Test
    fun turnFinishedWithoutSummaryKeepsLocalFallbackUnchanged() {
        val event = turnFinishedEvent(summary = null)
        val existing = listOf(
            UiTurnSummary(turnId = "turn-1", status = "open", tokensIn = 111L, tokensOut = 222L),
        )

        assertNull(event.summary)
        assertEquals(existing, applyTurnFinishedSummary(existing, event.summary))
    }

    @Test
    fun overflowDeadlineAnchorsToFirstPendingMarker() {
        assertEquals(120_000L, OVERFLOW_DEADLINE_MS)
        assertFalse(overflowDeadlineReached(nowMs = 1_000_000L, pendingOverflowSinceMs = null))
        assertFalse(
            overflowDeadlineReached(
                nowMs = 1_000L + OVERFLOW_DEADLINE_MS - 1L,
                pendingOverflowSinceMs = 1_000L,
            ),
        )
        assertTrue(
            overflowDeadlineReached(
                nowMs = 1_000L + OVERFLOW_DEADLINE_MS,
                pendingOverflowSinceMs = 1_000L,
            ),
        )
        // A later poll never moves the anchor: once elapsed it stays reached.
        assertTrue(
            overflowDeadlineReached(
                nowMs = 1_000L + OVERFLOW_DEADLINE_MS + 60_000L,
                pendingOverflowSinceMs = 1_000L,
            ),
        )
    }
}
