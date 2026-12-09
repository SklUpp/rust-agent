package dev.aragent.core.data.rpc

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull

/**
 * JSON helpers shared by the tolerant response parsers. Runtime responses can
 * arrive partially populated (feature not wired yet, older native side, or a
 * failed command), so every accessor returns null instead of throwing.
 */
internal fun JsonElement?.unwrapEnvelope(vararg keys: String): JsonElement? {
    var current = this ?: return null
    repeat(8) {
        val obj = current as? JsonObject ?: return current
        val next = keys.firstNotNullOfOrNull { key ->
            obj[key]?.takeIf { it !is JsonNull }
        } ?: return current
        current = next
    }
    return current
}

internal fun JsonElement?.stringOrNull(): String? = when (this) {
    is JsonPrimitive -> contentOrNull
    else -> null
}

internal fun JsonObject.stringValue(vararg keys: String): String? {
    for (key in keys) {
        val value = this[key]?.stringOrNull()
        if (!value.isNullOrEmpty()) return value
    }
    return null
}

internal fun JsonObject.longValue(vararg keys: String): Long? {
    for (key in keys) {
        val primitive = this[key] as? JsonPrimitive ?: continue
        primitive.contentOrNull?.toLongOrNull()?.let { return it }
        primitive.contentOrNull?.toDoubleOrNull()?.let { return it.toLong() }
    }
    return null
}

internal fun JsonObject.boolValue(vararg keys: String): Boolean? {
    for (key in keys) {
        val primitive = this[key] as? JsonPrimitive ?: continue
        primitive.booleanOrNull?.let { return it }
        when (primitive.contentOrNull?.trim()?.lowercase()) {
            "1", "yes", "on" -> return true
            "0", "no", "off" -> return false
        }
    }
    return null
}

/** Nested array under any of [keys], accepting a wrapping object with a list field. */
internal fun JsonObject.arrayValue(vararg keys: String): JsonArray? {
    for (key in keys) {
        when (val value = this[key]) {
            is JsonArray -> return value
            is JsonObject -> value.arrayValue("entries", "items", "list", "nodes", "servers", "files")
                ?.let { return it }
            else -> Unit
        }
    }
    return null
}

/**
 * Section payload as a list of entries. Accepts a bare array, a wrapper object
 * with a list field, or a single object that looks like one entry.
 */
internal fun JsonObject.sectionValues(vararg keys: String): List<JsonElement> {
    for (key in keys) {
        when (val value = this[key]) {
            is JsonArray -> return value
            is JsonObject -> {
                value.arrayValue("entries", "items", "list", "servers", "nodes", "files")
                    ?.let { return it }
                if (value.stringValue(
                        "name",
                        "serverName",
                        "server_name",
                        "server",
                        "path",
                        "relativePath",
                        "relative_path",
                        "file",
                        "id",
                        "text",
                        "content",
                        "memory",
                        "value",
                    ) != null
                ) {
                    return listOf(value)
                }
            }
            else -> Unit
        }
    }
    return emptyList()
}
