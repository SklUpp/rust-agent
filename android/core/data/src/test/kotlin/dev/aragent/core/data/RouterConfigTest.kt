package dev.aragent.core.data

import dev.aragent.core.data.router.RouterConfigFactory
import dev.aragent.core.data.router.RouterKeyStore
import dev.aragent.core.data.router.routerBaseUrl
import dev.aragent.core.data.router.RuntimeConfig
import dev.aragent.core.data.router.openAiBaseUrl
import dev.aragent.core.data.rpc.RpcJson
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class RouterConfigTest {

    @Test
    fun buildsLoopbackOnlyZeroRetryEnvelope() {
        val json = RouterConfigFactory.build(
            stateDir = File("/data/user/0/dev.aragent/files/router"),
            apiKey = "api-key",
            managementSecret = "management-secret",
            port = 8199,
        )
        val root = RpcJson.parseToJsonElement(json).jsonObject
        val config = root["config"]!!.jsonObject
        val management = config["remote-management"]!!.jsonObject

        assertEquals("127.0.0.1", config["host"]?.jsonPrimitive?.contentOrNull)
        assertEquals(0, config["request-retry"]?.jsonPrimitive?.contentOrNull?.toInt())
        assertEquals("api-key", config["api-keys"]!!.jsonArray[0].jsonPrimitive.contentOrNull)
        assertEquals("true", config["logging-to-file"]?.jsonPrimitive?.contentOrNull)
        assertEquals(5, config["logs-max-total-size-mb"]?.jsonPrimitive?.contentOrNull?.toInt())
        assertEquals("management-secret", management["secret-key"]?.jsonPrimitive?.contentOrNull)
        assertTrue(management["disable-auto-update-panel"]?.jsonPrimitive?.contentOrNull == "true")
        assertTrue(management["allow-remote"]?.jsonPrimitive?.contentOrNull == "false")
        assertEquals("/data/user/0/dev.aragent/files/router", root["stateDir"]?.jsonPrimitive?.contentOrNull)
    }

    @Test(expected = IllegalArgumentException::class)
    fun rejectsRelativeStateDir() {
        RouterConfigFactory.build(
            stateDir = File("relative/router"),
            apiKey = "a",
            managementSecret = "b",
        )
    }

    @Test
    fun runtimeConfigDefaultsToYoloAndOmitsNulls() {
        val json = RuntimeConfig(
            workspaceDir = "/files/workspaces/demo",
            configDir = "/files/aragent",
            routerBaseUrl = "http://127.0.0.1:8199/v1",
            apiKey = "key",
        ).toJson()
        val objectValue = RpcJson.parseToJsonElement(json).jsonObject

        assertEquals("yolo", objectValue["approvalMode"]?.jsonPrimitive?.contentOrNull)
        assertTrue(objectValue["model"] == null)
        assertEquals("/files/workspaces/demo", objectValue["workspaceDir"]?.jsonPrimitive?.contentOrNull)
    }

    @Test
    fun baseUrlRequiresRunningStatus() {
        assertNull(
            routerBaseUrl(
                """{"status":"starting","baseUrl":"http://127.0.0.1:8199"}""",
            ),
        )
        assertNull(
            routerBaseUrl(
                """{"status":"error","baseUrl":"http://127.0.0.1:8199"}""",
            ),
        )
        assertEquals(
            "http://127.0.0.1:8199",
            routerBaseUrl(
                """{"status":"running","baseUrl":"http://127.0.0.1:8199"}""",
            ),
        )
    }

    @Test
    fun appendsOpenAiPath() {
        assertEquals("http://127.0.0.1:8199/v1", openAiBaseUrl("http://127.0.0.1:8199"))
        assertEquals("http://127.0.0.1:8199/v1", openAiBaseUrl("http://127.0.0.1:8199/"))
    }

    @Test
    fun generatedKeysAreHexAndDistinct() {
        val first = RouterKeyStore.newKey()
        val second = RouterKeyStore.newKey()

        assertEquals(64, first.length)
        assertTrue(first.all { it in "0123456789abcdef" })
        assertNotEquals(first, second)
    }
}
