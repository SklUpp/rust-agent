package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Test

class DraftStoreTest {
    private fun attachment(name: String): UiAttachment =
        UiAttachment(kind = "image", mime = "image/png", name = name, dataBase64 = "AAAA")

    private fun state(
        sessionId: String?,
        input: String = "",
        attachments: List<UiAttachment> = emptyList(),
    ): AgentChatUiState = AgentChatUiState(
        sessionId = sessionId,
        input = input,
        pendingAttachments = attachments,
    )

    @Test
    fun savedWithoutSaveReturnsEmptyDraft() {
        // DraftStore.kt:20-21 — absent entry defaults to "" to emptyList().
        assertEquals("" to emptyList<UiAttachment>(), DraftStore().saved("s1"))
    }

    @Test
    fun saveThenSavedReturnsInputAndAttachments() {
        val store = DraftStore()
        val attachments = listOf(attachment("a.png"), attachment("b.png"))

        store.saveCurrent(state("s1", input = "hello", attachments = attachments))

        assertEquals("hello" to attachments, store.saved("s1"))
    }

    @Test
    fun draftsAreIsolatedPerSession() {
        val store = DraftStore()
        store.saveCurrent(state("s1", input = "one"))
        store.saveCurrent(state("s2", input = "two", attachments = listOf(attachment("x.png"))))

        assertEquals("one" to emptyList<UiAttachment>(), store.saved("s1"))
        assertEquals("two" to listOf(attachment("x.png")), store.saved("s2"))
    }

    @Test
    fun savingSameSessionOverwritesPreviousDraft() {
        val store = DraftStore()
        store.saveCurrent(state("s1", input = "first"))
        store.saveCurrent(state("s1", input = "second"))

        assertEquals("second" to emptyList<UiAttachment>(), store.saved("s1"))
    }

    @Test
    fun saveWithNullOrBlankSessionIdIsIgnored() {
        // DraftStore.kt:16 — sessionId?.takeIf { it.isNotBlank() } ?: return.
        val store = DraftStore()
        store.saveCurrent(state("s1", input = "kept"))

        store.saveCurrent(state(null, input = "dropped"))
        store.saveCurrent(state("", input = "dropped"))
        store.saveCurrent(state("   ", input = "dropped"))

        assertEquals("kept" to emptyList<UiAttachment>(), store.saved("s1"))
        assertEquals("" to emptyList<UiAttachment>(), store.saved(""))
    }

    @Test
    fun removeClearsOnlyThatSession() {
        val store = DraftStore()
        store.saveCurrent(state("s1", input = "one"))
        store.saveCurrent(state("s2", input = "two"))

        store.remove("s1")

        assertEquals("" to emptyList<UiAttachment>(), store.saved("s1"))
        assertEquals("two" to emptyList<UiAttachment>(), store.saved("s2"))
    }

    @Test
    fun removeAbsentSessionIsNoOp() {
        val store = DraftStore()
        store.saveCurrent(state("s1", input = "one"))

        store.remove("missing")
        store.remove("s1")
        store.remove("s1")

        assertEquals("" to emptyList<UiAttachment>(), store.saved("s1"))
    }
}
