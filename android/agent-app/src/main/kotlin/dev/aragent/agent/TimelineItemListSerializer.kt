package dev.aragent.agent

import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerializationException
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.descriptors.SerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonDecoder

/**
 * Decodes snapshot timeline rows one by one so an unknown/future durable
 * `kind` (or a malformed known row) skips that row instead of failing the
 * whole `session.open`/`session.fork` snapshot decode. The pre-C2 hand
 * parser skipped unknown kinds with a log and kept the rest; this preserves
 * that forward-compatible behavior for the typed [TimelineItem] DTO.
 *
 * Referenced from the generated `SessionSnapshot.timeline` field; keep this
 * object public and in sync with `scripts/gen-protocol-dto.py`'s
 * `FIELD_SERIALIZERS` map.
 */
object TimelineItemListSerializer : KSerializer<List<TimelineItem>> {
    private val delegate = ListSerializer(TimelineItem.serializer())

    override val descriptor: SerialDescriptor = delegate.descriptor

    override fun deserialize(decoder: Decoder): List<TimelineItem> {
        val input = decoder as? JsonDecoder
            ?: throw SerializationException("TimelineItemListSerializer requires a JSON decoder")
        val items = input.decodeJsonElement() as? JsonArray ?: return emptyList()
        return items.mapNotNull { element ->
            runCatching {
                input.json.decodeFromJsonElement(TimelineItem.serializer(), element)
            }.getOrNull()
        }
    }

    override fun serialize(encoder: Encoder, value: List<TimelineItem>) {
        delegate.serialize(encoder, value)
    }
}
