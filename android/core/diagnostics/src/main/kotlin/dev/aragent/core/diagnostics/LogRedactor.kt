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
    private val jsonContainerRegex = Regex(
        """(?i)("$JSON_SECRET_KEYS"\s*:\s*)(\[(?:[^\[\]"]|"(?:\\.|[^"\\])*")*\]|\{(?:[^{}"']|"(?:\\.|[^"\\])*")*\})""",
    )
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
        result = jsonContainerRegex.replace(result) { match ->
            "${match.groupValues[G1]}$REDACTED"
        }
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
