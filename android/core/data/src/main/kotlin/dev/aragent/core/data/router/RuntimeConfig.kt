package dev.aragent.core.data.router

import dev.aragent.core.data.rpc.RpcJson
import kotlinx.serialization.EncodeDefault
import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString

/** Runtime config for `AragentJni.initRuntime` (camelCase contract with P2). */
@OptIn(ExperimentalSerializationApi::class)
@Serializable
data class RuntimeConfig(
    val workspaceDir: String,
    val configDir: String,
    val agentDb: String? = null,
    val sessionsDir: String? = null,
    /** Rotating log destination; defaults natively to `<configDir>/../logs`. */
    val logDir: String? = null,
    val routerBaseUrl: String,
    val apiKey: String,
    val managementSecret: String? = null,
    val routerStateDir: String? = null,
    val model: String? = null,
    val provider: String? = null,
    val thinking: String? = null,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS)
    val approvalMode: String = "yolo",
    val maxTurns: Int = 0,
    val maxTimeMs: Long = 0,
    val noSession: Boolean = false,
    val sessionId: String? = null,
) {
    fun toJson(): String = RpcJson.encodeToString(serializer(), this)
}
