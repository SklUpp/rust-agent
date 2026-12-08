package dev.aragent.core.data

import dev.aragent.core.data.rpc.AgentBackend
import dev.aragent.core.data.rpc.AgentRepository
import dev.aragent.core.data.rpc.RpcCommand
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class AgentRepositoryTest {

    private class FakeBackend : AgentBackend {
        override val frames = MutableSharedFlow<String>(extraBufferCapacity = 8)
        var sendResult = """{"ok":true}"""
        var stateResult = """{"sessionId":"s1"}"""
        var messagesResult = """{"messages":[]}"""
        var routerStatusResult = """{"status":"stopped"}"""

        val sent = mutableListOf<String>()

        override fun sendCommand(commandJson: String): String {
            sent += commandJson
            return sendResult
        }

        override fun getState(): String = stateResult

        override fun getMessages(): String = messagesResult

        override fun setForegroundActive(active: Boolean) = Unit

        override fun cancelTurn(): String = """{"ok":true}"""

        override fun startRuntime(configJson: String): String = """{"ok":true}"""

        override fun routerStatus(): String = routerStatusResult

        override fun startRouter(configJson: String): String = """{"status":"running","baseUrl":"http://127.0.0.1:8199"}"""

        override fun stopRouter(): Int = 0
    }

    @Test
    fun sendForwardsEncodedCommand() = runTest {
        val backend = FakeBackend()
        val repository = AgentRepository(backend)

        assertTrue(repository.send(RpcCommand.Prompt(message = "hi")).isSuccess)

        assertEquals(1, backend.sent.size)
        assertTrue(backend.sent.single().contains("\"type\":\"prompt\""))
    }

    @Test
    fun nativeErrorEnvelopeBecomesFailure() = runTest {
        val backend = FakeBackend()
        backend.sendResult = """{"ok":false,"error":"boom"}"""
        val repository = AgentRepository(backend)

        val result = repository.send(RpcCommand.GetState())

        assertTrue(result.isFailure)
        assertEquals("boom", result.exceptionOrNull()?.message)
    }

    @Test
    fun stateAndMessagesReturnParsedPayload() = runTest {
        val repository = AgentRepository(FakeBackend())

        val state = repository.state().getOrThrow().jsonObject
        val messages = repository.messages().getOrThrow().jsonObject

        assertEquals("s1", state["sessionId"]?.jsonPrimitive?.content)
        assertTrue(messages.containsKey("messages"))
    }

    @Test
    fun routerErrorStatusBecomesFailure() = runTest {
        val backend = FakeBackend()
        backend.routerStatusResult = """{"status":"error","error":"port busy"}"""
        val repository = AgentRepository(backend)

        val result = repository.routerStatus()

        assertTrue(result.isFailure)
        assertEquals("port busy", result.exceptionOrNull()?.message)
    }
}
