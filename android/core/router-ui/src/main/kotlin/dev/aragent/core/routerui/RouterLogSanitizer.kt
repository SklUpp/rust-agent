package dev.aragent.core.routerui

import dev.aragent.core.diagnostics.LogRedactor
import java.net.URI
import java.util.Locale

/** Pure helpers for bounded, redacted WebView/router log output. */
object RouterLogSanitizer {
    const val MAX_LENGTH = 200

    private val WHITESPACE = Regex("""\s+""")
    private val CONTROL_CHARS = Regex("""[\x00-\x1F\x7F]""")
    private val SCHEME_PREFIX = Regex("""^([a-zA-Z][a-zA-Z0-9+.-]*):""")
    private val URL_PATTERN = Regex("""[a-zA-Z][a-zA-Z0-9+.-]*://[^\s"'<>]+""")
    private val SENSITIVE_SCHEME_PATTERN = Regex("""(?i)\b(data|blob):[^\s]+""")
    private val BEARER_PATTERN = Regex("""(?i)\b(bearer)\s+[A-Za-z0-9._~+/=-]+""")
    private val BASIC_AUTH_PATTERN = Regex(
        """\b((?i:basic|digest))\s+(?=[A-Za-z0-9+/=]{8,})""" +
            """(?:(?=[a-z0-9+/=]*[A-Z])|(?=[A-Za-z0-9+/=]*[0-9+/=]))[A-Za-z0-9+/=]+""",
    )
    private val AUTH_SCHEME_VALUE_PATTERN = Regex(
        """(?i)\b((?:x-)?management[-_]?key|authorization|(?:set-)?cookie|access_token|""" +
            """refresh_token|id_token|api_key|apikey|secret|password|passwd|session_id|sessionid|""" +
            """session|csrf|xsrf|jwt|token)\b\s*[:=]\s*(?:basic|bearer|digest|token)\s+[^\s,;"]+""",
    )
    private val HEADER_PATTERN = Regex(
        """(?i)\b((?:x-)?management[-_]?key|authorization|(?:set-)?cookie)\b\s*[:=]\s*(?:"[^"]*"|'[^']*'|(?:basic|bearer|digest)\s+[^\s,;]+|[A-Za-z0-9_.-]+=[^;,\s]+(?:\s*;\s*[A-Za-z0-9_.-]+=[^;,\s]+)*|[^\s,;]+)""",
    )
    private val JSON_SECRET_PATTERN = Regex(
        "(?i)\"(authorization|x-management-key|managementKey|cookie|set-cookie|access_token|refresh_token|id_token|api_key|apiKey|session_id|sessionid|session|csrf|xsrf|password|secret)\"\\s*:\\s*\"[^\"]*\"",
    )
    private val GENERIC_SECRET_PATTERN = Regex(
        """(?i)\b(token|access_token|refresh_token|id_token|api_key|apikey|secret|password|passwd|session_id|sessionid|session|csrf|xsrf|jwt|cookie)\b\s*[:=]\s*(?:"[^"]*"|'[^']*'|[^\s,;]+)""",
    )
    private val USER_INFO_PATTERN = Regex("""^([a-zA-Z][a-zA-Z0-9+.-]*://)[^/@\s]+@""")

    /**
     * Strips userinfo, query and fragment from URLs, collapses sensitive
     * non-http schemes, and bounds the result to [maxLength] characters.
     */
    fun redactUrl(raw: String, maxLength: Int = MAX_LENGTH): String {
        val rawTrimmed = raw.trim()
        val unquoted = rawTrimmed.trim('"', '\'')
        val trimmed = if (unquoted.startsWith('<') && unquoted.endsWith('>')) {
            unquoted.substring(1, unquoted.length - 1)
        } else {
            unquoted
        }
        if (trimmed.isEmpty()) return ""
        val rawScheme = SCHEME_PREFIX.find(trimmed)?.groupValues?.get(1)?.lowercase(Locale.ROOT)
        if (rawScheme == "data" || rawScheme == "blob") {
            return cap("$rawScheme:[redacted]", maxLength)
        }
        val sanitized = runCatching {
            val uri = URI(trimmed)
            val scheme = uri.scheme?.lowercase(Locale.ROOT)
                ?: return@runCatching stripQueryAndFragment(trimmed)
            when (scheme) {
                "http", "https", "ws", "wss" -> {
                    val host = uri.host?.lowercase(Locale.ROOT)
                        ?: return@runCatching "$scheme:[invalid]"
                    val port = if (uri.port != -1) ":${uri.port}" else ""
                    val path = uri.rawPath?.takeIf { it.isNotEmpty() }.orEmpty()
                    "$scheme://$host$port$path"
                }
                "data", "blob" -> "$scheme:[redacted]"
                "about" -> {
                    val part = (uri.rawSchemeSpecificPart ?: "")
                        .substringBefore('?')
                        .substringBefore('#')
                        .take(80)
                    "about:$part"
                }
                else -> {
                    val rest = trimmed.substringAfter(':', "")
                        .substringBefore('?')
                        .substringBefore('#')
                        .take(120)
                    if (rest.isEmpty()) "$scheme:" else "$scheme:$rest"
                }
            }
        }.getOrElse { stripQueryAndFragment(trimmed) }
        return cap(stripUserInfo(sanitized), maxLength)
    }

