package dev.aragent.agent

import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.encodeToJsonElement
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Pins the request params produced by encoding the generated DTOs with
 * the default [Json] instance (the same instance the hand-built frames
 * were serialized with). Expected values are parsed JSON objects, so key
 * order is irrelevant; absent-vs-null is not — fields at their default
 * (null optionals, empty lists, `cancelled=false`) must be omitted,
 * matching the old conditional `put`s and decoding to the Rust
 * `#[serde(default)]` values server-side.
 */
class ProtocolDtosTest {

    @Test
    fun sessionCreateParamsEncodeToEmptyObject() {
        assertEquals(
            Json.parseToJsonElement("{}").jsonObject,
            Json.encodeToJsonElement(SessionCreateParams()).jsonObject,
        )
    }

    @Test
    fun forkOmitsNullAtSeqButKeepsSetAtSeq() {
        assertEquals(
            Json.parseToJsonElement("""{"session_id":"s1"}""").jsonObject,
            Json.encodeToJsonElement(SessionForkParams(sessionId = "s1")).jsonObject,
        )
        assertEquals(
            Json.parseToJsonElement("""{"session_id":"s1","at_seq":7}""").jsonObject,
            Json.encodeToJsonElement(SessionForkParams(sessionId = "s1", atSeq = 7L)).jsonObject,
        )
    }

    @Test
    fun turnPromptEncodesAttachmentsAndOmitsBlankName() {
        val params = TurnPromptParams(
            sessionId = "s1",
            promptId = "p1",
            text = "hi",
            model = "m1",
            attachments = listOf(
                Attachment(kind = "image", mime = "image/png", name = "a.png", dataBase64 = "AA=="),
                Attachment(kind = "image", mime = "image/jpeg", name = null, dataBase64 = "AQ=="),
            ),
        )
        assertEquals(
            Json.parseToJsonElement(
                """{"session_id":"s1","prompt_id":"p1","text":"hi","model":"m1",""" +
                    """"attachments":[{"kind":"image","mime":"image/png","name":"a.png","data_base64":"AA=="},""" +
                    """{"kind":"image","mime":"image/jpeg","data_base64":"AQ=="}]}""",
            ).jsonObject,
            Json.encodeToJsonElement(params).jsonObject,
        )
    }

    @Test
    fun rewindParamsDefaultBothAndEncodeExplicitModes() {
        assertEquals(
            Json.parseToJsonElement("""{"session_id":"s1","seq":3}""").jsonObject,
            Json.encodeToJsonElement(SessionRewindParams(sessionId = "s1", seq = 3L)).jsonObject,
        )
        assertEquals(
            Json.parseToJsonElement("""{"session_id":"s1","seq":3,"mode":"files_only"}""").jsonObject,
            Json.encodeToJsonElement(
                SessionRewindParams(sessionId = "s1", seq = 3L, mode = RewindMode.FilesOnly),
            ).jsonObject,
        )
        assertEquals(
            Json.parseToJsonElement("""{"session_id":"s1","seq":3,"mode":"chat_only"}""").jsonObject,
            Json.encodeToJsonElement(
                SessionRewindParams(sessionId = "s1", seq = 3L, mode = RewindMode.ChatOnly),
            ).jsonObject,
        )
        assertEquals(
            SessionRewindParams(sessionId = "s1", seq = 3L, mode = RewindMode.ChatOnly),
            Json.decodeFromJsonElement<SessionRewindParams>(
                Json.parseToJsonElement("""{"session_id":"s1","seq":3,"mode":"chat_only"}"""),
            ),
        )
        assertEquals(
            RewindMode.Both,
            Json.decodeFromJsonElement<SessionRewindParams>(
                Json.parseToJsonElement("""{"session_id":"s1","seq":3}"""),
            ).mode,
        )
    }

    @Test
    fun rewindPreviewDecodesBoundedDiffResult() {
        assertEquals(
            SessionRewindPreviewResult(
                sessionId = "s1",
                seq = 7L,
                diff = "diff --git a/a b/a\n",
                truncated = true,
            ),
            Json.decodeFromJsonElement<SessionRewindPreviewResult>(
                Json.parseToJsonElement(
                    """{"session_id":"s1","seq":7,"diff":"diff --git a/a b/a\n","truncated":true}""",
                ),
            ),
        )
        assertEquals(
            SessionRewindPreviewResult(
                sessionId = "s1",
                seq = 7L,
                diff = "diff --git a/a b/a\n",
                truncated = false,
                skippedNestedRepos = listOf("vendor/repo"),
            ),
            Json.decodeFromJsonElement<SessionRewindPreviewResult>(
                Json.parseToJsonElement(
                    """{"session_id":"s1","seq":7,"diff":"diff --git a/a b/a\n",""" +
                        """"truncated":false,"skipped_nested_repos":["vendor/repo"]}""",
                ),
            ),
        )
    }

