package dev.aragent.core.routerui

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RouterConfigsTest {

    @Test
    fun defaultBaseUrlIsLoopbackOnExplicitPort() {
        assertEquals("http://127.0.0.1:8299", RouterConfigs.defaultBaseUrl(8299))
        assertEquals("http://127.0.0.1:9000", RouterConfigs.defaultBaseUrl(9000))
    }

    @Test
    fun agentEnvelopeIsByteIdentical() {
        val json = RouterConfigs.build(
            stateDir = File("/data/local/tmp/agent-router-test-state"),
            apiKey = "test-api-key",
            managementSecret = "test-management",
            port = 8299,
            openCodeKey = "test-opencode-key",
        )
        assertEquals(
            """{"stateDir":"/data/local/tmp/agent-router-test-state","port":8299,"config":{"host":"127.0.0.1","port":8299,"api-keys":["test-api-key"],"request-retry":0,"logging-to-file":true,"logs-max-total-size-mb":5,"remote-management":{"secret-key":"test-management","allow-remote":false,"disable-auto-update-panel":true}},"openCodeKey":"test-opencode-key"}""",
            json,
        )
    }

    @Test
    fun agentEnvelopeEmitsEmptyOpenCodeKeyWhenProvidedBlank() {
        val json = RouterConfigs.build(
            stateDir = File("/data/local/tmp/agent-router-test-state"),
            apiKey = "test-api-key",
            managementSecret = "test-management",
            port = 8299,
            openCodeKey = "",
        )
        assertTrue(json.endsWith("\"openCodeKey\":\"\"}"))
    }

    @Test
    fun legacyEnvelopeIsByteIdenticalWithoutFallbackDns() {
        val json = RouterConfigs.build(
            stateDir = File("/data/user/0/dev.aragent/files/router"),
            apiKey = "api-key",
            managementSecret = "management-secret",
            port = 8199,
        )
        assertEquals(
            """{"stateDir":"/data/user/0/dev.aragent/files/router","port":8199,"config":{"host":"127.0.0.1","port":8199,"api-keys":["api-key"],"request-retry":0,"logging-to-file":true,"logs-max-total-size-mb":5,"remote-management":{"secret-key":"management-secret","allow-remote":false,"disable-auto-update-panel":true}}}""",
            json,
        )
        assertFalse(json.contains("fallbackDNS"))
        assertFalse(json.contains("openCodeKey"))
    }

    @Test
    fun legacyEnvelopePlacesFallbackDnsBetweenPortAndConfig() {
        val json = RouterConfigs.build(
            stateDir = File("/data/user/0/dev.aragent/files/router"),
            apiKey = "api-key",
            managementSecret = "management-secret",
            port = 8199,
            fallbackDns = listOf("1.1.1.1", "8.8.8.8"),
        )
        assertEquals(
            """{"stateDir":"/data/user/0/dev.aragent/files/router","port":8199,"fallbackDNS":["1.1.1.1","8.8.8.8"],"config":{"host":"127.0.0.1","port":8199,"api-keys":["api-key"],"request-retry":0,"logging-to-file":true,"logs-max-total-size-mb":5,"remote-management":{"secret-key":"management-secret","allow-remote":false,"disable-auto-update-panel":true}}}""",
            json,
        )
    }

    @Test(expected = IllegalArgumentException::class)
    fun rejectsRelativeStateDir() {
        RouterConfigs.build(
            stateDir = File("relative/router"),
            apiKey = "a",
            managementSecret = "b",
            port = 8199,
        )
    }

    @Test
    fun baseUrlAcceptsOnlyRunningLoopbackRouterAndTrimsSlash() {
        assertEquals(
            "http://127.0.0.1:8299",
            RouterConfigs.baseUrl("""{"status":"running","baseUrl":"http://127.0.0.1:8299/"}"""),
        )
        assertEquals(
            "http://127.0.0.1:8199",
            RouterConfigs.baseUrl("""{"status":"running","baseUrl":"http://127.0.0.1:8199"}"""),
        )
        assertNull(RouterConfigs.baseUrl("""{"status":"starting","baseUrl":"http://127.0.0.1:8199"}"""))
        assertNull(RouterConfigs.baseUrl("""{"status":"error","baseUrl":"http://127.0.0.1:8199"}"""))
        assertNull(RouterConfigs.baseUrl("""{"status":"stopped","baseUrl":"http://127.0.0.1:8299"}"""))
        assertNull(RouterConfigs.baseUrl("""{"status":"running","baseUrl":"https://127.0.0.1:8299"}"""))
        assertNull(RouterConfigs.baseUrl("""{"status":"running","baseUrl":"http://192.168.1.2:8299"}"""))
        assertNull(RouterConfigs.baseUrl("not-json"))
    }

    @Test
    fun appendsOpenAiPath() {
        assertEquals("http://127.0.0.1:8199/v1", RouterConfigs.openAiBaseUrl("http://127.0.0.1:8199"))
        assertEquals("http://127.0.0.1:8199/v1", RouterConfigs.openAiBaseUrl("http://127.0.0.1:8199/"))
    }
}
