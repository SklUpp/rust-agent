package dev.aragent.core.json

import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.longOrNull

/**
 * Tolerant [JsonObject] field accessors shared by agent-app code.
 *
 * Semantics are copied verbatim from the former `AgentChatViewModel`
 * definitions: a missing key or a value of the wrong JSON type yields
 * null, string accessors only return string primitives, and the numeric
 * accessors fall back to parsing the primitive's raw content so
 * string-encoded numbers (`"42"`, `"1.5"`) still parse.
 */
fun JsonObject.stringOrNull(key: String): String? =
    (this[key] as? JsonPrimitive)?.let { if (it.isString) it.content else null }

fun JsonObject.boolOrNull(key: String): Boolean? =
    (this[key] as? JsonPrimitive)?.booleanOrNull

fun JsonObject.longOrNull(key: String): Long? {
    val primitive = this[key] as? JsonPrimitive ?: return null
    return primitive.longOrNull ?: primitive.contentOrNull?.toLongOrNull()
}

fun JsonObject.doubleOrNull(key: String): Double? {
    val primitive = this[key] as? JsonPrimitive ?: return null
    return primitive.doubleOrNull ?: primitive.contentOrNull?.toDoubleOrNull()
}

fun JsonObject.objectOrNull(key: String): JsonObject? = this[key] as? JsonObject
