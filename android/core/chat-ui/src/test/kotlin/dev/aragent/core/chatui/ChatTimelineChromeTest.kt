package dev.aragent.core.chatui

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatTimelineChromeTest {

    @Test
    fun compactHeaderHiddenWithoutAdvisorOrStatus() {
        assertFalse(assistantCompactHeaderVisible(isAdvisor = false, hasStatus = false))
    }

    @Test
    fun compactHeaderShownForAdvisorOrStatus() {
        assertTrue(assistantCompactHeaderVisible(isAdvisor = true, hasStatus = false))
        assertTrue(assistantCompactHeaderVisible(isAdvisor = false, hasStatus = true))
        assertTrue(assistantCompactHeaderVisible(isAdvisor = true, hasStatus = true))
    }
}
