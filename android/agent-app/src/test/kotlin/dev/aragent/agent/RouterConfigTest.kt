package dev.aragent.agent

import java.io.File
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RouterConfigTest {
    @Test
    fun defaultBaseUrlIsLoopbackOnRouterPort() {
        assertEquals("http://127.0.0.1:8299", RouterConfig.defaultBaseUrl())
        assertEquals("http://127.0.0.1:9000", RouterConfig.defaultBaseUrl(9000))
    }

    @Test
    fun buildProducesLoopbackRouterEnvelope() {
        val stateDir = File("/data/local/tmp/agent-router-test-state")
        val envelope = Json.parseToJsonElement(
            RouterConfig.build(stateDir, apiKey = "test-api-key", managementSecret = "test-management", openCodeKey = "test-opencode-key"),
        ).jsonObject

        assertEquals(stateDir.absolutePath, envelope["stateDir"]?.jsonPrimitive?.content)
        assertEquals(
            RouterConfig.DEFAULT_PORT.toString(),
            envelope["port"]?.jsonPrimitive?.content,
        )
        assertEquals("test-opencode-key", envelope["openCodeKey"]?.jsonPrimitive?.content)
        val config = envelope["config"]?.jsonObject ?: error("missing config")
        assertEquals("127.0.0.1", config["host"]?.jsonPrimitive?.content)
        assertEquals(
            RouterConfig.DEFAULT_PORT.toString(),
            config["port"]?.jsonPrimitive?.content,
        )
        assertEquals(
            "test-api-key",
            config["api-keys"]?.jsonArray?.single()?.jsonPrimitive?.content,
        )
        assertEquals("0", config["request-retry"]?.jsonPrimitive?.content)
        assertTrue(config["logging-to-file"]?.jsonPrimitive?.boolean == true)
        val remote = config["remote-management"]?.jsonObject ?: error("missing remote-management")
        assertEquals("test-management", remote["secret-key"]?.jsonPrimitive?.content)
        assertEquals("false", remote["allow-remote"]?.jsonPrimitive?.content)
        assertEquals("true", remote["disable-auto-update-panel"]?.jsonPrimitive?.content)
    }

    @Test
    fun baseUrlAcceptsOnlyRunningLoopbackRouter() {
        assertEquals(
            "http://127.0.0.1:8299",
            RouterConfig.baseUrl("""{"status":"running","baseUrl":"http://127.0.0.1:8299/"}"""),
        )
        assertNull(RouterConfig.baseUrl("""{"status":"stopped","baseUrl":"http://127.0.0.1:8299"}"""))
        assertNull(RouterConfig.baseUrl("""{"status":"running","baseUrl":"https://127.0.0.1:8299"}"""))
        assertNull(RouterConfig.baseUrl("""{"status":"running","baseUrl":"http://192.168.1.2:8299"}"""))
        assertNull(RouterConfig.baseUrl("not-json"))
    }
}
