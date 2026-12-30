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
        "(?:x-api-key|api[_-]?key|managementsecret|secret|secret[_-]?key|private[_-]?key|bearer|" +
            "(?:access|refresh|id)[_-]?token|token|password|passwd)"

    private const val JSON_SECRET_KEYS =
        "(?:x-api-key|api[_-]?key|managementsecret|secret|secret[_-]?key|private[_-]?key|bearer|" +
            "(?:access|refresh|id)[_-]?token|token|password|passwd|authorization|http\\.extraheader)"

    private val jsonSecretRegex = Regex(
        """(?i)("$JSON_SECRET_KEYS"\s*:\s*")((?:\\.|[^"\\])*)(")""",
    )

    // Suffix-compound keys (`auth_token`, `token_secret`, `my_token`)
    // that the listed-spelling regexes cannot reach past the underscore.
    private val jsonSuffixRegex = Regex(
        """(?i)("([\w.-]*?(?:token|secret|apikey|password|passwd))"\s*:\s*")((?:\\.|[^"\\])*)(")""",
    )
    private val suffixKeyValueRegex = Regex(
        """(?i)\b([\w.-]*?(?:token|secret|apikey|password|passwd))(["']?\s*[:=]\s*)""" +
            """(?:"((?:\\.|[^"\\])*)"|'([^']*)'|([^\s,;}\]]+))""",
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
    private val shortPrefixRegex = Regex("""\b(?:sk|pk|rk|tok)[-_][A-Za-z0-9_-]{11,}""")
    private val ghpRegex = Regex("""\bghp_[A-Za-z0-9]{8,}""")
    private val ghoRegex = Regex("""\bgho_[A-Za-z0-9]{8,}""")

    // Parity with the Rust shape scanner (`aragent_engine::secrets`):
    // PEM blocks, URL userinfo, chat webhooks, wider token prefixes,
    // and non-string JSON values under sensitive keys.
    private val pemBlockRegex = Regex(
        """-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----""",
        RegexOption.DOT_MATCHES_ALL,
    )
    private val pemUnterminatedRegex = Regex(
        """-----BEGIN [A-Z ]*PRIVATE KEY-----.*""",
        RegexOption.DOT_MATCHES_ALL,
    )
    private val urlUserinfoRegex = Regex("""(\b[\w+.-]+://[^\s/@:]+:)([^@/\s]+)(@)""")
    private val slackWebhookRegex = Regex("""\bhooks\.slack\.com/services/[A-Za-z0-9/_-]{20,}""")
    private val discordWebhookRegex = Regex("""\bdiscord(?:app)?\.com/api/webhooks/\d+/[A-Za-z0-9_-]{20,}""")
    private val jwtRegex = Regex("""\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}(?:\.[A-Za-z0-9_-]{8,})?""")
    private val awsKeyRegex = Regex("""\b(?:AKIA|ASIA)[A-Z0-9]{16}""")
    private val githubPatRegex = Regex("""\bgithub_pat_[A-Za-z0-9_]{20,}""")
    private val npmTokenRegex = Regex("""\bnpm_[A-Za-z0-9]{30,}""")
    private val slackTokenRegex = Regex("""\bxox[bpars]-[A-Za-z0-9-]{10,}""")
    private val gitlabTokenRegex = Regex("""\bglpat-[A-Za-z0-9_-]{20,}""")
    private val doTokenRegex = Regex("""\bdop_v1_[A-Za-z0-9]{20,}""")
    private val gcpKeyRegex = Regex("""\bAIza[A-Za-z0-9_-]{30,}""")
    private val ghTokenRegex = Regex("""\bgh[pousr]_[A-Za-z0-9]{20,}""")
    private val jsonScalarRegex = Regex("""(?i)("$JSON_SECRET_KEYS"\s*:\s*)([^\s"',;\]}]+)""")

    private val sensitiveKeyNames = setOf(
        "authorization",
        "xapikey",
        "httpextraheader",
        "apikey",
        "managementsecret",
        "password",
        "passwd",
        "bearer",
        "secretkey",
        "privatekey",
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
        // Container values collapse before the plain key/value regexes
        // can partially consume their first element.
        result = redactJsonContainers(result)
        result = redactHeaderValues(result)
        result = keyValueSecretRegex.replace(result) { match ->
            when {
                match.groups[G3] != null -> "${match.groupValues[G1]}${match.groupValues[G2]}\"$REDACTED\""
                match.groups[G4] != null -> "${match.groupValues[G1]}${match.groupValues[G2]}'$REDACTED'"
                else -> "${match.groupValues[G1]}${match.groupValues[G2]}$REDACTED"
            }
        }
        result = redactSuffixKeys(result)
        result = skRegex.replace(result, "sk-$REDACTED")
        result = shortPrefixRegex.replace(result) { match ->
            val token = match.value
            val sepIndex = token.indexOfFirst { it == '-' || it == '_' }
            token.substring(0, sepIndex + 1) + REDACTED
        }
        result = ghpRegex.replace(result, "ghp_$REDACTED")
        result = ghoRegex.replace(result, "gho_$REDACTED")
        result = pemBlockRegex.replace(result, REDACTED)
        result = pemUnterminatedRegex.replace(result, REDACTED)
        result = urlUserinfoRegex.replace(result) { match ->
            "${match.groupValues[G1]}$REDACTED${match.groupValues[G3]}"
        }
        result = slackWebhookRegex.replace(result, REDACTED)
        result = discordWebhookRegex.replace(result, REDACTED)
        result = jwtRegex.replace(result, REDACTED)
        result = awsKeyRegex.replace(result, REDACTED)
        result = githubPatRegex.replace(result, REDACTED)
        result = npmTokenRegex.replace(result, REDACTED)
        result = slackTokenRegex.replace(result, REDACTED)
        result = gitlabTokenRegex.replace(result, REDACTED)
        result = doTokenRegex.replace(result, REDACTED)
        result = gcpKeyRegex.replace(result, REDACTED)
        result = ghTokenRegex.replace(result, REDACTED)
        result = jsonScalarRegex.replace(result) { match ->
            "${match.groupValues[G1]}$REDACTED"
        }
        if (!filesDir.isNullOrEmpty()) {
            val root = filesDir.trimEnd('/')
            if (root.isNotEmpty()) {
                result = result.replace(root, APP_PLACEHOLDER)
            }
        }
        return result
    }

    private fun consumeQuoted(text: String, start: Int): Int {
        var index = start + 1
        while (index < text.length) {
            index = when (text[index]) {
                '\\' -> index + 2
                '"' -> return index + 1
                else -> index + 1
            }
        }
        return -1
    }

    private fun consumeContainer(text: String, start: Int): Int {
        var depth = 0
        var index = start
        while (index < text.length) {
            index = when (text[index]) {
                '"' -> {
                    val end = consumeQuoted(text, index)
                    if (end < 0) text.length else end
                }
                '{', '[' -> {
                    depth++
                    index + 1
                }
                '}', ']' -> {
                    depth--
                    index++
                    if (depth == 0) return index
                    index
                }
                else -> index + 1
            }
        }
        return text.length
    }

    private fun redactHeaderValues(text: String): String {
        var result = bearerRegex.replace(text) { match ->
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
        return result
    }

    private fun redactSuffixKeys(text: String): String {
        var result = jsonSuffixRegex.replace(text) { match ->
            "${match.groupValues[G1]}$REDACTED${match.groupValues[G4]}"
        }
        result = suffixKeyValueRegex.replace(result) { match ->
            when {
                match.groups[G3] != null -> "${match.groupValues[G1]}${match.groupValues[G2]}\"$REDACTED\""
                match.groups[G4] != null -> "${match.groupValues[G1]}${match.groupValues[G2]}'$REDACTED'"
                else -> "${match.groupValues[G1]}${match.groupValues[G2]}$REDACTED"
            }
        }
        return result
    }

    private fun isSensitiveContainerStart(text: String, colon: Int, value: Int, key: String): Boolean {
        val atColon = colon < text.length && text[colon] == ':'
        val atContainer = value < text.length && (text[value] == '{' || text[value] == '[')
        return atColon && atContainer && !key.contains('\\') && isSensitiveKey(key)
    }

    private fun redactJsonContainers(text: String): String {
        val out = StringBuilder(text.length)
        var index = 0
        while (index < text.length) {
            val keyEnd = if (text[index] == '"') consumeQuoted(text, index) else -1
            var replaced = false
            if (keyEnd > index) {
                val key = text.substring(index + 1, keyEnd - 1)
                var colon = keyEnd
                while (colon < text.length && text[colon].isWhitespace()) colon++
                var value = colon + 1
                while (value < text.length && text[value].isWhitespace()) value++
                if (isSensitiveContainerStart(text, colon, value, key)) {
                    out.append(text, index, value)
                    out.append(REDACTED)
                    index = consumeContainer(text, value)
                    replaced = true
                }
            }
            if (!replaced) {
                out.append(text[index])
                index++
            }
        }
        return out.toString()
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
                normalized.endsWith("secretkey") ||
                normalized.endsWith("token") ||
                normalized.endsWith("password") ||
                normalized.endsWith("passwd")
            )
    }
}