    @Test
    fun contextUsageDecodesLegacyPayloadWithoutBreakdownAndKeepsEstimatesOptional() {
        val legacy = Json.decodeFromJsonElement<ContextUsage>(
            Json.parseToJsonElement("""{"used_tokens":500,"window":128000,"percent":0}"""),
        )
        assertEquals(500L, legacy.usedTokens)
        assertNull(legacy.breakdown)

        val breakdown = ContextBreakdown(
            system = 10L,
            tools = 20L,
            conversation = 30L,
            toolResults = 40L,
            summary = 5L,
            estimated = true,
        )
        val decoded = Json.decodeFromJsonElement<ContextUsage>(
            Json.parseToJsonElement(
                """{"used_tokens":500,"breakdown":""" +
                    """{"system":10,"tools":20,"conversation":30,"tool_results":40,"summary":5,"estimated":true}}""",
            ),
        )
        assertEquals(breakdown, decoded.breakdown)
        val partial = Json.decodeFromJsonElement<ContextBreakdown>(
            Json.parseToJsonElement("""{"system":7,"estimated":true}"""),
        )
        assertEquals(7L, partial.system)
        assertEquals(0L, partial.tools)
        assertEquals(
            ContextStateUpdate(
                percent = 5,
                usedTokens = 500L,
                window = 128_000L,
                breakdown = breakdown,
            ),
            contextUpdate(
                ContextUsage(
                    usedTokens = 500L,
                    window = 128_000L,
                    percent = 5,
                    breakdown = breakdown,
                ),
            ),
        )
    }

    @Test
    fun approvalRespondEncodesAllowFalse() {
        assertEquals(
            Json.parseToJsonElement("""{"request_id":"r1","allow":false}""").jsonObject,
            Json.encodeToJsonElement(ApprovalRespondParams(requestId = "r1", allow = false)).jsonObject,
        )
        assertEquals(
            Json.parseToJsonElement("""{"request_id":"r1","allow":true,"always_patterns":["bash:ls"]}""").jsonObject,
            Json.encodeToJsonElement(
                ApprovalRespondParams(requestId = "r1", allow = true, alwaysPatterns = listOf("bash:ls")),
            ).jsonObject,
        )
        assertEquals(
            Json.parseToJsonElement("""{"request_id":"r1","allow":false,"deny_reason":"nope"}""").jsonObject,
            Json.encodeToJsonElement(
                ApprovalRespondParams(requestId = "r1", allow = false, denyReason = "nope"),
            ).jsonObject,
        )
    }

    @Test
    fun askRespondOmitsDefaultsAndNullCustomInput() {
        val params = AskRespondParams(
            requestId = "r1",
            answers = listOf(
                AskAnswer(id = "q1", selectedOptions = listOf("yes"), customInput = null),
                AskAnswer(id = "q2", customInput = "free"),
            ),
            cancelled = false,
        )
        assertEquals(
            Json.parseToJsonElement(
                """{"request_id":"r1","answers":[{"id":"q1","selected_options":["yes"]},""" +
                    """{"id":"q2","custom_input":"free"}]}""",
            ).jsonObject,
            Json.encodeToJsonElement(params).jsonObject,
        )
    }

    // C2: typed result/event DTOs decode the exact wire shapes the
    // engine emits (byte-identical counterparts pinned Rust-side).
    @Test
    fun sessionStatusResultDecodesAllWireShapes() {
        // Answered idle actor: explicit null turn_id.
        assertEquals(
            SessionStatusResult(running = false, turnId = null, active = true, matched = true),
            Json.decodeFromJsonElement<SessionStatusResult>(
                Json.parseToJsonElement(
                    """{"running":false,"turn_id":null,"active":true,"matched":true}""",
                ),
            ),
        )
        // No active session: turn_id key absent entirely.
        assertEquals(
            SessionStatusResult(running = false, turnId = null, active = false, matched = false),
            Json.decodeFromJsonElement<SessionStatusResult>(
                Json.parseToJsonElement("""{"running":false,"active":false,"matched":false}"""),
            ),
        )
        assertEquals(
            SessionStatusResult(running = true, turnId = "t1", active = true, matched = true),
            Json.decodeFromJsonElement<SessionStatusResult>(
                Json.parseToJsonElement(
                    """{"running":true,"turn_id":"t1","active":true,"matched":true}""",
                ),
            ),
        )
    }

