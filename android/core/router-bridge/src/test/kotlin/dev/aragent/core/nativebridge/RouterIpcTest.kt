package dev.aragent.core.nativebridge

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Wave 3 W3-TESTS: pin the `:router` Messenger IPC wire constants.
 * RouterClient and the Go side speak these exact keys/payloads; a
 * silent rename would break router start/stop with no compile error.
 */
class RouterIpcTest {

    @Test
    fun errorPayloadsMatchWireContract() {
        assertEquals(
            """{"status":"error","error":"router native library unavailable"}""",
            RouterIpc.ERROR_LIBRARY,
        )
        assertEquals(
            """{"status":"error","error":"router service disconnected"}""",
            RouterIpc.ERROR_DISCONNECTED,
        )
        assertEquals(
            """{"status":"error","error":"router request timed out"}""",
            RouterIpc.ERROR_TIMEOUT,
        )
    }

    @Test
    fun messageAndKeyConstantsAreStable() {
        assertEquals(1, RouterIpc.MSG_START_ROUTER)
        assertEquals(2, RouterIpc.MSG_STOP_ROUTER)
        assertEquals(3, RouterIpc.MSG_ROUTER_STATUS)
        assertEquals("config", RouterIpc.KEY_CONFIG)
        assertEquals("result", RouterIpc.KEY_RESULT)
        assertEquals("resultInt", RouterIpc.KEY_RESULT_INT)
        // Error payloads stay parseable single-line JSON status objects.
        for (payload in listOf(RouterIpc.ERROR_LIBRARY, RouterIpc.ERROR_DISCONNECTED, RouterIpc.ERROR_TIMEOUT)) {
            assertTrue(payload.startsWith("""{"status":"error","error":"""))
            assertTrue(payload.endsWith("\"}"))
        }
    }
}
