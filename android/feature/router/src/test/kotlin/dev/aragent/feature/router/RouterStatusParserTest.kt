package dev.aragent.feature.router

import kotlinx.serialization.json.Json
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RouterStatusParserTest {

    private fun parse(json: String, expectedPort: Int = 8199): RouterStatusSnapshot? =
        RouterStatusParser.parse(Json.parseToJsonElement(json), expectedPort)

    @Test
    fun parsesRunningStatusPanelUrlAndCallbackPorts() {
        val snapshot = parse(
            """
            {
              "status": "running",
              "baseUrl": "http://127.0.0.1:8199/",
              "callbackPorts": [
                {"provider": "google", "port": 1455, "bound": true},
                {"provider": "github", "port": 1456, "bound": false, "error": "bind failed"}
              ]
            }
            """.trimIndent(),
        )

        assertNotNull(snapshot)
        snapshot ?: return
        assertEquals("running", snapshot.status)
        assertEquals("http://127.0.0.1:8199/", snapshot.baseUrl)
        assertEquals("http://127.0.0.1:8199/management.html", snapshot.panelUrl)
        assertEquals(2, snapshot.callbackPorts.size)
        assertEquals("google", snapshot.callbackPorts[0].provider)
        assertTrue(snapshot.callbackPorts[0].bound)
        assertEquals("github", snapshot.callbackPorts[1].provider)
        assertFalse(snapshot.callbackPorts[1].bound)
        assertEquals("bind failed", snapshot.callbackPorts[1].error)
    }

    @Test
    fun nonRunningStatusClearsBaseUrlAndPanelUrl() {
        val snapshot = parse(
            """{"status":"stopped","baseUrl":"http://127.0.0.1:8199/","callbackPorts":[]}""",
        )

        assertNotNull(snapshot)
        snapshot ?: return
        assertEquals("stopped", snapshot.status)
        assertNull(snapshot.baseUrl)
        assertNull(snapshot.panelUrl)
    }

    @Test
    fun wrongPortKeepsBaseUrlButRejectsPanelUrl() {
        val snapshot = parse(
            """{"status":"running","baseUrl":"http://127.0.0.1:9000/","callbackPorts":[]}""",
        )

        assertNotNull(snapshot)
        snapshot ?: return
        assertEquals("http://127.0.0.1:9000/", snapshot.baseUrl)
        assertNull(snapshot.panelUrl)
    }

    @Test
    fun honorsNonDefaultExpectedPort() {
        val json = """{"status":"running","baseUrl":"http://127.0.0.1:9100/","callbackPorts":[]}"""

        val accepted = parse(json, expectedPort = 9100)
        assertNotNull(accepted)
        accepted ?: return
        assertEquals("http://127.0.0.1:9100/management.html", accepted.panelUrl)

        val rejected = parse(json)
        assertNotNull(rejected)
        rejected ?: return
        assertEquals("http://127.0.0.1:9100/", rejected.baseUrl)
        assertNull(rejected.panelUrl)
    }

    @Test
    fun blankBaseUrlIsTreatedAsMissing() {
        val snapshot = parse(
            """{"status":"running","baseUrl":"   ","callbackPorts":[]}""",
        )

        assertNotNull(snapshot)
        snapshot ?: return
        assertNull(snapshot.baseUrl)
        assertNull(snapshot.panelUrl)
    }

    @Test
    fun skipsMalformedCallbackEntries() {
        val snapshot = parse(
            """
            {
              "status": "running",
              "baseUrl": "http://127.0.0.1:8199/",
              "callbackPorts": [
                null,
                "google",
                {"port": 1455},
                {"provider": "github", "port": "not-a-port"},
                {"provider": "openai", "port": 1457, "bound": "yes"},
                {"provider": "anthropic", "port": 1458, "bound": true}
              ]
            }
            """.trimIndent(),
        )

        assertNotNull(snapshot)
        snapshot ?: return
        assertEquals(2, snapshot.callbackPorts.size)
        assertEquals("openai", snapshot.callbackPorts[0].provider)
        assertFalse(snapshot.callbackPorts[0].bound)
        assertEquals("anthropic", snapshot.callbackPorts[1].provider)
        assertTrue(snapshot.callbackPorts[1].bound)
    }

    @Test
    fun rejectsNonObjectPayloads() {
        assertNull(parse("[]"))
        assertNull(parse("null"))
        assertNull(parse("\"running\""))
    }

    @Test
    fun unknownOrMalformedStatusDefaultsToUnknown() {
        val missing = parse("""{"baseUrl":"http://127.0.0.1:8199/"}""")
        assertNotNull(missing)
        missing ?: return
        assertEquals("unknown", missing.status)
        assertNull(missing.baseUrl)

        val malformed = parse("""{"status":{"value":"running"}}""")
        assertNotNull(malformed)
        malformed ?: return
        assertEquals("unknown", malformed.status)
        assertNull(malformed.baseUrl)
    }
}
