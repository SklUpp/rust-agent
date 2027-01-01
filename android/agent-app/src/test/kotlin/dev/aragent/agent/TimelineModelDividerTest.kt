package dev.aragent.agent

import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatTimelineItem
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class TimelineModelDividerTest {

    private val projector = TimelineProjector(nowMs = { 999L })

    private fun assistantWithModel(
        id: String,
        text: String,
        model: String?,
        turnId: String = "turn-1",
    ) = ChatTimelineItem.Message(
        ChatMessage(
            id = id,
            role = "assistant",
            text = text,
            turnId = turnId,
            model = model,
        ),
    )

    @Test
    fun modelDividerInsertedOnConsecutiveAssistantModelChange() {
        val timeline = listOf(
            ChatTimelineItem.Message(
                ChatMessage(id = "u1", role = "user", text = "hi", turnId = "t1"),
            ),
            assistantWithModel("a1", "one", "p/m1", turnId = "t1"),
            ChatTimelineItem.Message(
                ChatMessage(id = "u2", role = "user", text = "next", turnId = "t2"),
            ),
            assistantWithModel("a2", "two", "p/m2", turnId = "t2"),
            assistantWithModel("a3", "three", "p/m2", turnId = "t2"),
            assistantWithModel("a4", "four", null, turnId = "t2"),
            assistantWithModel("a5", "five", "p/m3", turnId = "t2"),
        )
        val rows = buildTimelineRows(timeline, running = false)
        val dividers = rows.filterIsInstance<TimelineRow.ModelDivider>()
        assertEquals(listOf("p/m2", "p/m3"), dividers.map { it.model })
        assertEquals(
            listOf("model-divider-a2", "model-divider-a5"),
            dividers.map { it.key },
        )
        // Existing row keys are untouched; a model switch between turns
        // lands right under the previous turn footer, before the next
        // user prompt.
        assertEquals("a2", dividers.first().anchorKey)
        assertEquals(
            listOf(
                "u1", "a1", "turn-meta-a1",
                "u2", "a2", "a3", "a4", "a5", "turn-meta-a5",
            ),
            rows.filterNot { it is TimelineRow.ModelDivider }.map { it.key },
        )
        val a2DividerIndex = rows.indexOfFirst { it.key == "model-divider-a2" }
        assertEquals("turn-meta-a1", rows[a2DividerIndex - 1].key)
        assertEquals("u2", rows[a2DividerIndex + 1].key)
        val a5DividerIndex = rows.indexOfFirst { it.key == "model-divider-a5" }
        assertEquals("a4", rows[a5DividerIndex - 1].key)
        assertEquals("a5", rows[a5DividerIndex + 1].key)
    }

    @Test
    fun modelDividerOnSameModelKeepsRowsUntouched() {
        val timeline = listOf(
            ChatTimelineItem.Message(
                ChatMessage(id = "u1", role = "user", text = "hi", turnId = "t1"),
            ),
            assistantWithModel("a1", "one", "p/m1", turnId = "t1"),
            ChatTimelineItem.Message(
                ChatMessage(id = "u2", role = "user", text = "again", turnId = "t2"),
            ),
            assistantWithModel("a2", "two", "p/m1", turnId = "t2"),
        )
        val rows = buildTimelineRows(timeline, running = false)
        assertTrue(rows.none { it is TimelineRow.ModelDivider })
    }

    @Test
    fun projectFeedInsertsModelDividerAcrossCachedHistoryBoundary() {
        val history = listOf(
            ChatTimelineItem.Message(
                ChatMessage(id = "u-1", role = "user", text = "first", turnId = "t1"),
            ),
            assistantWithModel("a-1", "done one", "p/m1", turnId = "t1"),
        )
        fun tail(text: String) = listOf(
            ChatTimelineItem.Message(
                ChatMessage(id = "u-2", role = "user", text = "second", turnId = "t2"),
            ),
            assistantWithModel("a-2", text, "p/m2", turnId = "t2"),
        )
        val first = projector.projectFeed(history + tail("stream"), running = true)
        val secondTimeline = history + tail("stream more")
        val second = projector.projectFeed(secondTimeline, running = true)

        // Cached history rows are reused untouched; only the boundary
        // divider and the active tail are new.
        assertSame(
            first.rows.first { it is TimelineRow.Entry && it.key == "a-1" },
            second.rows.first { it is TimelineRow.Entry && it.key == "a-1" },
        )
        val divider = second.rows.filterIsInstance<TimelineRow.ModelDivider>().single()
        assertEquals("p/m2", divider.model)
        assertEquals("a-2", divider.anchorKey)
        assertEquals("model-divider-a-2", divider.key)
        assertEquals(buildTimelineRows(secondTimeline, running = true), second.rows)
    }
}
