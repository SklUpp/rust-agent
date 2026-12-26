package dev.aragent.agent

import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerializationException
import kotlinx.serialization.builtins.serializer
import kotlinx.serialization.descriptors.SerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.JsonDecoder
import kotlinx.serialization.json.JsonEncoder
import kotlinx.serialization.json.JsonPrimitive

/**
 * Decodes a wire boolean strictly: only an unquoted JSON `true`/`false`
 * primitive is accepted. Quoted strings (`"false"`), `null`, numbers,
 * and non-primitives are rejected, matching the former hand-rolled
 * JsonObject helpers that checked the primitive was not a string.
 * The default [kotlinx.serialization.builtins.serializer] for [Boolean]
 * also accepts quoted boolean literals, which would let a malformed
 * `session.status` signal confirm staleness it should not.
 *
 * Referenced from the generated `SessionStatusResult` fields; keep this
 * object public and in sync with `scripts/gen-protocol-dto.py`'s
 * `FIELD_SERIALIZERS` map.
 */
object StrictWireBooleanSerializer : KSerializer<Boolean> {
    override val descriptor: SerialDescriptor = Boolean.serializer().descriptor

    override fun deserialize(decoder: Decoder): Boolean {
        val input = decoder as? JsonDecoder
            ?: throw SerializationException("StrictWireBooleanSerializer requires a JSON decoder")
        val primitive = input.decodeJsonElement() as? JsonPrimitive
            ?: throw SerializationException("Expected a JSON boolean")
        if (primitive.isString) {
            throw SerializationException("Expected a JSON boolean, got a string")
        }
        return when (primitive.content) {
            "true" -> true
            "false" -> false
            else -> throw SerializationException("Expected a JSON boolean, got: ${primitive.content}")
        }
    }

    override fun serialize(encoder: Encoder, value: Boolean) {
        val output = encoder as? JsonEncoder
            ?: throw SerializationException("StrictWireBooleanSerializer requires a JSON encoder")
        output.encodeJsonElement(JsonPrimitive(value))
    }
}
