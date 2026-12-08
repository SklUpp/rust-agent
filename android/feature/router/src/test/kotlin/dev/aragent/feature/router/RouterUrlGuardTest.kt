package dev.aragent.feature.router

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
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
    fun externalHttpsExcludesLoopback() {
        assertTrue(RouterUrlGuard.isExternalHttps("https://accounts.google.com/o/oauth2"))
        assertFalse(RouterUrlGuard.isExternalHttps("https://127.0.0.1:8199/"))
        assertFalse(RouterUrlGuard.isExternalHttps("http://127.0.0.1:8199/"))
    }

    @Test
    fun panelUrlPinsHostPortAndPath() {
        assertEquals(
            "http://127.0.0.1:8199/management.html",
            RouterUrlGuard.panelUrl("http://127.0.0.1:8199/"),
        )
        assertNull(RouterUrlGuard.panelUrl("http://127.0.0.1:9000"))
        assertNull(RouterUrlGuard.panelUrl("http://192.168.0.10:8199"))
        assertNull(RouterUrlGuard.panelUrl("https://127.0.0.1:8199"))
        assertNull(RouterUrlGuard.panelUrl("not a url"))
    }

    @Test
    fun onlyExactPanelUrlIsAllowedBeforeLoad() {
        assertTrue(
            RouterUrlGuard.isAllowedPanelUrl("http://127.0.0.1:8199/management.html", 8199),
        )
        assertFalse(RouterUrlGuard.isAllowedPanelUrl("http://127.0.0.1:8199/", 8199))
        assertFalse(
            RouterUrlGuard.isAllowedPanelUrl("http://127.0.0.1:8199/management.html?x=1", 8199),
        )
        assertFalse(
            RouterUrlGuard.isAllowedPanelUrl("https://example.com/management.html", 8199),
        )
    }

    @Test
    fun advertisedWrongPortIsRejected() {
        assertFalse(
            RouterUrlGuard.isAllowedPanelUrl("http://127.0.0.1:9000/management.html", 8199),
        )
        assertFalse(RouterUrlGuard.isAllowedPanelUrl("http://127.0.0.1:9000/", 8199))
        assertFalse(RouterUrlGuard.isAllowedPanelUrl("http://127.0.0.1:8199/other.html", 8199))
    }
    @Test
    fun localManagementNavigationPermitsHashFragmentsOnly() {
        assertTrue(
            RouterUrlGuard.isLocalManagementNavigation("http://127.0.0.1:8199/management.html#/oauth", 8199),
        )
        assertTrue(
            RouterUrlGuard.isLocalManagementNavigation("http://127.0.0.1:8199/management.html", 8199),
        )
        assertFalse(
            RouterUrlGuard.isLocalManagementNavigation("http://127.0.0.1:8199/other.html#/oauth", 8199),
        )
        assertFalse(
            RouterUrlGuard.isLocalManagementNavigation("http://127.0.0.1:9000/management.html#/oauth", 8199),
        )
    }
}
