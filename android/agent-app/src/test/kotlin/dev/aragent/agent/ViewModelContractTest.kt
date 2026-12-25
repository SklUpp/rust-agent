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
    // Pins snapshotToolRun unfinished branch, VM :3489-3508.
    @Test
    fun interruptedSnapshotToolRowBecomesCancelledPlaceholder() {
        val tool = snapshotToolRun(
            item = obj("""{"call_id":"c1","name":"bash","finished":false,"ok":false,"ts":111}"""),
            ts = 111L,
            fallbackTs = 999L,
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
    fun interruptedSnapshotToolRowWithoutTsUsesFallbackOnlyForCreatedAt() {
        val tool = snapshotToolRun(
            item = obj("""{"call_id":"c1","name":"bash","finished":false}"""),
            ts = null,
            fallbackTs = 999L,
        )

        assertNotNull(tool)
        assertEquals(999L, tool!!.createdAt)
        assertNull(tool.startedAt)
        assertNull(tool.finishedAt)
    }

    // Fixture 3 — result-only snapshot tool row carries no name.
    // Pins the `?: "tool"` fallback at VM :3461 (and finished branch :3466-3488).
    @Test
    fun resultOnlySnapshotToolRowDefaultsNameToTool() {
        val tool = snapshotToolRun(
            item = obj("""{"call_id":"c2","finished":true,"ok":true,"content":"done"}"""),
            ts = 222L,
            fallbackTs = 999L,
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
            item = obj("""{"call_id":"c3","name":"  ","finished":true,"ok":true}"""),
            ts = 1L,
            fallbackTs = 9L,
        )
        assertEquals("tool", blankName!!.name)

        val dropped = snapshotToolRun(
            item = obj("""{"call_id":"  ","finished":false}"""),
            ts = 1L,
            fallbackTs = 9L,
        )
        assertNull(dropped)
    }

    // Fixture 2 — assistant.delta without an existing message id.
    // Pins appendedAssistantDelta id generation, VM :3560-3569.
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
    // Pins orphanToolResultRun, VM :3515-3547.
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

    // Fixture 5 — usage key spellings. Pins parseAssistantUsage, VM :3648-3661.
    // CURRENT behavior at HEAD: snake_case only for input/cache tokens;
    // camelCase fallback exists for ttftMs/durationMs/premiumRequests.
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
    fun usageAcceptsCamelCaseForTtftDurationAndPremiumRequests() {
        val usage = parseAssistantUsage(
            obj("""{"ttftMs":5,"durationMs":9,"premiumRequests":2}"""),
        )

        assertNotNull(usage)
        assertEquals(5L, usage!!.ttftMs)
        assertEquals(9L, usage.durationMs)
        assertEquals(2L, usage.premiumRequests)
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
}
