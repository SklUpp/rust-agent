package dev.aragent.core.json

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class JsonAccessorsTest {

    private val obj = Json.parseToJsonElement(
        """
        {
          "name": "agent",
          "count": 42,
          "countStr": "43",
          "ratio": 1.5,
          "ratioStr": "2.5",
          "enabled": true,
          "nested": {"inner": "value"},
          "nothing": null,
          "list": [1, 2, 3]
        }
        """.trimIndent(),
    ).jsonObject

    @Test
    fun stringOrNullReturnsStringContentOnly() {
        assertEquals("agent", obj.stringOrNull("name"))
        assertNull(obj.stringOrNull("count"))
        assertNull(obj.stringOrNull("nothing"))
        assertNull(obj.stringOrNull("missing"))
    }

    @Test
    fun boolOrNullReturnsBooleanOnly() {
        assertEquals(true, obj.boolOrNull("enabled"))
        assertNull(obj.boolOrNull("name"))
        assertNull(obj.boolOrNull("missing"))
    }

    @Test
    fun longOrNullParsesNumbersAndStringEncodedNumbers() {
        assertEquals(42L, obj.longOrNull("count"))
        assertEquals(43L, obj.longOrNull("countStr"))
        assertNull(obj.longOrNull("name"))
        assertNull(obj.longOrNull("missing"))
    }

    @Test
    fun doubleOrNullParsesNumbersAndStringEncodedNumbers() {
        assertEquals(1.5, obj.doubleOrNull("ratio")!!, 0.0)
        assertEquals(2.5, obj.doubleOrNull("ratioStr")!!, 0.0)
        assertNull(obj.doubleOrNull("name"))
        assertNull(obj.doubleOrNull("missing"))
    }

    @Test
    fun objectOrNullReturnsObjectsOnly() {
        assertEquals("value", obj.objectOrNull("nested")?.stringOrNull("inner"))
        assertNull(obj.objectOrNull("list"))
        assertNull(obj.objectOrNull("name"))
        assertNull(obj.objectOrNull("missing"))
    }
}
