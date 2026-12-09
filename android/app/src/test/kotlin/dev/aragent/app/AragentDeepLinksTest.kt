package dev.aragent.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class AragentDeepLinksTest {

    @Test
    fun ignoresMissingBlankAndForeignSchemes() {
        assertNull(AragentDeepLinks.parse(null))
        assertNull(AragentDeepLinks.parse(""))
        assertNull(AragentDeepLinks.parse("   "))
        assertNull(AragentDeepLinks.parse("https://chat"))
        assertNull(AragentDeepLinks.parse("aragent://"))
        assertNull(AragentDeepLinks.parse("aragent://unknown"))
    }

    @Test
    fun parsesEachDestinationHost() {
        listOf("chat", "projects", "sessions", "router").forEach { route ->
            assertEquals(
                AragentDeepLink.Destination(route),
                AragentDeepLinks.parse("aragent://$route"),
            )
        }
    }

    @Test
    fun lowercasesSchemeAndHost() {
        assertEquals(
            AragentDeepLink.Destination("sessions"),
            AragentDeepLinks.parse("ARAGENT://Sessions"),
        )
    }

    @Test
    fun parsesOpaqueForm() {
        assertEquals(
            AragentDeepLink.Destination("chat"),
            AragentDeepLinks.parse("aragent:chat"),
        )
    }

    @Test
    fun parsesSettingsTab() {
        assertEquals(
            AragentDeepLink.Settings("inspector"),
            AragentDeepLinks.parse("aragent://settings?tab=inspector"),
        )
    }

    @Test
    fun settingsWithoutUsableTabHasNullTab() {
        assertEquals(AragentDeepLink.Settings(null), AragentDeepLinks.parse("aragent://settings"))
        assertEquals(AragentDeepLink.Settings(null), AragentDeepLinks.parse("aragent://settings?tab="))
        assertEquals(AragentDeepLink.Settings(null), AragentDeepLinks.parse("aragent://settings?other=1"))
    }

    @Test
    fun decodesTabParameter() {
        assertEquals(
            AragentDeepLink.Settings("theme picker"),
            AragentDeepLinks.parse("aragent://settings?tab=theme%20picker"),
        )
    }

    @Test
    fun toleratesTrailingSlashes() {
        assertEquals(
            AragentDeepLink.Destination("projects"),
            AragentDeepLinks.parse("aragent://projects/"),
        )
        assertEquals(
            AragentDeepLink.Destination("chat"),
            AragentDeepLinks.parse("aragent://chat///"),
        )
    }

    @Test
    fun findsTheTabAmongOtherParameters() {
        assertEquals(
            AragentDeepLink.Settings("logs"),
            AragentDeepLinks.parse("aragent://settings?x=1&tab=logs&y=2"),
        )
    }

    @Test
    fun parsesSessionFallback() {
        assertEquals(
            AragentDeepLink.Session("abc123"),
            AragentDeepLinks.parse("aragent://session/abc123"),
        )
        assertNull(AragentDeepLinks.parse("aragent://session/"))
    }
}
