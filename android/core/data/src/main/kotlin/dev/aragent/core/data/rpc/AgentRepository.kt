package dev.aragent.core.data.rpc

import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.data.router.RuntimeConfig
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeout
import java.util.concurrent.atomic.AtomicLong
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
    fun listSessions(sessionsDir: String): String = """{"ok":true,"sessions":[]}"""
    fun deleteSession(sessionsDir: String, sessionId: String): String =
        """{"ok":false,"error":"native delete unavailable"}"""
    fun getSettingsCatalog(workspaceDir: String, configDir: String): String =
        """{"ok":true,"settings":[]}"""
    fun setSetting(
        workspaceDir: String,
        configDir: String,
        path: String,
        valueJson: String,
    ): String = """{"ok":false,"error":"native setSetting unavailable"}"""
    fun runBlobGc(sessionsDir: String, apply: Boolean): String =
        """{"ok":false,"error":"native blob gc unavailable"}"""
    fun moveSession(sessionsDir: String, sessionId: String, targetCwd: String): String =
        """{"ok":false,"error":"native moveSession unavailable"}"""
    fun exportSessionZip(sessionsDir: String, sessionId: String, outputPath: String): String =
        """{"ok":false,"error":"native exportSessionZip unavailable"}"""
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
    private val requestCounter = AtomicLong(1L)

    val frames: Flow<RpcFrame> = backend.frames.mapNotNull { raw -> decodeFrame(raw) }

    val dialogs: Flow<ExtensionUiRequest> = backend.frames.mapNotNull { raw -> decodeDialog(raw) }

    fun setForegroundActive(active: Boolean) = backend.setForegroundActive(active)

    suspend fun send(command: RpcCommand): Result<Unit> = io {
        val wire = command.toJson()
        AragentLog.d(AragentLog.TAG_REPO, "send command=${command::class.simpleName}")
        requireEnvelope(backend.sendCommand(wire))
    }.onFailure { AragentLog.w(AragentLog.TAG_REPO, "send ${command::class.simpleName} failed", it) }

    suspend fun request(
        timeoutMs: Long = 60_000L,
        buildCommand: (String) -> RpcCommand,
    ): Result<RpcFrame> = runCatching {
        val reqId = "req_${requestCounter.getAndIncrement()}"
        val command = buildCommand(reqId)
        val wire = command.toJson()
        AragentLog.d(AragentLog.TAG_REPO, "request id=$reqId command=${command::class.simpleName}")
        coroutineScope {
            val responseDeferred = async(start = CoroutineStart.UNDISPATCHED) {
                frames.first { frame ->
                    frame.type == RpcFrameTypes.RESPONSE && frame.id == reqId
                }
            }
            val sendResult = io { requireEnvelope(backend.sendCommand(wire)) }
            if (sendResult.isFailure) {
                responseDeferred.cancel()
                throw sendResult.exceptionOrNull()!!
            }
            val response = if (responseDeferred.isCompleted) {
                responseDeferred.await()
            } else {
                withTimeout(timeoutMs) { responseDeferred.await() }
            }
            if (response.success == false) {
                error(response.error ?: "RPC ${response.command ?: command::class.simpleName} failed")
            }
            response
        }
    }.onFailure { AragentLog.w(AragentLog.TAG_REPO, "request failed: ${it.message}") }

    suspend fun fork(
        sessionPath: String? = null,
        name: String? = null,
        timeoutMs: Long = 120_000L,
    ): Result<RpcFrame> = request(timeoutMs = timeoutMs) { id ->
        RpcCommand.Fork(id = id, sessionPath = sessionPath, name = name)
    }

    suspend fun cancelTurn(): Result<Unit> = io {
        AragentLog.i(AragentLog.TAG_REPO, "cancelTurn")
        requireEnvelope(backend.cancelTurn())
    }.onFailure { AragentLog.w(AragentLog.TAG_REPO, "cancelTurn failed", it) }

    suspend fun listSessions(sessionsDir: String): Result<JsonElement> = io {
        requirePayload(backend.listSessions(sessionsDir))
    }.onFailure { AragentLog.w(AragentLog.TAG_REPO, "listSessions failed", it) }

    suspend fun deleteSession(sessionsDir: String, sessionId: String): Result<Unit> = io {
        requireEnvelope(backend.deleteSession(sessionsDir, sessionId))
    }.onFailure { AragentLog.w(AragentLog.TAG_REPO, "deleteSession failed", it) }

    suspend fun getSettingsCatalog(workspaceDir: String, configDir: String): Result<JsonElement> = io {
        requirePayload(backend.getSettingsCatalog(workspaceDir, configDir))
    }.onFailure { AragentLog.w(AragentLog.TAG_REPO, "getSettingsCatalog failed", it) }

    suspend fun setSetting(
        workspaceDir: String,
        configDir: String,
        path: String,
        valueJson: String,
    ): Result<Unit> = io {
        AragentLog.d(AragentLog.TAG_REPO, "setSetting path=$path")
        requireEnvelope(backend.setSetting(workspaceDir, configDir, path, valueJson))
    }.onFailure { AragentLog.w(AragentLog.TAG_REPO, "setSetting failed", it) }

    suspend fun runBlobGc(sessionsDir: String, apply: Boolean): Result<JsonElement> = io {
        requirePayload(backend.runBlobGc(sessionsDir, apply))
    }.onFailure { AragentLog.w(AragentLog.TAG_REPO, "runBlobGc failed", it) }

    suspend fun moveSession(
        sessionsDir: String,
        sessionId: String,
        targetCwd: String,
    ): Result<JsonElement> = io {
        requirePayload(backend.moveSession(sessionsDir, sessionId, targetCwd))
    }.onFailure { AragentLog.w(AragentLog.TAG_REPO, "moveSession failed", it) }

    suspend fun exportSessionZip(
        sessionsDir: String,
        sessionId: String,
        outputPath: String,
    ): Result<JsonElement> = io {
        requirePayload(backend.exportSessionZip(sessionsDir, sessionId, outputPath))
    }.onFailure { AragentLog.w(AragentLog.TAG_REPO, "exportSessionZip failed", it) }

    suspend fun respondToDialog(response: ExtensionUiResponse): Result<Unit> = io {
        AragentLog.i(AragentLog.TAG_REPO, "respondToDialog id=${response.id}")
        // extension_ui_response is a side-channel control frame, not a command.
        requireEnvelope(backend.sendCommand(response.toWireJson()))
    }.onFailure { AragentLog.w(AragentLog.TAG_REPO, "respondToDialog failed", it) }

    suspend fun startRuntime(config: RuntimeConfig): Result<Unit> = startRuntime(config.toJson())

    suspend fun startRuntime(configJson: String): Result<Unit> = io {
        AragentLog.i(AragentLog.TAG_REPO, "startRuntime")
        requireEnvelope(backend.startRuntime(configJson))
    }.onFailure { AragentLog.e(AragentLog.TAG_REPO, "startRuntime failed", it) }

    suspend fun state(): Result<JsonElement> = io { requirePayload(backend.getState()) }
        .onFailure { AragentLog.d(AragentLog.TAG_REPO, "state() error: ${it.message}") }

    suspend fun messages(): Result<JsonElement> = io { requirePayload(backend.getMessages()) }
        .onFailure { AragentLog.d(AragentLog.TAG_REPO, "messages() error: ${it.message}") }

    suspend fun routerStatus(): Result<JsonElement> = io {
        val element = RpcJson.parseToJsonElement(backend.routerStatus())
        if ((element as? JsonObject)?.get("status")?.jsonPrimitive?.contentOrNull == "error") {
            error(element.envelopeError() ?: "router error")
        }
        element
    }.onFailure { AragentLog.w(AragentLog.TAG_REPO, "routerStatus failed", it) }

    suspend fun startRouter(configJson: String): Result<JsonObject> = io {
        AragentLog.i(AragentLog.TAG_REPO, "startRouter")
        val element = RpcJson.parseToJsonElement(backend.startRouter(configJson))
        val objectValue = element as? JsonObject ?: error("invalid router response")
        if (objectValue["status"]?.jsonPrimitive?.contentOrNull == "error") {
            error(objectValue["error"]?.jsonPrimitive?.contentOrNull ?: "router start failed")
        }
        objectValue
    }.onFailure { AragentLog.e(AragentLog.TAG_REPO, "startRouter failed", it) }

    suspend fun stopRouter(): Result<Int> = io {
        AragentLog.i(AragentLog.TAG_REPO, "stopRouter")
        backend.stopRouter()
    }.onFailure { AragentLog.w(AragentLog.TAG_REPO, "stopRouter failed", it) }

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
        runCatching { RpcJson.decodeFromString(RpcFrame.serializer(), raw) }
            .onFailure { AragentLog.w(AragentLog.TAG_REPO, "decodeFrame failed: ${it.message}") }
            .getOrNull()

    private fun decodeDialog(raw: String): ExtensionUiRequest? {
        val element = runCatching { RpcJson.parseToJsonElement(raw) }.getOrNull()
        val objectValue = element as? JsonObject ?: return null
        if (objectValue["type"]?.jsonPrimitive?.contentOrNull != RpcFrameTypes.EXTENSION_UI_REQUEST) {
            return null
        }
        val method = objectValue["method"]?.jsonPrimitive?.contentOrNull ?: return null
        if (method == RpcFrameTypes.EXTENSION_UI_CANCEL || method == "notify" || method == "open_url") {
            return null
        }
        return runCatching {
            RpcJson.decodeFromJsonElement(ExtensionUiRequest.serializer(), objectValue)
        }.getOrNull()
    }

    private suspend fun <T> io(block: () -> T): Result<T> =
        withContext(ioDispatcher) { runCatching(block) }
}
