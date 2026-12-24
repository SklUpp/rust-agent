package dev.aragent.agent

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AttachmentParserTest {

    private fun entry(json: String): JsonObject =
        Json.parseToJsonElement(json) as JsonObject

    @Test
    fun elidedSentinelKeepsShellWithEmptyDataForPlaceholder() {
        val parsed = parseAttachmentEntry(
            entry(
                """{"kind":"image","mime":"image/png","name":"big.png","data_base64":"blob:elided"}""",
            ),
        )

        assertEquals("image", parsed?.kind)
        assertEquals("image/png", parsed?.mime)
        assertEquals("big.png", parsed?.name)
        assertEquals("", parsed?.dataBase64)
        // The empty-data shell is what thumbnail rendering keys its
        // placeholder on (decode returns null for blank data).
        assertTrue(parsed?.toChatAttachment()?.dataBase64?.isEmpty() == true)
    }

    @Test
    fun normalPayloadPassesThroughUnchanged() {
        val parsed = parseAttachmentEntry(
            entry(
                """{"kind":"file","mime":"text/plain","name":"notes.txt","data_base64":"aGVsbG8="}""",
            ),
        )

        assertEquals("aGVsbG8=", parsed?.dataBase64)
    }

    @Test
    fun missingOrEmptyDataIsSkipped() {
        assertNull(
            parseAttachmentEntry(
                entry("""{"kind":"image","mime":"image/png","name":"x.png"}"""),
            ),
        )
        assertNull(
            parseAttachmentEntry(
                entry("""{"kind":"image","mime":"image/png","data_base64":""}"""),
            ),
        )
    }
}