    /** Collapses whitespace, redacts via [LogRedactor] plus router
     *  cookie/session/management-key patterns, strips URLs, and bounds length. */
    fun redactMessage(raw: String, maxLength: Int = MAX_LENGTH): String {
        val collapsed = raw.replace(WHITESPACE, " ").trim()
        if (collapsed.isEmpty()) return ""
        // Sensitive schemes first: the shared redactor consumes a
        // `data:` prefix together with a preceding auth value and would
        // orphan the scheme payload (`<script>` survival). Token shapes
        // (sk-/ghp_/JWT/PEM/webhooks), suffix keys, and URL userinfo
        // come from the shared diagnostics redactor; the router patterns
        // below stay unioned for cookies/session/management keys.
        val noSchemes = SENSITIVE_SCHEME_PATTERN.replace(collapsed) { match ->
            val start = match.range.first
            val quote = collapsed.getOrNull(start - 1)
            val suffix = if (
                (quote == '"' || quote == '\'') &&
                match.value.endsWith(quote)
            ) {
                quote.toString()
            } else {
                ""
            }
            "${match.groupValues[1].lowercase(Locale.ROOT)}:[redacted]$suffix"
        }
        val noAuthSchemes = AUTH_SCHEME_VALUE_PATTERN.replace(noSchemes) { match ->
            "${match.groupValues[1]}=[redacted]"
        }
        val sharedRedacted = LogRedactor.redact(noAuthSchemes)
        val noSecrets = JSON_SECRET_PATTERN.replace(sharedRedacted) { match ->
            "\"${match.groupValues[1]}\":\"[redacted]\""
        }.let { BEARER_PATTERN.replace(it) { match -> "${match.groupValues[1]} [redacted]" } }
            .let { BASIC_AUTH_PATTERN.replace(it) { match -> "${match.groupValues[1]} [redacted]" } }
            .let { HEADER_PATTERN.replace(it) { match -> "${match.groupValues[1]}=[redacted]" } }
            .let { GENERIC_SECRET_PATTERN.replace(it) { match -> "${match.groupValues[1]}=[redacted]" } }
        val noUrls = URL_PATTERN.replace(noSecrets) { match ->
            redactUrl(match.value, maxLength = maxLength)
        }
        return cap(noUrls, maxLength)
    }

    /** Exception class plus an optional bounded, redacted message; no stack trace. */
    fun describeThrowable(throwable: Throwable): String {
        val type = throwable.javaClass.simpleName.ifBlank {
            throwable.javaClass.name.substringAfterLast('.')
        }
        val message = throwable.message
            ?.takeIf { it.isNotBlank() }
            ?.let { redactMessage(it, maxLength = 80) }
        return if (message == null) type else "$type: $message"
    }

    fun formatMessage(message: String, throwable: Throwable? = null): String {
        val base = redactMessage(message)
        if (throwable == null) return base
        val detail = describeThrowable(throwable)
        return cap(if (detail.isBlank()) base else "$base ($detail)", MAX_LENGTH)
    }

    private fun stripQueryAndFragment(value: String): String =
        value.substringBefore('?').substringBefore('#')

    private fun stripUserInfo(value: String): String =
        USER_INFO_PATTERN.replace(value) { match -> match.groupValues[1] }

    private fun cap(value: String, maxLength: Int): String {
        val clean = CONTROL_CHARS.replace(value, " ")
        if (maxLength <= 0) return ""
        if (clean.length <= maxLength) return clean
        return if (maxLength == 1) "…" else clean.take(maxLength - 1) + "…"
    }
}
