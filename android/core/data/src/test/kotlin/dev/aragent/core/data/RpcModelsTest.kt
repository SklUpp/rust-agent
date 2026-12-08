package dev.aragent.core.data

import dev.aragent.core.data.rpc.ExtensionUiRequest
import dev.aragent.core.data.rpc.ExtensionUiResponse
import dev.aragent.core.data.rpc.RpcCommand
import dev.aragent.core.data.rpc.RpcJson
import dev.aragent.core.data.rpc.textContent
import dev.aragent.core.data.rpc.thinkingContent
import dev.aragent.core.data.rpc.toJson
import dev.aragent.core.data.rpc.toWireJson
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.contentOrNull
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
}
