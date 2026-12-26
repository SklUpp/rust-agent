package dev.aragent.agent

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AskCardModalTest {

    @Test
    fun modalAlwaysShowsBodyRegardlessOfExpandedState() {
        assertTrue(askCardBodyVisible(modal = true, expanded = true))
        assertTrue(askCardBodyVisible(modal = true, expanded = false))
    }

    @Test
    fun feedShowsBodyOnlyWhileExpanded() {
        assertTrue(askCardBodyVisible(modal = false, expanded = true))
        assertFalse(askCardBodyVisible(modal = false, expanded = false))
    }
}
