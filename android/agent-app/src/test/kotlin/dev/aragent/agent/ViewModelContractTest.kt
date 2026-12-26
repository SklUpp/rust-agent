package dev.aragent.agent

import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatTimelineItem
import kotlinx.serialization.json.Json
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

    // Fixture 5 — usage key spellings. Pins parseAssistantUsage.
    // Snake_case only (the generated `ModelUsage` wire shape);
    // legacy camelCase fallbacks were removed with the
    // generated-AgentEvent switch.
    @Test
    fun usageAcceptsSnakeCaseKeys() {
        val usage = parseAssistantUsage(
            obj(
                """{"input_tokens":10,"output_tokens":3,"cache_read_tokens":7,""" +
                    """"cache_write_tokens":4,"ttft_ms":5,"duration_ms":50,"cost":0.25,"premium_requests":2}""",
            ),
        )

        assertNotNull(usage)
        assertEquals(10L, usage!!.inputTokens)
        assertEquals(3L, usage.outputTokens)
        assertEquals(7L, usage.cacheReadTokens)
        assertEquals(4L, usage.cacheWriteTokens)
        assertEquals(5L, usage.ttftMs)
        assertEquals(50L, usage.durationMs)
        assertEquals(0.25, usage.cost!!, 0.0)
        assertEquals(2L, usage.premiumRequests)
    }

    @Test
    fun usageCamelCaseInputAndCacheReadTokensAreCurrentlyIgnored() {
        val usage = parseAssistantUsage(obj("""{"inputTokens":10,"cacheReadTokens":7}"""))

        assertNotNull(usage)
        assertNull(usage!!.inputTokens)
        assertNull(usage.cacheReadTokens)
    }

    @Test
    fun usageIgnoresCamelCaseFallbacks() {
        val usage = parseAssistantUsage(
            obj("""{"ttftMs":5,"durationMs":9,"premiumRequests":2}"""),
        )

        assertNotNull(usage)
        assertNull(usage!!.ttftMs)
        assertNull(usage.durationMs)
        assertNull(usage.premiumRequests)
    }

    @Test
    fun usageSnakeCaseWinsOverCamelCaseWhenBothPresent() {
        val usage = parseAssistantUsage(obj("""{"ttft_ms":1,"ttftMs":2}"""))

        assertEquals(1L, usage!!.ttftMs)
    }

    @Test
    fun usageNullAndNonObjectParseToNull() {
        assertNull(parseAssistantUsage(null))
        assertNull(parseAssistantUsage(Json.parseToJsonElement("5")))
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
    fun eventCallIdBlankPayloadIsIgnored() {
        assertEquals("c1", eventCallId(obj("""{"call_id":"c1"}""")))
        assertNull(eventCallId(obj("""{"call_id":"  "}""")))
        assertNull(eventCallId(obj("""{"call_id":""}""")))
        assertNull(eventCallId(obj("""{"type":"tool.result"}""")))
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
}
