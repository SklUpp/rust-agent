package dev.aragent.feature.router

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class RouterUrlGuardTest {

    @Test
    fun permitsLoopbackHttpOnly() {
        assertTrue(RouterUrlGuard.isLoopbackHttp("http://127.0.0.1:8199/management.html"))
        assertTrue(RouterUrlGuard.isLoopbackHttp("http://localhost:8199/"))
        assertTrue(RouterUrlGuard.isLoopbackHttp("http://[::1]:8199/"))
    }

    @Test
    fun rejectsRemoteAndNonHttpUrls() {
        assertFalse(RouterUrlGuard.isLoopbackHttp("https://example.com/"))
        assertFalse(RouterUrlGuard.isLoopbackHttp("https://127.0.0.1:8199/"))
        assertFalse(RouterUrlGuard.isLoopbackHttp("http://192.168.0.10:8199/"))
        assertFalse(RouterUrlGuard.isLoopbackHttp("javascript:alert(1)"))
        assertFalse(RouterUrlGuard.isLoopbackHttp("not a url"))
    }

    @Test
    fun detectsHttpsForCustomTabs() {
        assertTrue(RouterUrlGuard.isHttps("https://accounts.google.com/o/oauth2"))
        assertFalse(RouterUrlGuard.isHttps("http://127.0.0.1:8199/"))
    }

    @Test
    fun buildsPanelUrlWithoutDuplicateSlash() {
        assertEquals(
            "http://127.0.0.1:8199/management.html",
            RouterUrlGuard.panelUrl("http://127.0.0.1:8199/"),
        )
    }
}
