package dev.aragent.core.data

import dev.aragent.core.data.rpc.ExtensionUiRequest
import dev.aragent.core.data.rpc.ExtensionUiResponse
import dev.aragent.core.data.rpc.RpcCommand
import dev.aragent.core.data.rpc.RpcFrame
import dev.aragent.core.data.rpc.RpcJson
import dev.aragent.core.data.rpc.RpcTodoItem
import dev.aragent.core.data.rpc.RpcTodoPhase
import dev.aragent.core.data.rpc.textContent
import dev.aragent.core.data.rpc.thinkingContent
import dev.aragent.core.data.rpc.toJson
import dev.aragent.core.data.rpc.toWireJson
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
class RpcModelsTest {

    @Test
    fun promptEncodesDiscriminatorAndOmitsNulls() {
        val json = RpcCommand.Prompt(message = "hello").toJson()
        val objectValue = RpcJson.parseToJsonElement(json).jsonObject

        assertEquals("prompt", objectValue["type"]?.jsonPrimitive?.contentOrNull)
        assertEquals("hello", objectValue["message"]?.jsonPrimitive?.contentOrNull)
        assertFalse(json.contains("\"id\""))
        assertFalse(json.contains("images"))
    }

    @Test
    fun forkEncodesDiscriminatorAndSessionPath() {
        val json = RpcCommand.Fork(
            sessionPath = "/sessions/source.jsonl",
            name = "alternate",
        ).toJson()
        val objectValue = RpcJson.parseToJsonElement(json).jsonObject

        assertEquals("fork", objectValue["type"]?.jsonPrimitive?.contentOrNull)
        assertEquals(
            "/sessions/source.jsonl",
            objectValue["sessionPath"]?.jsonPrimitive?.contentOrNull,
        )
        assertEquals("alternate", objectValue["name"]?.jsonPrimitive?.contentOrNull)
        assertFalse(json.contains("\"id\""))
    }

    @Test
    fun extensionUiResponseUsesSnakeCaseTimeout() {
        val json = ExtensionUiResponse(
            id = "ui-1",
            confirmed = true,
            timedOut = true,
        ).toWireJson()
        val objectValue = RpcJson.parseToJsonElement(json).jsonObject

        assertEquals("extension_ui_response", objectValue["type"]?.jsonPrimitive?.contentOrNull)
        assertEquals("ui-1", objectValue["id"]?.jsonPrimitive?.contentOrNull)
        assertTrue(objectValue["confirmed"]?.jsonPrimitive?.boolean == true)
        assertTrue(objectValue["timed_out"]?.jsonPrimitive?.boolean == true)
    }

    @Test
    fun extensionUiRequestMapsDialogFields() {
        val request = RpcJson.decodeFromString(
            ExtensionUiRequest.serializer(),
            """{"type":"extension_ui_request","id":"ui-2","method":"confirm",""" +
                """"title":"Approve tool execution","message":"Run rm -rf?","timeout":30000}""",
        )

        assertEquals("ui-2", request.id)
        assertEquals("confirm", request.method)
        assertEquals("Approve tool execution", request.title)
        assertEquals(30_000L, request.timeout)
    }

    @Test
    fun messageContentExtractsTextAndThinking() {
        val content = RpcJson.parseToJsonElement(
            """[{"type":"thinking","thinking":"plan"},{"type":"text","text":"answer"}]""",
        )

        assertEquals("answer", content.textContent())
        assertEquals("plan", content.thinkingContent())
        assertEquals("plain", JsonPrimitive("plain").textContent())
    }

