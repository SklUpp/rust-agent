package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AttachmentParserTest {

    @Test
    fun attachmentLimitDefaultsMatchEngineContract() {
        // Wave 3 W3-ATTACH parity pin: engine SSOT in domain.rs is
        // MAX_ATTACHMENTS=4, MAX_ATTACHMENT_BYTES=2 MiB,
        // MAX_ATTACHMENT_NAME_CHARS=255 (reported via session.open
        // limits); these Kotlin defaults must not drift from it.
        assertEquals(4, MAX_PENDING_ATTACHMENTS)
        assertEquals(2 * 1024 * 1024, MAX_ATTACHMENT_BYTES)
        assertEquals(255, MAX_ATTACHMENT_NAME_CHARS)
    }

    @Test
    fun elidedSentinelKeepsShellWithEmptyDataForPlaceholder() {
        val parsed = Attachment(
            kind = "image",
            mime = "image/png",
            name = "big.png",
            dataBase64 = "blob:elided",
        ).toUiAttachmentOrNull()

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
        val parsed = Attachment(
            kind = "file",
            mime = "text/plain",
            name = "notes.txt",
            dataBase64 = "aGVsbG8=",
        ).toUiAttachmentOrNull()

        assertEquals("aGVsbG8=", parsed?.dataBase64)
    }

    @Test
    fun missingOrEmptyDataAndIdentityAreSkipped() {
        assertNull(Attachment(kind = "image", mime = "image/png", name = "x.png").toUiAttachmentOrNull())
        assertNull(
            Attachment(
                kind = "image",
                mime = "image/png",
                dataBase64 = "",
            ).toUiAttachmentOrNull(),
        )
        assertNull(
            Attachment(
                kind = " ",
                mime = "image/png",
                dataBase64 = "aGVsbG8=",
            ).toUiAttachmentOrNull(),
        )
        assertNull(
            Attachment(
                kind = "file",
                mime = " ",
                dataBase64 = "aGVsbG8=",
            ).toUiAttachmentOrNull(),
        )
    }
}
