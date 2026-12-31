package dev.aragent.agent

import java.io.ByteArrayInputStream
import java.nio.charset.StandardCharsets
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AttachmentParserTest {

    @Test
    fun attachmentLimitDefaultsMatchEngineContract() {
        // Parity pin: engine SSOT in domain.rs is
        // MAX_ATTACHMENTS=4, MAX_ATTACHMENT_BYTES=2 MiB,
        // MAX_ATTACHMENT_NAME_CHARS=255 (reported via session.open
        // limits); these Kotlin defaults must not drift from it.
        assertEquals(4, MAX_PENDING_ATTACHMENTS)
        assertEquals(2 * 1024 * 1024, MAX_ATTACHMENT_BYTES)
        assertEquals(255, MAX_ATTACHMENT_NAME_CHARS)
    }

    @Test
    fun pickerReadCeilingCoversStagedRange() {
        // readPickedImage reads up to max(inline, staged) + 1 so
        // 2-16 MiB picks reach the staging path (and its exact
        // limit error) instead of failing as unreadable.
        val readLimit = maxOf(
            AttachmentLimitState.maxAttachmentBytes,
            AttachmentLimitState.maxStagedAttachmentBytes,
        ) + 1
        assertEquals(MAX_STAGED_ATTACHMENT_BYTES + 1, readLimit)
        assertTrue(readLimit > MAX_ATTACHMENT_BYTES)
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

    @Test
    fun validUtf8WithSplitMultibyteCharsAcrossChunksPassesStreamValidation() {
        // é (2 bytes), € (3 bytes), 😀 (4 bytes): with tiny chunks
        // every multi-byte sequence lands split across a boundary.
        val bytes = "a\u00E9\u20AC\uD83D\uDE00z".toByteArray(StandardCharsets.UTF_8)
        assertTrue(isTextLikeBytes(bytes))
        for (chunkSize in 1..5) {
            assertTrue(
                "chunkSize=$chunkSize",
                isValidUtf8TextStream(ByteArrayInputStream(bytes), chunkSize),
            )
        }
    }

    @Test
    fun brokenFFFEBytesAreRejectedAsText() {
        // Regression: FF FE left 2 bytes undecoded, which the old
        // remaining<=3 check mistook for a truncated tail.
        val bytes = byteArrayOf(0xFF.toByte(), 0xFE.toByte())
        assertFalse(isTextLikeBytes(bytes, allowTruncatedTail = true))
        assertFalse(isTextLikeBytes(bytes))
        assertFalse(isTextLikeBytes(byteArrayOf(0x61.toByte()) + bytes, allowTruncatedTail = true))
        assertFalse(isValidUtf8TextStream(ByteArrayInputStream(bytes)))
    }

    @Test
    fun truncatedTailIsToleratedByIsTextLikeBytesOnlyWhenAllowed() {
        // "ab" + first 3 bytes of a 4-byte emoji: an incomplete
        // sequence, not malformed input.
        val truncated = byteArrayOf(
            0x61.toByte(), 0x62.toByte(),
            0xF0.toByte(), 0x9F.toByte(), 0x98.toByte(),
        )
        assertTrue(isTextLikeBytes(truncated, allowTruncatedTail = true))
        assertFalse(isTextLikeBytes(truncated))
        // The same bytes are incomplete at EOF, so the staged-file
        // validation rejects them.
        assertFalse(isValidUtf8TextStream(ByteArrayInputStream(truncated)))
    }

    @Test
    fun brokenContinuationIsNotToleratedAsTruncatedTail() {
        // C3 must be followed by a continuation byte; 28 ('(') is
        // malformed input, not a truncated sequence.
        val bytes = byteArrayOf(0xC3.toByte(), 0x28.toByte())
        assertFalse(isTextLikeBytes(bytes, allowTruncatedTail = true))
        assertFalse(isValidUtf8TextStream(ByteArrayInputStream(bytes)))
    }

    @Test
    fun largeNonUtf8BinaryWithoutNulIsRejected() {
        val bytes = ByteArray(128 * 1024) { idx -> (if (idx % 2 == 0) 0xFF else 0xFE).toByte() }
        assertFalse(isTextLikeBytes(bytes, allowTruncatedTail = true))
        assertFalse(isValidUtf8TextStream(ByteArrayInputStream(bytes)))
    }

    @Test
    fun malformedByteAfterLargeValidPrefixIsRejectedByStreamValidation() {
        val validPrefix = ByteArray(64 * 1024) { 0x61.toByte() }
        val bytes = validPrefix + byteArrayOf(0xFF.toByte())
        assertFalse(isValidUtf8TextStream(ByteArrayInputStream(bytes), chunkSizeBytes = 1024))
    }

    @Test
    fun nulByteIsRejectedEvenInOtherwiseValidUtf8() {
        val bytes = byteArrayOf(0x61.toByte(), 0x00.toByte(), 0x62.toByte())
        assertFalse(isTextLikeBytes(bytes))
        assertFalse(isValidUtf8TextStream(ByteArrayInputStream(bytes)))
    }
}
