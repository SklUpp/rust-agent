package dev.aragent.agent

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TodoBarItemDimmedTest {

    @Test
    fun completedAndAbandonedAreDimmed() {
        assertTrue(todoBarItemDimmed("completed"))
        assertTrue(todoBarItemDimmed("abandoned"))
    }

    @Test
    fun pendingIsDimmed() {
        assertTrue(todoBarItemDimmed("pending"))
    }

    @Test
    fun inProgressStaysBright() {
        assertFalse(todoBarItemDimmed("in_progress"))
    }

    @Test
    fun blockedKeepsErrorTreatmentNotDimmed() {
        assertFalse(todoBarItemDimmed("blocked"))
    }

    @Test
    fun unknownStatusesFallThroughToPendingDimming() {
        assertTrue(todoBarItemDimmed(""))
        assertTrue(todoBarItemDimmed("something_else"))
    }
}
