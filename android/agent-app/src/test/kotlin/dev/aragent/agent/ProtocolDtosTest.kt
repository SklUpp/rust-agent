package dev.aragent.agent

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.encodeToJsonElement
import org.junit.Assert.assertEquals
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
    fun approvalRespondEncodesAllowFalse() {
        assertEquals(
            Json.parseToJsonElement("""{"request_id":"r1","allow":false}""").jsonObject,
            Json.encodeToJsonElement(ApprovalRespondParams(requestId = "r1", allow = false)).jsonObject,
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
}
