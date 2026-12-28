package dev.aragent.core.diagnostics

import java.util.Locale

private const val REDACTED = "<redacted>"
private const val APP_PLACEHOLDER = "<app>"

// Regex group indices shared by the replacement lambdas below.
private const val G1 = 1
private const val G2 = 2
private const val G3 = 3
private const val G4 = 4

/**
 * Pure-JVM redaction and snippet helpers applied before any diagnostics
 * payload reaches disk or Logcat.
 */
object LogRedactor {
    private const val SECRET_KEYS =
        "(?:x-api-key|api[_-]?key|managementsecret|secret|(?:access|refresh|id)[_-]?token|token|password|passwd)"

    private const val JSON_SECRET_KEYS =
        "(?:x-api-key|api[_-]?key|managementsecret|secret|(?:access|refresh|id)[_-]?token|" +
            "token|password|passwd|authorization|http\\.extraheader)"

    private val jsonSecretRegex = Regex(
        """(?i)("$JSON_SECRET_KEYS"\s*:\s*")((?:\\.|[^"\\])*)(")""",
    )

    private val bearerRegex = Regex("""(?i)\b(bearer\s+)([^\s"',;}\]]+)""")

    private val authorizationHeaderRegex = Regex(
        """(?i)\b(authorization\s*["']?\s*[:=]\s*)(?:"((?:\\.|[^"\\])*)"|'([^']*)'|(?!bearer\s+)([^\r\n,;}\]]+))""",
    )

    private val httpExtraHeaderRegex = Regex(
        """(?i)\b(http\.extraheader\s*["']?\s*[:=]\s*)(?:"((?:\\.|[^"\\])*)"|'([^']*)'|([^\r\n"']+))""",
    )

    private val keyValueSecretRegex = Regex(
        """(?i)\b($SECRET_KEYS)(["']?\s*[:=]\s*)(?:"((?:\\.|[^"\\])*)"|'([^']*)'|([^\s,;}\]]+))""",
    )

    private val skRegex = Regex("""\bsk-[A-Za-z0-9._-]{8,}""")
    private val ghpRegex = Regex("""\bghp_[A-Za-z0-9]{8,}""")
    private val ghoRegex = Regex("""\bgho_[A-Za-z0-9]{8,}""")

    private val sensitiveKeyNames = setOf(
        "authorization",
        "xapikey",
        "httpextraheader",
        "apikey",
        "managementsecret",
        "password",
        "passwd",
    )

    /**
     * Redacts credentials, token shapes and the absolute [filesDir] path
     * (`<app>`). Safe to apply repeatedly (idempotent on already-redacted
     * text).
     */
    fun redact(text: String, filesDir: String? = null): String {
        if (text.isEmpty()) return text
        var result = jsonSecretRegex.replace(text) { match ->
            "${match.groupValues[G1]}$REDACTED${match.groupValues[G3]}"
        }
        result = bearerRegex.replace(result) { match ->
            "${match.groupValues[G1]}$REDACTED"
        }
        result = authorizationHeaderRegex.replace(result) { match ->
            when {
                match.groups[G2] != null -> "${match.groupValues[G1]}\"$REDACTED\""
                match.groups[G3] != null -> "${match.groupValues[G1]}'$REDACTED'"
                else -> "${match.groupValues[G1]}$REDACTED"
            }
        }
        result = httpExtraHeaderRegex.replace(result) { match ->
            when {
                match.groups[G2] != null -> "${match.groupValues[G1]}\"$REDACTED\""
                match.groups[G3] != null -> "${match.groupValues[G1]}'$REDACTED'"
                else -> "${match.groupValues[G1]}$REDACTED"
            }
        }
        result = keyValueSecretRegex.replace(result) { match ->
            when {
                match.groups[G3] != null -> "${match.groupValues[G1]}${match.groupValues[G2]}\"$REDACTED\""
                match.groups[G4] != null -> "${match.groupValues[G1]}${match.groupValues[G2]}'$REDACTED'"
                else -> "${match.groupValues[G1]}${match.groupValues[G2]}$REDACTED"
            }
        }
        result = skRegex.replace(result, "sk-$REDACTED")
        result = ghpRegex.replace(result, "ghp_$REDACTED")
        result = ghoRegex.replace(result, "gho_$REDACTED")
        if (!filesDir.isNullOrEmpty()) {
            val root = filesDir.trimEnd('/')
            if (root.isNotEmpty()) {
                result = result.replace(root, APP_PLACEHOLDER)
            }
        }
        return result
    }

    /** Redacts [text] and truncates it to at most [max] characters. */
    fun snippet(text: String, max: Int = 512): String {
        val safe = redact(text)
        return when {
            max <= 0 -> ""
            safe.length <= max -> safe
            max == 1 -> "…"
            else -> {
                var cut = max - 1
                if (cut > 0 && safe[cut - 1].isHighSurrogate()) cut--
                safe.substring(0, cut) + "…"
            }
        }
    }

    /** True when a structured field name carries a credential value. */
    internal fun isSensitiveKey(key: String): Boolean {
        val normalized = key.lowercase(Locale.ROOT).replace("_", "").replace("-", "").replace(".", "")
        return normalized.isNotEmpty() && (
            normalized in sensitiveKeyNames ||
                normalized.endsWith("apikey") ||
                normalized.endsWith("secret") ||
                normalized.endsWith("token") ||
                normalized.endsWith("password") ||
                normalized.endsWith("passwd")
            )
    }
}
