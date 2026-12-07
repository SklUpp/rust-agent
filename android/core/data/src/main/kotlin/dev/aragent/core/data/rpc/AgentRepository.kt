package dev.aragent.core.data.rpc

import dev.aragent.core.data.router.RuntimeConfig
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.mapNotNull
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive

/** Transport implemented by the bound `AgentForegroundService`. */
interface AgentBackend {
    val frames: SharedFlow<String>

    fun sendCommand(commandJson: String): String
    fun getState(): String
    fun getMessages(): String
    fun setForegroundActive(active: Boolean)
    fun cancelTurn(): String
    fun startRuntime(configJson: String): String
    fun routerStatus(): String
    fun startRouter(configJson: String): String
    fun stopRouter(): Int
}

/**
 * Typed facade over [AgentBackend]. Blocking binder/JNI calls run on
 * [Dispatchers.IO]; frames are decoded defensively so an unknown or partial
 * native frame never crashes the UI.
 */
class AgentRepository(
    private val backend: AgentBackend,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) {

    val frames: Flow<RpcFrame> = backend.frames.mapNotNull { raw -> decodeFrame(raw) }

    val dialogs: Flow<ExtensionUiRequest> = backend.frames.mapNotNull { raw -> decodeDialog(raw) }

    fun setForegroundActive(active: Boolean) = backend.setForegroundActive(active)

    suspend fun send(command: RpcCommand): Result<Unit> = io {
        requireEnvelope(backend.sendCommand(command.toJson()))
    }

    suspend fun cancelTurn(): Result<Unit> = io {
        requireEnvelope(backend.cancelTurn())
    }

    suspend fun respondToDialog(response: ExtensionUiResponse): Result<Unit> = io {
        // extension_ui_response is a side-channel control frame, not a command.
        requireEnvelope(backend.sendCommand(response.toWireJson()))
    }

    suspend fun startRuntime(config: RuntimeConfig): Result<Unit> = startRuntime(config.toJson())

    suspend fun startRuntime(configJson: String): Result<Unit> = io {
        requireEnvelope(backend.startRuntime(configJson))
    }

    suspend fun state(): Result<JsonElement> = io { requirePayload(backend.getState()) }

    suspend fun messages(): Result<JsonElement> = io { requirePayload(backend.getMessages()) }

    suspend fun routerStatus(): Result<JsonElement> = io {
        val element = RpcJson.parseToJsonElement(backend.routerStatus())
        if ((element as? JsonObject)?.get("status")?.jsonPrimitive?.contentOrNull == "error") {
            error(element.envelopeError() ?: "router error")
        }
        element
    }

    suspend fun startRouter(configJson: String): Result<JsonObject> = io {
        val element = RpcJson.parseToJsonElement(backend.startRouter(configJson))
        val objectValue = element as? JsonObject ?: error("invalid router response")
        if (objectValue["status"]?.jsonPrimitive?.contentOrNull == "error") {
            error(objectValue["error"]?.jsonPrimitive?.contentOrNull ?: "router start failed")
        }
        objectValue
    }

    suspend fun stopRouter(): Result<Int> = io { backend.stopRouter() }

    private fun requireEnvelope(raw: String) {
        val element = RpcJson.parseToJsonElement(raw)
        val ok = (element as? JsonObject)
            ?.get("ok")?.jsonPrimitive?.booleanOrNull == true
        if (!ok) error(element.envelopeError() ?: "native request failed")
    }

    private fun requirePayload(raw: String): JsonElement {
        val element = RpcJson.parseToJsonElement(raw)
        if (element.isErrorEnvelope()) {
            error(element.envelopeError() ?: "native request failed")
        }
        return element
    }

    private fun decodeFrame(raw: String): RpcFrame? =
        runCatching { RpcJson.decodeFromString(RpcFrame.serializer(), raw) }.getOrNull()

    private fun decodeDialog(raw: String): ExtensionUiRequest? {
        val element = runCatching { RpcJson.parseToJsonElement(raw) }.getOrNull()
        val objectValue = element as? JsonObject ?: return null
        if (objectValue["type"]?.jsonPrimitive?.contentOrNull != RpcFrameTypes.EXTENSION_UI_REQUEST) {
            return null
        }
        val method = objectValue["method"]?.jsonPrimitive?.contentOrNull ?: return null
        if (method == RpcFrameTypes.EXTENSION_UI_CANCEL || method == "notify") return null
        return runCatching {
            RpcJson.decodeFromJsonElement(ExtensionUiRequest.serializer(), objectValue)
        }.getOrNull()
    }

    private suspend fun <T> io(block: () -> T): Result<T> =
        withContext(ioDispatcher) { runCatching(block) }
}
