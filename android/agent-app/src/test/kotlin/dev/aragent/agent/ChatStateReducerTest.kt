package dev.aragent.agent

import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatModelOption
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ToolRun
import dev.aragent.core.chatui.isBenignSkip
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatStateReducerTest {

    private fun msg(id: String, text: String = "", thinking: String = "", streaming: Boolean = false) =
        ChatTimelineItem.Message(
            ChatMessage(id = id, role = "assistant", text = text, thinking = thinking, streaming = streaming),
        )

    @Test
    fun appendedReasoningCreatesThenAppends() {
        val (created, id) = appendedAssistantReasoning(
            timeline = emptyList(), existingId = null, delta = "think", fallbackTs = 7L,
            newId = { "rid" },
        )
        assertEquals("rid", id)
        val createdMsg = (created.single() as ChatTimelineItem.Message).message
        assertEquals("think", createdMsg.thinking)
        assertEquals("", createdMsg.text)
        assertTrue(createdMsg.streaming)
        assertEquals(7L, createdMsg.createdAt)

        val (appended, sameId) = appendedAssistantReasoning(
            timeline = created, existingId = id, delta = " more", fallbackTs = 8L,
        )
        assertEquals(id, sameId)
        assertEquals("think more", (appended.single() as ChatTimelineItem.Message).message.thinking)
    }

    @Test
    fun appendedDeltaUpdatesOnlyTheExistingStreamingRow() {
        val timeline = listOf(
            msg("a", text = "A"),
            msg("s", text = ""),
            ChatTimelineItem.Tool(ToolRun(id = "t1", name = "read", args = "{}")),
        )
        val (updated, id) = appendedAssistantDelta(
            timeline = timeline, existingId = "s", delta = "hi", fallbackTs = 9L,
        )
        assertEquals("s", id)
        assertEquals("A", (updated[0] as ChatTimelineItem.Message).message.text)
        assertEquals("hi", (updated[1] as ChatTimelineItem.Message).message.text)
        assertEquals("t1", (updated[2] as ChatTimelineItem.Tool).tool.id)
    }

    @Test
    fun appendedReasoningWithMissingRowKeepsTimelineAndId() {
        val timeline = listOf(msg("a", text = "x"))
        val (result, id) = appendedAssistantReasoning(
            timeline = timeline, existingId = "gone", delta = "d", fallbackTs = 1L,
        )
        assertEquals(timeline, result)
        assertEquals("gone", id)
    }

    @Test
    fun capTailAppendMatchesCapTailConcatenation() {
        assertEquals("abc", capTailAppend("ab", "c", 3))
        assertEquals("bc", capTailAppend("ab", "c", 2))
        assertEquals("c", capTailAppend("ab", "c", 1))
        assertEquals("bcd", capTailAppend("a", "bcd", 3))
        assertEquals("ab", capTailAppend("ab", "", 8))
        assertEquals(
            capTail("abcdef", 4),
            capTailAppend("ab", "cdef", 4),
        )
    }

    @Test
    fun upsertToolAppendsThenReplacesById() {
        val tool = ToolRun(id = "c1", name = "bash", args = "")
        val appended = upsertTool(emptyList(), tool)
        assertEquals(1, appended.size)

        val updated = tool.copy(output = "out", running = false)
        val replaced = upsertTool(appended, updated)
        assertEquals(1, replaced.size)
        assertEquals("out", (replaced.single() as ChatTimelineItem.Tool).tool.output)
    }

    @Test
    fun detailsRetentionBudgetEvictsOldestFinishedFirst() {
        // Over-budget timelines shed detailsJson from the
        // oldest finished rows; the just-written row always keeps its.
        fun toolRow(id: String, detailsChars: Int, running: Boolean = false) =
            ChatTimelineItem.Tool(
                ToolRun(
                    id = id,
                    name = "read",
                    args = "",
                    running = running,
                    detailsJson = "x".repeat(detailsChars),
                ),
            )
        val half = MAX_RETAINED_DETAILS_CHARS / 2
        var timeline: List<ChatTimelineItem> = listOf(toolRow("old", half), toolRow("run", half, running = true))
        assertEquals(MAX_RETAINED_DETAILS_CHARS, retainedDetailsChars(timeline))

        timeline = upsertTool(
            timeline,
            ToolRun(id = "new", name = "read", args = "", running = false, detailsJson = "y".repeat(half)),
        )
        val byId = timeline.filterIsInstance<ChatTimelineItem.Tool>().associate { it.tool.id to it.tool }
        assertEquals("", byId.getValue("old").detailsJson)
        assertEquals(half, byId.getValue("run").detailsJson.length)
        assertEquals(half, byId.getValue("new").detailsJson.length)
        assertTrue(retainedDetailsChars(timeline) <= MAX_RETAINED_DETAILS_CHARS)
    }

    @Test
    fun finishStreamingClearsFlagAndDropRemovesUnfinalized() {
        val timeline = listOf(msg("a", text = "hi", streaming = true), msg("b", text = "done"))
        val finished = finishStreaming(timeline)
        assertFalse((finished[0] as ChatTimelineItem.Message).message.streaming)
        assertEquals(listOf("b"), dropUnfinalizedStreaming(timeline).map {
            (it as ChatTimelineItem.Message).message.id
        })
    }

    @Test
    fun restoredDraftPrependsAndDeduplicates() {
        assertEquals("one\n\ntwo", restoredDraft("", listOf("one", "two")))
        assertEquals("one", restoredDraft("one", listOf("one")))
        assertEquals("restored\n\ncurrent", restoredDraft("current", listOf("restored")))
        assertEquals("current", restoredDraft("current", listOf("", "  ")))
    }

    @Test
    fun withModelOptionsKeepsSelectionAndSurfacesEmptyList() {
        val state = AgentChatUiState(models = listOf("a-1"), model = "a-1", error = "stale")
        val opts = listOf(
            ChatModelOption(provider = "p", modelId = "b-2"),
            ChatModelOption(provider = "p", modelId = "a-1"),
        )
        val next = withModelOptions(state, opts)
        assertEquals(listOf("a-1", "b-2"), next.models)
        assertEquals("a-1", next.model)
        assertEquals("stale", next.error)
        assertFalse(next.modelsLoading)

        val emptied = withModelOptions(state, emptyList())
        assertEquals("", emptied.model)
        assertEquals(NO_MODELS_ERROR, emptied.error)
    }

    @Test
    fun settleRunningToolsCancelsOnlyUnfinishedRowsAndClearsPartial() {
        val running = ToolRun(
            id = "t1",
            name = "bash",
            args = """{"command":"sleep 60"}""",
            running = true,
            partialOutput = "partial",
            argsPreview = "preview",
            startedAt = 123L,
        )
        val done = ToolRun(id = "t2", name = "read", args = "{}", running = false)
        val timeline = listOf(ChatTimelineItem.Tool(running), ChatTimelineItem.Tool(done), msg("m", text = "ok"))

        val settled = settleRunningTools(timeline)
        val settledRunning = (settled[0] as ChatTimelineItem.Tool).tool
        assertFalse(settledRunning.running)
        assertTrue(settledRunning.isError)
        assertEquals("Cancelled", settledRunning.errorCode)
        assertEquals("", settledRunning.partialOutput)
        assertEquals("", settledRunning.argsPreview)
        assertEquals(123L, settledRunning.finishedAt)
        assertTrue(settledRunning.isBenignSkip())

        val settledDone = (settled[1] as ChatTimelineItem.Tool).tool
        assertEquals(done, settledDone)
        assertEquals(timeline[2], settled[2])
    }

    @Test
    fun droppedQueuedPromptRestoresOnlyWhenRequested() {
        val chip = UiQueuedPrompt(
            promptId = "p1",
            text = "hello",
            attachments = listOf(UiAttachment(kind = "image", mime = "image/png")),
        )
        val keep = UiQueuedPrompt(promptId = "p2", text = "stay")
        val state = AgentChatUiState(
            queuedPrompts = listOf(chip, keep),
            input = "draft",
            pendingAttachments = listOf(UiAttachment(kind = "file", mime = "text/plain")),
        )

        val silent = stateAfterQueuedPromptDropped(state, "p1", restoreToDraft = false)
        assertEquals(listOf(keep), silent.queuedPrompts)
        assertEquals("draft", silent.input)
        assertEquals(1, silent.pendingAttachments.size)

        val restored = stateAfterQueuedPromptDropped(state, "p1", restoreToDraft = true)
        assertEquals(listOf(keep), restored.queuedPrompts)
        assertEquals("hello\n\ndraft", restored.input)
        assertEquals(2, restored.pendingAttachments.size)

        val unknown = stateAfterQueuedPromptDropped(state, "missing", restoreToDraft = true)
        assertEquals(state, unknown)
    }

    @Test
    fun reconciledQueueRestoresVanishedDraftAndCapsAttachments() {
        val chip = UiQueuedPrompt(
            promptId = "p1", text = "hello",
            attachments = listOf(UiAttachment(kind = "image", mime = "image/png")),
        )
        val keep = UiQueuedPrompt(promptId = "p2", text = "stay")
        val state = AgentChatUiState(queuedPrompts = listOf(chip, keep), input = "draft")
        val next = reconciledQueueAfterCancel(state, listOf(keep))
        assertEquals(listOf(keep), next.queuedPrompts)
        assertEquals("hello\n\ndraft", next.input)
        assertEquals(1, next.pendingAttachments.size)
    }

    @Test
    fun reconciledQueuePreservesChipsParkedAfterSnapshotFetch() {
        // ATT-33 Block 0: a chip parked after the queue.list fetch (new
        // turn started during the 500ms second pass) is not in the
        // stale server snapshot and must survive untouched, while the
        // known vanished chip still restores to the draft.
        val known = UiQueuedPrompt(promptId = "p1", text = "old")
        val fresh = UiQueuedPrompt(promptId = "p2", text = "new turn")
        val state = AgentChatUiState(queuedPrompts = listOf(known, fresh), input = "draft")
        val next = reconciledQueueAfterCancel(
            state,
            serverQueue = emptyList(),
            knownPromptIds = setOf("p1"),
        )
        assertEquals(listOf(fresh), next.queuedPrompts)
        assertEquals("old\n\ndraft", next.input)
    }

    private fun model(id: String, levels: List<String> = emptyList()) = ChatModelOption(
        provider = "p",
        modelId = id,
        reasoning = if (levels.isEmpty()) null else true,
        thinkingLevels = levels,
    )

    @Test
    fun withSelectedModelResetsStaleCustomToBuiltinHigh() {
        val state = AgentChatUiState(
            modelOptions = listOf(model("m", listOf("low", "medium", "high"))),
            model = "old",
            thinkingLevel = "turbo",
            customThinkingLevel = "turbo",
        )

        val next = withSelectedModel(state, "m")

        assertEquals("m", next.model)
        assertEquals("high", next.thinkingLevel)
        assertNull(next.customThinkingLevel)
    }

    @Test
    fun withSelectedModelKeepsDeclaredSelectionAndDropsStaleCustom() {
        val state = AgentChatUiState(
            modelOptions = listOf(model("m", listOf("low", "medium", "high"))),
            model = "old",
            thinkingLevel = "low",
            customThinkingLevel = "turbo",
        )

        val next = withSelectedModel(state, "m")

        assertEquals("low", next.thinkingLevel)
        assertNull(next.customThinkingLevel)
    }

    @Test
    fun withSelectedModelFallsBackToFirstLevelWhenNoHighBuiltin() {
        val state = AgentChatUiState(
            modelOptions = listOf(model("m", listOf("low", "medium"))),
            model = "old",
            thinkingLevel = "turbo",
            customThinkingLevel = "turbo",
        )

        val next = withSelectedModel(state, "m")

        assertEquals("low", next.thinkingLevel)
        assertNull(next.customThinkingLevel)
    }

    @Test
    fun withSelectedModelKeepsDeclaredCustomAndClearsBuiltinHigh() {
        val declared = AgentChatUiState(
            modelOptions = listOf(model("m", listOf("turbo", "high"))),
            model = "old",
            thinkingLevel = "turbo",
            customThinkingLevel = "turbo",
        )
        val declaredNext = withSelectedModel(declared, "m")
        assertEquals("turbo", declaredNext.thinkingLevel)
        assertEquals("turbo", declaredNext.customThinkingLevel)

        val builtinHigh = AgentChatUiState(
            modelOptions = listOf(model("m", listOf("low", "high"))),
            model = "old",
            thinkingLevel = "low",
            customThinkingLevel = "high",
        )
        val builtinNext = withSelectedModel(builtinHigh, "m")
        assertEquals("low", builtinNext.thinkingLevel)
        assertNull(builtinNext.customThinkingLevel)
    }

    @Test
    fun sessionBusyOwnersStayBusyUntilLastOwnerReleases() {
        val owners = SessionBusyOwners()
        val outer = owners.acquire()
        val inner = owners.acquire()
        val third = owners.acquire()

        assertFalse(owners.release(inner))
        assertFalse(owners.release(inner))
        assertFalse(owners.release(outer))
        assertTrue(owners.release(third))
        assertFalse(owners.release(third))

        val stale = owners.acquire()
        owners.reset()
        assertFalse(owners.release(stale))
    }

    @Test
    fun withSelectedModelSelectsBuiltinHighWhenCurrentInvalid() {
        // custom == built-in "high" with a stale current level: the
        // custom shadow clears and "high" is selected as built-in.
        val state = AgentChatUiState(
            modelOptions = listOf(model("m", listOf("low", "high"))),
            model = "old",
            thinkingLevel = "bogus",
            customThinkingLevel = "high",
        )
        val next = withSelectedModel(state, "m")
        assertEquals("high", next.thinkingLevel)
        assertNull(next.customThinkingLevel)
    }

    @Test
    fun withSelectedModelPreservesCustomWithoutLadder() {
        // No declared levels: the custom level cannot be judged
        // stale, so it is kept as both custom and effective level.
        val state = AgentChatUiState(
            modelOptions = listOf(model("m", emptyList())),
            model = "old",
            thinkingLevel = "turbo",
            customThinkingLevel = "turbo",
        )
        val next = withSelectedModel(state, "m")
        assertEquals("turbo", next.thinkingLevel)
        assertEquals("turbo", next.customThinkingLevel)
    }

    @Test
    fun cancelledAskQueueMarksEveryAskAndPreservesOrder() {
        val effective = listOf(
            UiAsk(requestId = "q1"),
            UiAsk(requestId = "q2", cancelled = true),
            UiAsk(requestId = "q3"),
        )
        val cancelled = cancelledAskQueue(effective)
        assertEquals(listOf("q1", "q2", "q3"), cancelled.map { it.requestId })
        assertTrue(cancelled.all { it.cancelled })
        assertTrue(cancelledAskQueue(emptyList()).isEmpty())
    }

    @Test
    fun rewindConfirmGatesBusyAndFailedPreview() {
        fun gate(
            busy: Boolean = false,
            mode: RewindMode = RewindMode.Both,
            loading: Boolean = false,
            failed: Boolean = false,
            present: Boolean = true,
            blank: Boolean = false,
        ) = rewindConfirmEnabled(busy, mode, RewindPreviewUi(loading, failed, present, blank))

        assertTrue(gate())
        assertFalse(gate(busy = true))
        assertFalse(gate(loading = true))
        assertFalse(gate(failed = true))
        assertFalse(gate(present = false))
        assertFalse(gate(blank = true))
        assertTrue(gate(mode = RewindMode.FilesOnly))
        // ChatOnly needs no file preview, even a failed one.
        assertTrue(gate(mode = RewindMode.ChatOnly, failed = true, present = false, blank = true))
        assertFalse(gate(mode = RewindMode.ChatOnly, busy = true))
    }

    @Test
    fun sessionBusyStaleReleaseAfterResetCannotClearNewOwner() {
        val owners = SessionBusyOwners()
        val stale = owners.acquire()
        owners.reset()
        val fresh = owners.acquire()
        assertFalse(owners.release(stale))
        assertTrue(owners.release(fresh))
    }
}