    @Test
    fun sessionStatusResultRejectsMalformedSignal() {
        // Quoted string booleans, non-boolean values, and missing
        // required fields must fail decoding (callers map failure to
        // inconclusive, never stale). The old strict JsonObject helper
        // rejected quoted booleans because it required a non-string
        // primitive; StrictWireBooleanSerializer preserves that,
        // unlike the default Boolean serializer which accepts them.
        val malformed = listOf(
            """{"running":"false","active":true,"matched":true}""",
            """{"running":false,"active":"true","matched":true}""",
            """{"running":false,"active":true,"matched":"true"}""",
            """{"running":"maybe","active":true,"matched":true}""",
            """{"running":false,"matched":true}""",
        )
        for (wire in malformed) {
            assertTrue(
                "expected decode failure for $wire",
                runCatching {
                    Json.decodeFromJsonElement<SessionStatusResult>(
                        Json.parseToJsonElement(wire),
                    )
                }.isFailure,
            )
        }
    }

    @Test
    fun sessionStatusResultRoundTripsStrictBooleans() {
        for (running in listOf(true, false)) {
            val expected = SessionStatusResult(
                running = running,
                turnId = "t1",
                active = true,
                matched = true,
            )
            val encoded = Json.encodeToJsonElement(expected).jsonObject
            // Booleans are emitted unquoted so the strict decoder accepts them.
            assertFalse(encoded.getValue("running").jsonPrimitive.isString)
            assertEquals(running.toString(), encoded.getValue("running").jsonPrimitive.content)
            assertEquals(expected, Json.decodeFromJsonElement<SessionStatusResult>(encoded))
        }
    }

    @Test
    fun sessionResultDecodesSnapshotTimeline() {
        val raw = """{"session":{"header":{"type":"session.header","v":2,""" +
            """"session_id":"s1","created_at":1,"workspace":"w"},"interrupted_calls":[],""" +
            """"timeline":[{"kind":"message","seq":1,"ts":10,"turn_id":"t","role":"user","text":"hi"},""" +
            """{"kind":"tool","seq":2,"ts":11,"turn_id":"t","call_id":"c","name":"bash",""" +
            """"ok":true,"finished":true,"content":"done"}]}}"""
        val decoded = Json.decodeFromJsonElement<SessionResult>(Json.parseToJsonElement(raw))
        assertEquals("s1", decoded.session.header.sessionId)
        assertEquals(2, decoded.session.timeline.size)
        assertTrue(decoded.session.timeline[0] is TimelineItem.Message)
        assertTrue(decoded.session.timeline[1] is TimelineItem.Tool)
        assertEquals("c", (decoded.session.timeline[1] as TimelineItem.Tool).callId)
    }

    @Test
    fun sessionResultSkipsUnknownTimelineKinds() {
        val raw = """{"session":{"header":{"type":"session.header","v":2,""" +
            """"session_id":"s1","created_at":1,"workspace":"w"},"interrupted_calls":[],""" +
            """"timeline":[{"kind":"message","seq":1,"ts":10,"turn_id":"t","role":"user","text":"hi"},""" +
            """{"kind":"future_kind","seq":2,"ts":11,"payload":{"x":1}},""" +
            """{"kind":"tool","seq":3,"ts":12,"turn_id":"t","call_id":"c","name":"bash",""" +
            """"ok":true,"finished":true,"content":"done"}]}}"""
        val decoded = Json.decodeFromJsonElement<SessionResult>(Json.parseToJsonElement(raw))
        assertEquals(2, decoded.session.timeline.size)
        assertTrue(decoded.session.timeline[0] is TimelineItem.Message)
        assertTrue(decoded.session.timeline[1] is TimelineItem.Tool)
    }

    @Test
    fun queueAndPromptResultsDecode() {
        val queue = Json.decodeFromJsonElement<QueueListResult>(
            Json.parseToJsonElement(
                """{"queue":[{"prompt_id":"p1","text":"hi","turn_id":"t1"}]}""",
            ),
        )
        assertEquals("p1", queue.queue.single().promptId)
        assertTrue(queue.queue.single().attachments.isEmpty())
        val prompt = Json.decodeFromJsonElement<TurnPromptResult>(
            Json.parseToJsonElement("""{"turn_id":"t1"}"""),
        )
        assertEquals("t1", prompt.turnId)
        assertEquals(null, prompt.seq)
    }
}
