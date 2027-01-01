package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TodoFloatingBarTest {

    private fun item(status: String, content: String = "task", blocker: String = "") =
        TodoUiItem(content = content, status = status, blocker = blocker)

    @Test
    fun doneCountIncludesCompletedAndTerminalStatesOnly() {
        val items = listOf(
            item("completed"),
            item("abandoned"),
            item("skipped"),
            item("in_progress"),
            item("pending"),
            item("blocked"),
        )
        assertEquals(3, todoDoneCount(items))
        assertEquals(0, todoDoneCount(emptyList()))
    }

    @Test
    fun progressFractionIsClampedAndZeroForEmptyTotal() {
        assertEquals(0f, todoProgressFraction(0, 0), 0.0001f)
        assertEquals(0f, todoProgressFraction(3, 0), 0.0001f)
        assertEquals(0f, todoProgressFraction(0, 4), 0.0001f)
        assertEquals(0.5f, todoProgressFraction(2, 4), 0.0001f)
        assertEquals(1f, todoProgressFraction(4, 4), 0.0001f)
        assertEquals(1f, todoProgressFraction(9, 4), 0.0001f)
    }

    @Test
    fun changeKeyIsStableForEqualSnapshotsAndSensitiveToChanges() {
        val first = listOf(item("pending", "a"), item("in_progress", "b", "blocked on x"))
        val equal = listOf(item("pending", "a"), item("in_progress", "b", "blocked on x"))
        assertEquals(todoItemsChangeKey(first), todoItemsChangeKey(equal))
        assertEquals("", todoItemsChangeKey(emptyList()))

        val statusChanged = listOf(item("completed", "a"), item("in_progress", "b", "blocked on x"))
        assertFalse(todoItemsChangeKey(first) == todoItemsChangeKey(statusChanged))

        val blockerChanged = listOf(item("pending", "a"), item("in_progress", "b"))
        assertFalse(todoItemsChangeKey(first) == todoItemsChangeKey(blockerChanged))
    }

    @Test
    fun previewOnlyOnRealChangeAfterFirstSnapshotAndNeverWhenManuallyExpanded() {
        // First snapshot: recorded, never previewed.
        assertFalse(shouldPreviewTodoChange(null, "k1", manuallyExpanded = false))
        // Unchanged snapshot: no preview.
        assertFalse(shouldPreviewTodoChange("k1", "k1", manuallyExpanded = false))
        // Real change while collapsed: preview.
        assertTrue(shouldPreviewTodoChange("k1", "k2", manuallyExpanded = false))
        // Real change while manually expanded: manual state already wins.
        assertFalse(shouldPreviewTodoChange("k1", "k2", manuallyExpanded = true))
    }
}
