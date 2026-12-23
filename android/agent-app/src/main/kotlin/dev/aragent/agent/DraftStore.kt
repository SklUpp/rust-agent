package dev.aragent.agent

/**
 * Per-session composer drafts (input + staged attachments), saved
 * on switch/create/delete/disconnect and restored on open; an
 * absent entry means an empty draft (new session).
 *
 * Extracted from [AgentChatViewModel] (move-only): text and the
 * attachment list live in [AgentChatUiState] as before; this store
 * only keeps the last-saved snapshot per session id.
 */
internal class DraftStore {
    private val sessionDrafts = mutableMapOf<String, Pair<String, List<UiAttachment>>>()

    fun saveCurrent(snapshot: AgentChatUiState) {
        val sessionId = snapshot.sessionId?.takeIf { it.isNotBlank() } ?: return
        sessionDrafts[sessionId] = snapshot.input to snapshot.pendingAttachments
    }

    fun saved(sessionId: String): Pair<String, List<UiAttachment>> =
        sessionDrafts[sessionId] ?: ("" to emptyList())

    fun remove(sessionId: String) {
        sessionDrafts.remove(sessionId)
    }
}
