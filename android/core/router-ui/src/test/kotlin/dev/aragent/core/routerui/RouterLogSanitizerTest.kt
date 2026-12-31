package dev.aragent.core.routerui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class RouterLogSanitizerTest {

    @Test
    fun redactUrlStripsQueryFragmentAndUserInfo() {
        assertEquals(
            "https://accounts.example.com/oauth/callback",
            RouterLogSanitizer.redactUrl(
                "https://user:pass@accounts.example.com/oauth/callback?code=secret#frag",
            ),
        )
        assertEquals(
            "http://127.0.0.1:8199/v0/management/config",
            RouterLogSanitizer.redactUrl("http://127.0.0.1:8199/v0/management/config?key=abc"),
        )
    }

    @Test
    fun redactUrlBoundsAndCollapsesSensitiveSchemes() {
        assertEquals("data:[redacted]", RouterLogSanitizer.redactUrl("data:text/html,<script>alert(1)</script>"))
        assertEquals("blob:[redacted]", RouterLogSanitizer.redactUrl("blob:http://127.0.0.1:8199/abc"))
        val long = "http://127.0.0.1:8199/" + "a".repeat(500)
        assertTrue(RouterLogSanitizer.redactUrl(long).length <= RouterLogSanitizer.MAX_LENGTH)
    }

    @Test
    fun redactMessageRedactsEmbeddedUrlsAndSecrets() {
        val message = "Request failed for https://example.com/x?token=abc Authorization: Bearer topsecret"
        val redacted = RouterLogSanitizer.redactMessage(message)
        assertFalse(redacted.contains("token=abc"))
        assertFalse(redacted.contains("topsecret"))
        assertTrue(redacted.contains("https://example.com/x"))
        assertTrue(redacted.length <= RouterLogSanitizer.MAX_LENGTH)
    }

    @Test
    fun redactMessageRedactsHeaderVariantsCookiesAndSensitiveSchemes() {
        val message = "Cookie: session=secret; csrf=token Authorization: Basic dXNlcjpwYXNz " +
            "session=bare data:text/html,<script>alert(1)</script>"
        val redacted = RouterLogSanitizer.redactMessage(message)
        assertFalse(redacted.contains("secret"))
        assertFalse(redacted.contains("token"))
        assertFalse(redacted.contains("dXNlcjpwYXNz"))
        assertFalse(redacted.contains("bare"))
        assertFalse(redacted.contains("<script>"))
        assertTrue(redacted.length <= RouterLogSanitizer.MAX_LENGTH)
    }

    @Test
    fun redactMessageRedactsBasicAuthAndQuotedSchemeValues() {
        val basic = RouterLogSanitizer.redactMessage(
            "token=Basic dXNlcjpwYXNz and standalone Basic dXNlcjpwYXNz",
        )
        assertFalse(basic.contains("dXNlcjpwYXNz"))
        val quoted = RouterLogSanitizer.redactMessage(
            """url="data:text/html,<script>alert("x")</script>" tail""",
        )
        assertFalse(quoted.contains("<script>"))
        assertFalse(quoted.contains("alert"))
        assertTrue(quoted.contains("\"data:[redacted]\" tail"))
        assertTrue(RouterLogSanitizer.redactMessage("Basic authentication failed").contains("authentication"))
    }

    @Test
    fun redactMessageRedactsBareProviderTokensFromWebViewConsole() {
        val message = "WebView console: sk-proj-1234567890abcdef ghp_1234567890abcdef"
        val redacted = RouterLogSanitizer.redactMessage(message)
        assertFalse(redacted.contains("sk-proj-1234567890abcdef"))
        assertFalse(redacted.contains("ghp_1234567890abcdef"))
        assertTrue(redacted.contains("WebView console"))
        assertTrue(redacted.length <= RouterLogSanitizer.MAX_LENGTH)
    }

    @Test
    fun formatMessageIncludesOnlySanitizedExceptionSummary() {
        val formatted = RouterLogSanitizer.formatMessage(
            "No browser for http://127.0.0.1:8199/management.html?key=secret",
            IllegalStateException("failed with token=abc"),
        )
        assertFalse(formatted.contains("secret"))
        assertFalse(formatted.contains("token=abc"))
        assertTrue(formatted.contains("IllegalStateException"))
    }
}
