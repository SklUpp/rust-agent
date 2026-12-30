package dev.aragent.core.diagnostics

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class LogRedactorTest {
    private val filesDir = "/data/user/0/dev.aragent.agent/files"

    @Test
    fun redactsBearerAndAuthorizationHeaders() {
        val bearer = LogRedactor.redact("Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig")
        assertEquals("Authorization: Bearer <redacted>", bearer)

        val standalone = LogRedactor.redact("sent Bearer abc123.def-456")
        assertTrue(standalone.contains("Bearer <redacted>"))
        assertFalse(standalone.contains("abc123"))

        val basic = LogRedactor.redact("authorization: Basic dXNlcjpwYXNz")
        assertEquals("authorization: <redacted>", basic)

        val lower = LogRedactor.redact("authorization: bearer TOKENVALUE")
        assertFalse(lower.contains("TOKENVALUE"))
        assertTrue(lower.contains("<redacted>"))
    }

    @Test
    fun redactsKeyValueFamiliesCaseInsensitively() {
        val samples = mapOf(
            "x-api-key: key123" to "key123",
            "X-API-KEY=key123" to "key123",
            "api_key=abc123" to "abc123",
            "apiKey: \"hunter2\"" to "hunter2",
            "managementSecret=mgmt-secret" to "mgmt-secret",
            "secret: s3cr3t" to "s3cr3t",
            "token=tok-value" to "tok-value",
            "password=hunter2" to "hunter2",
            "http.extraHeader=Authorization: Bearer hdr-token" to "hdr-token",
        )
        for ((input, secret) in samples) {
            val result = LogRedactor.redact(input)
            assertFalse("leaked secret in: $input -> $result", result.contains(secret))
            assertTrue("missing marker in: $input -> $result", result.contains("<redacted>"))
        }
    }

    @Test
    fun redactsJsonSecretFields() {
        val input =
            """{"apiKey":"abc123","managementSecret":"mgmt","token":"tok-1","password":"pw",""" +
                """"x-api-key":"xkey123","secret":"s","Authorization":"Basic dXNlcjpwYXNz",""" +
                """"http.extraHeader":"Authorization: Bearer h"}"""
        val result = LogRedactor.redact(input)
        for (secret in listOf("abc123", "mgmt", "tok-1", "\"pw\"", "xkey123", "dXNlcjpwYXNz", "Bearer h")) {
            assertFalse("leaked $secret in $result", result.contains(secret))
        }
        assertTrue(result.contains("\"apiKey\":\"<redacted>\""))
        assertTrue(result.contains("\"managementSecret\":\"<redacted>\""))
    }

    @Test
    fun redactsTokenShapes() {
        val result = LogRedactor.redact("keys sk-proj-1234567890abcdef ghp_1234567890abcdef gho_1234567890abcdef end")
        assertTrue(result.contains("sk-<redacted>"))
        assertTrue(result.contains("ghp_<redacted>"))
        assertTrue(result.contains("gho_<redacted>"))
        assertFalse(result.contains("1234567890abcdef"))
        assertTrue(result.endsWith(" end"))
    }

    @Test
    fun replacesFilesDirPrefixWithPlaceholder() {
        val input = "open $filesDir/logs/current/ui.jsonl failed"
        assertEquals("open <app>/logs/current/ui.jsonl failed", LogRedactor.redact(input, filesDir))
        assertEquals("open <app>/logs/x", LogRedactor.redact("open $filesDir/logs/x", "$filesDir/"))
        assertEquals("open <app>/logs/x", LogRedactor.redact("open $filesDir/logs/x", filesDir))
    }

    @Test
    fun redactionIsIdempotent() {
        val input = "Authorization: Bearer abc123 apiKey=xyz token=abc password=hunter2 $filesDir/a"
        val once = LogRedactor.redact(input, filesDir)
        val twice = LogRedactor.redact(once, filesDir)
        assertEquals(once, twice)
        assertFalse(once.contains("abc123"))
        assertFalse(once.contains("hunter2"))
        assertTrue(once.contains("<app>/a"))
    }

    @Test
    fun snippetRedactsAndTruncates() {
        assertEquals("token=<redacted>", LogRedactor.snippet("token=supersecretvalue", 512))
        assertEquals("plain", LogRedactor.snippet("plain", 512))
        assertEquals("", LogRedactor.snippet("abc", 0))
        assertEquals("…", LogRedactor.snippet("abcdef", 1))

        val short = LogRedactor.snippet("a".repeat(600), 20)
        assertTrue(short.length <= 20)
        assertTrue(short.endsWith("…"))

        val secretInMiddle = "prefix token=supersecret " + "b".repeat(600)
        val truncated = LogRedactor.snippet(secretInMiddle, 40)
        assertTrue(truncated.length <= 40)
        assertFalse(truncated.contains("supersecret"))
    }

    @Test
    fun sensitiveKeyClassificationCoversFamilies() {
        val sensitive = listOf(
            "Authorization",
            "x-api-key",
            "api_key",
            "apiKey",
            "managementSecret",
            "secret",
            "token",
            "access_token",
            "password",
            "http.extraHeader",
        )
        for (key in sensitive) {
            assertTrue(key, LogRedactor.isSensitiveKey(key))
        }
        assertFalse(LogRedactor.isSensitiveKey("tokens"))
        assertFalse(LogRedactor.isSensitiveKey("module"))
    }

    @Test
    fun redactsPemUrlWebhookAndTokenShapesParity() {
        // Assembled at runtime so push protection does not flag the
        // fictional fixture as a real private key.
        val pemText = "-----BEGIN PRIVATE " + "KEY-----\nMIISECRETBODY123\n-----END PRIVATE " +
            "KEY-----\nafter"
        val pem = LogRedactor.redact(pemText)
        assertFalse(pem.contains("MIISECRETBODY123"))
        assertTrue(pem.contains("<redacted>"))
        assertTrue(pem.endsWith("after"))

        val url = LogRedactor.redact("postgres://user:s3cr3tpass@db.internal:5432/app")
        assertFalse(url.contains("s3cr3tpass"))
        assertTrue(url.contains("user:<redacted>@db.internal"))

        val slackUrl = "https://hooks.slack.com/services/" + "T00000000/B00000000/" + "X".repeat(24)
        assertFalse(LogRedactor.redact(slackUrl).contains("X".repeat(24)))
        val discordUrl =
            "https://discord.com/api/webhooks/123456789012345678/" + "a".repeat(24)
        assertFalse(LogRedactor.redact(discordUrl).contains("a".repeat(24)))

        val shapes = listOf(
            "glpat-abcdefghijklmnopqrst",
            "dop_v1_abcdefghijklmnopqrst",
            "npm_abcdefghijklmnopqrstuvwxyz1234",
            "AIza" + "a".repeat(32),
            "AKIA1234567890ABCDEF",
            "github_pat_abcdefghijklmnopqrst",
            "xoxb-1234567890ab",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signaturepart",
        )
        for (shape in shapes) {
            val result = LogRedactor.redact("value $shape end")
            assertFalse("leaked $shape -> $result", result.contains(shape))
        }
    }

    @Test
    fun redactsJsonScalarAndContainerValuesAndBareSecretKey() {
        val numeric = LogRedactor.redact("""{"password": 12345678}""")
        assertFalse(numeric.contains("12345678"))
        val container = LogRedactor.redact("""{"api_key": ["s1secret99", "s2"]}""")
        assertFalse(container.contains("s1secret99"))
        val secondElement = LogRedactor.redact("""{"api_key": ["a", "s2secret99"]}""")
        assertFalse("second element leaked: $secondElement", secondElement.contains("s2secret99"))
        val nested = LogRedactor.redact("""{"token": {"v": "xsecret99", "arr": [1, {"k": "deepsecret99"}]}}""")
        assertFalse("nested leaked: $nested", nested.contains("xsecret99"))
        assertFalse("nested leaked: $nested", nested.contains("deepsecret99"))
        val spaced = LogRedactor.redact("""{ "password" : [ "first" , "secondsecret99" ] }""")
        assertFalse("spaced leaked: $spaced", spaced.contains("secondsecret99"))
        val bare = LogRedactor.redact("secret_key=abcdefghij")
        assertFalse(bare.contains("abcdefghij"))
        assertTrue(LogRedactor.isSensitiveKey("secret_key"))
        assertTrue(LogRedactor.isSensitiveKey("bearer"))
        assertFalse(LogRedactor.isSensitiveKey("token_count"))
    }

    @Test
    fun redactsUnderscoreCompoundSuffixKeys() {
        val bare = LogRedactor.redact("auth_token=abc123secret")
        assertFalse("auth_token leaked: $bare", bare.contains("abc123secret"))
        val json = LogRedactor.redact("""{"my_token":"abc123secret"}""")
        assertFalse("my_token leaked: $json", json.contains("abc123secret"))
        val colon = LogRedactor.redact("token_secret: abc123secret")
        assertFalse("token_secret leaked: $colon", colon.contains("abc123secret"))
        // Keys merely starting with a sensitive word stay untouched.
        val benign = LogRedactor.redact("token_count=42 secretary=note")
        assertTrue(benign.contains("42"))
        assertTrue(benign.contains("note"))
    }

    @Test
    fun plainIdentifiersAreNotMangledByTokenShapes() {
        val identifiers = listOf(
            "workspace_manager",
            "task_presentation",
            "ask_coordinator",
            "markdown_table_row",
            "network_timeout_ms",
            "key_abcdefghijklmnop",
            "token_abcdefghijklmnop",
            "secret_abcdefghijklmnop",
            "password_abcdefghijklmnop",
        )
        for (identifier in identifiers) {
            assertEquals(identifier, LogRedactor.redact(identifier))
            assertEquals("use $identifier here", LogRedactor.redact("use $identifier here"))
        }
    }

    @Test
    fun tokenShapesRedactShortPrefixesWithSeparators() {
        for (prefix in listOf("sk_", "pk-", "pk_", "rk-", "rk_", "tok-", "tok_")) {
            val token = prefix + "1234567890abcdef"
            val out = LogRedactor.redact("$token tail")
            assertFalse("leaked: $token", out.contains("1234567890abcdef"))
        }
        val shortBody = "sk_1234567890"
        assertEquals(shortBody, LogRedactor.redact(shortBody))
    }
}
