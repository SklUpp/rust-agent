package dev.aragent.core.data

import dev.aragent.core.data.net.isSafeHttpsUrl
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SafeUrlsTest {

    @Test
    fun acceptsAbsoluteHttpsUrls() {
        assertTrue(isSafeHttpsUrl("https://example.com"))
        assertTrue(isSafeHttpsUrl("HTTPS://EXAMPLE.COM/callback?code=abc"))
        assertTrue(isSafeHttpsUrl("  https://example.com/path  "))
        assertTrue(isSafeHttpsUrl("https://example.com:8443/path"))
    }

    @Test
    fun rejectsNonHttpsSchemes() {
        assertFalse(isSafeHttpsUrl("http://example.com"))
        assertFalse(isSafeHttpsUrl("javascript:alert(1)"))
        assertFalse(isSafeHttpsUrl("file:///etc/passwd"))
        assertFalse(isSafeHttpsUrl("intent://scan/#Intent;scheme=zxing;end"))
        assertFalse(isSafeHttpsUrl("content://media/external/1"))
        assertFalse(isSafeHttpsUrl(""))
    }

    @Test
    fun rejectsMalformedOrAmbiguousHttpsUrls() {
        assertFalse(isSafeHttpsUrl("https://"))
        assertFalse(isSafeHttpsUrl("https:///path"))
        assertFalse(isSafeHttpsUrl("https://exa mple.com"))
        assertFalse(isSafeHttpsUrl("https://example.com/\r\nHeader: x"))
        assertFalse(isSafeHttpsUrl("https://user:secret@example.com"))
    }
}
