package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class TopBarSidebarTitleTest {

    @Test
    fun liveSessionTitleWinsOverAppLabel() {
        // Wave 4: a running turn shows the session's live title, never
        // the static app label while a title exists.
        assertEquals("Fix login flow", topBarTitleText("Fix login flow", "Aragent"))
        assertEquals("Fix login flow", topBarTitleText("  Fix login flow  ", "Aragent"))
    }

    @Test
    fun blankSessionTitleFallsBackToAppLabel() {
        assertEquals("Aragent", topBarTitleText(null, "Aragent"))
        assertEquals("Aragent", topBarTitleText("", "Aragent"))
        assertEquals("Aragent", topBarTitleText("   ", "Aragent"))
    }

    @Test
    fun subtitleIsWorkspaceFolderNameOrNullWhenBlank() {
        assertEquals("rust-agent", topBarSubtitleText("/home/user/rust-agent"))
        assertEquals("rust-agent", topBarSubtitleText("/home/user/rust-agent/"))
        assertEquals("rust-agent", topBarSubtitleText("  /home/user/rust-agent  "))
        assertNull(topBarSubtitleText(""))
        assertNull(topBarSubtitleText("   "))
    }

    @Test
    fun recentSessionMetaJoinsWorkspaceAndAge() {
        assertEquals("rust-agent · 2h", recentSessionMeta("rust-agent", "2h"))
        assertEquals("2h", recentSessionMeta("", "2h"))
        assertEquals("rust-agent", recentSessionMeta("rust-agent", ""))
        assertEquals("", recentSessionMeta(" ", " "))
    }
}