    @Test
    fun newParityCommandsEncodeExpectedWireDiscriminatorsAndFields() {
        val commands = listOf(
            RpcCommand.SetFastMode(id = "r1", enabled = true) to "set_fast_mode",
            RpcCommand.SetSteeringMode(id = "r2", mode = "one-at-a-time") to "set_steering_mode",
            RpcCommand.SetFollowUpMode(id = "r3", mode = "all") to "set_follow_up_mode",
            RpcCommand.SetInterruptMode(id = "r4", mode = "immediate") to "set_interrupt_mode",
            RpcCommand.SetAutoRetry(id = "r5", enabled = false) to "set_auto_retry",
            RpcCommand.AbortRetry(id = "r6") to "abort_retry",
            RpcCommand.GetSubagentMessages(id = "r7", subagentId = "sub-1", fromByte = 64L) to "get_subagent_messages",
            RpcCommand.GetBranchMessages(id = "r8") to "get_branch_messages",
            RpcCommand.GetAdvisorStatus(id = "r9") to "get_advisor_status",
            RpcCommand.AbortAndPrompt(id = "r10", message = "switch") to "abort_and_prompt",
            RpcCommand.CycleModel(id = "r11") to "cycle_model",
            RpcCommand.CycleThinkingLevel(id = "r12") to "cycle_thinking_level",
            RpcCommand.GetLoginProviders(id = "r13") to "get_login_providers",
            RpcCommand.Login(id = "r14", providerId = "anthropic") to "login",
        )
        for ((cmd, expectedType) in commands) {
            val obj = RpcJson.parseToJsonElement(cmd.toJson()).jsonObject
            assertEquals(expectedType, obj["type"]?.jsonPrimitive?.contentOrNull)
        }

        val todosJson = RpcCommand.SetTodos(
            id = "t1",
            phases = listOf(
                RpcTodoPhase(
                    name = "Build",
                    tasks = listOf(RpcTodoItem(content = "Compile", status = "in_progress")),
                ),
            ),
        ).toJson()
        val todosObj = RpcJson.parseToJsonElement(todosJson).jsonObject
        assertEquals("set_todos", todosObj["type"]?.jsonPrimitive?.contentOrNull)
        assertEquals(1, todosObj["phases"]?.jsonArray?.size)
    }

    @Test
    fun queueAndSideQuestionCommandsEncodeExpectedFields() {
        val btw = RpcJson.parseToJsonElement(
            RpcCommand.Btw(id = "b1", question = "why?").toJson(),
        ).jsonObject
        assertEquals("btw", btw["type"]?.jsonPrimitive?.contentOrNull)
        assertEquals("why?", btw["question"]?.jsonPrimitive?.contentOrNull)

        val queue = RpcJson.parseToJsonElement(RpcCommand.GetQueue(id = "q1").toJson()).jsonObject
        assertEquals("get_queue", queue["type"]?.jsonPrimitive?.contentOrNull)

        val breakdown = RpcJson.parseToJsonElement(
            RpcCommand.GetContextBreakdown(id = "c1").toJson(),
        ).jsonObject
        assertEquals("get_context_breakdown", breakdown["type"]?.jsonPrimitive?.contentOrNull)

        val remove = RpcJson.parseToJsonElement(
            RpcCommand.RemoveQueued(id = "q2", queue = "steering", index = 1).toJson(),
        ).jsonObject
        assertEquals("remove_queued", remove["type"]?.jsonPrimitive?.contentOrNull)
        assertEquals("steering", remove["queue"]?.jsonPrimitive?.contentOrNull)
        assertEquals(1, remove["index"]?.jsonPrimitive?.int)
    }

    @Test
    fun sessionStateQueuesAndDialogOptionDetailsDecode() {
        val state = RpcJson.decodeFromString(
            dev.aragent.core.data.rpc.RpcSessionState.serializer(),
            """{"sessionId":"s1","queuedMessageCount":2,"queuedSteering":["steer"],""" +
                """"queuedFollowUp":["follow"]}""",
        )
        assertEquals("s1", state.sessionId)
        assertEquals(2, state.queuedMessageCount)
        assertEquals(listOf("steer"), state.queuedSteering)
        assertEquals(listOf("follow"), state.queuedFollowUp)

        val request = RpcJson.decodeFromString(
            ExtensionUiRequest.serializer(),
            """{"type":"extension_ui_request","id":"ui-3","method":"select","options":["Fast","Other (type your own)"],""" +
                """"optionDetails":[{"description":"Lowest latency"},{}]}""",
        )
        assertEquals(2, request.optionDetails.size)
        assertEquals(
            "Lowest latency",
            (request.optionDetails.first() as kotlinx.serialization.json.JsonObject)["description"]
                ?.jsonPrimitive?.contentOrNull,
        )
    }

    @Test
    fun retryAndOpenUrlFramesDecodeFields() {
        val retry = RpcJson.decodeFromString(
            RpcFrame.serializer(),
            """{"type":"auto_retry_start","attempt":2,"maxAttempts":3,"delayMs":2000,"errorMessage":"429"}""",
        )
        assertEquals(2, retry.attempt)
        assertEquals(3, retry.maxAttempts)
        assertEquals(2000L, retry.delayMs)
        assertEquals("429", retry.errorMessage)

        val openUrl = RpcJson.decodeFromString(
            RpcFrame.serializer(),
            """{"type":"extension_ui_request","id":"auth-1","method":"open_url","url":"https://example.com","instructions":"Login"}""",
        )
        assertEquals("open_url", openUrl.method)
        assertEquals("https://example.com", openUrl.url)
        assertEquals("Login", openUrl.instructions)
    }
}
