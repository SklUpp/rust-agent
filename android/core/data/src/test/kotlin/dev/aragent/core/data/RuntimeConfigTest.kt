package dev.aragent.core.data

import dev.aragent.core.data.router.RouterKeyStore
import dev.aragent.core.data.router.RuntimeConfig
import dev.aragent.core.data.rpc.RpcJson
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class RuntimeConfigTest {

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
    fun generatedKeysAreHexAndDistinct() {
        val first = RouterKeyStore.newKey()
        val second = RouterKeyStore.newKey()

        assertEquals(64, first.length)
        assertTrue(first.all { it in "0123456789abcdef" })
        assertNotEquals(first, second)
    }
}
