package dev.aragent.core.diagnostics

/** Minimal hand-rolled JSON encoder for NDJSON diagnostics lines. */
internal object NdjsonJson {
    private const val MAX_DEPTH = 8
    private const val INITIAL_LINE_CAPACITY = 256
    private const val HEX_RADIX = 16
    private const val UNICODE_ESCAPE_WIDTH = 4
    private val numberRegex = Regex("""-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?""")

    @Suppress("LongParameterList")
    fun encodeLine(
        ts: Long,
        mono: Long,
        boot: String,
        levelCode: String,
        procStream: String,
        module: String,
        event: String,
        message: String,
        kv: Map<String, Any?>,
    ): String {
        val sb = StringBuilder(INITIAL_LINE_CAPACITY + message.length)
        sb.append("{\"ts\":").append(ts)
        sb.append(",\"mono\":").append(mono)
        sb.append(",\"boot\":").append(encodeString(boot))
        sb.append(",\"lvl\":").append(encodeString(levelCode))
        sb.append(",\"proc\":").append(encodeString(procStream))
        sb.append(",\"mod\":").append(encodeString(module))
        sb.append(",\"sid\":\"\",\"tid\":\"\",\"cid\":\"\"")
        sb.append(",\"ev\":").append(encodeString(event))
        sb.append(",\"msg\":").append(encodeString(message))
        sb.append(",\"kv\":").append(encodeMap(kv, 0))
        sb.append('}')
        return sb.toString()
    }

    fun encodeString(value: String): String {
        val sb = StringBuilder(value.length + 2)
        sb.append('"')
        for (ch in value) {
            when (ch) {
                '"' -> sb.append("\\\"")
                '\\' -> sb.append("\\\\")
                '\n' -> sb.append("\\n")
                '\r' -> sb.append("\\r")
                '\t' -> sb.append("\\t")
                '\b' -> sb.append("\\b")
                '\u000C' -> sb.append("\\f")
                else -> if (ch < ' ') {
                    sb.append("\\u")
                    sb.append(ch.code.toString(HEX_RADIX).padStart(UNICODE_ESCAPE_WIDTH, '0'))
                } else {
                    sb.append(ch)
                }
            }
        }
        sb.append('"')
        return sb.toString()
    }

    fun encodeMap(map: Map<*, *>, depth: Int = 0): String {
        if (depth >= MAX_DEPTH) return encodeString("[truncated]")
        val sb = StringBuilder()
        sb.append('{')
        var first = true
        for ((key, value) in map) {
            if (!first) sb.append(',')
            first = false
            sb.append(encodeString(key?.toString() ?: "null"))
            sb.append(':')
            sb.append(encodeValue(value, depth + 1))
        }
        sb.append('}')
        return sb.toString()
    }

    fun encodeValue(value: Any?, depth: Int = 0): String = when {
        value == null -> "null"
        value is String -> encodeString(value)
        value is Boolean -> value.toString()
        value is Number -> encodeNumber(value)
        value is Map<*, *> -> encodeMap(value, depth)
        value is List<*> -> {
            if (depth >= MAX_DEPTH) {
                encodeString("[truncated]")
            } else {
                value.joinToString(separator = ",", prefix = "[", postfix = "]") { encodeValue(it, depth + 1) }
            }
        }
        else -> encodeString(value.toString())
    }

    private fun encodeNumber(value: Number): String {
        val raw = when (value) {
            is Double -> if (value.isFinite()) value.toString() else null
            is Float -> if (value.isFinite()) value.toString() else null
            else -> value.toString()
        }
        return if (raw != null && numberRegex.matches(raw)) raw else encodeString(raw ?: value.toString())
    }
}
