package dev.aragent.core.routerui

data class OAuthCallbackPort(
    val provider: String,
    val port: Int,
    val bound: Boolean,
    val error: String? = null,
)

data class RouterUiState(
    val status: String = "stopped",
    val expectedPort: Int = RouterUrlGuard.DEFAULT_PORT,
    val baseUrl: String? = null,
    val panelUrl: String? = null,
    val callbackPorts: List<OAuthCallbackPort> = emptyList(),
    val busy: Boolean = false,
    val error: String? = null,
    val openCodeKeyPresent: Boolean = false,
) {
    val running: Boolean get() = status == "running"
}

/** Stable codes for localized UI copy; exception detail is logged separately. */
object RouterErrorCodes {
    const val UNAVAILABLE = "router.unavailable"
    const val CONFIG_UNAVAILABLE = "router.config_unavailable"
    const val START_FAILED = "router.start_failed"
    const val STOP_FAILED = "router.stop_failed"
    const val NOT_READY = "router.not_ready"
}

data class RouterStatusSnapshot(
    val status: String,
    val baseUrl: String?,
    val panelUrl: String?,
    val callbackPorts: List<OAuthCallbackPort>,
)
