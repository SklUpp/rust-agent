package dev.aragent.feature.chat

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ProviderErrorParserTest {

    @Test
    fun parsesRateLimitJsonWithProviderModelAndRetryAfter() {
        val raw = """
            {"error":{"message":"Rate limit reached for gpt-4o","type":"rate_limit_exceeded","code":429},
             "provider":"openai","model":"gpt-4o","retry_after":30}
        """.trimIndent()

        val parsed = parseProviderError(raw)!!

        assertEquals(ProviderErrorKind.RATE_LIMIT, parsed.kind)
        assertEquals("openai", parsed.provider)
        assertEquals("gpt-4o", parsed.model)
        assertEquals(30L, parsed.retryAfterSeconds)
        assertTrue(parsed.detail!!.contains("Rate limit reached"))
        assertEquals(raw, parsed.raw)
    }

    @Test
    fun parsesQuotaWithIsoReset() {
        val raw = """
            {"error":{"message":"You exceeded your current quota","type":"insufficient_quota"},
             "provider":"openai","model":"gpt-4o-mini","reset_at":"2026-12-09T15:30:00Z"}
        """.trimIndent()

        val parsed = parseProviderError(raw)!!

        assertEquals(ProviderErrorKind.QUOTA, parsed.kind)
        assertEquals("2026-12-09T15:30:00Z", parsed.resetAt)
        assertEquals("gpt-4o-mini", parsed.model)
    }

    @Test
    fun parsesCooldownAndNormalizesEpochReset() {
        val raw = """
            {"error":{"message":"Model is cooling down","type":"model_cooldown"},
             "model":"openai/gpt-4o","cooldown_until":1765296000000}
        """.trimIndent()

        val parsed = parseProviderError(raw)!!

        assertEquals(ProviderErrorKind.MODEL_COOLDOWN, parsed.kind)
        assertEquals("openai", parsed.provider)
        assertEquals("gpt-4o", parsed.model)
        assertEquals("2025-12-09T16:00:00Z", parsed.resetAt)
    }

    @Test
    fun parsesTextOnlyRateLimitDuration() {
        val parsed = parseProviderError("429 Too Many Requests; try again in 2 minutes")!!

        assertEquals(ProviderErrorKind.RATE_LIMIT, parsed.kind)
        assertEquals(120L, parsed.retryAfterSeconds)
        assertNull(parsed.provider)
        assertNull(parsed.model)
    }

    @Test
    fun parsesRetryAfterMilliseconds() {
        val parsed = parseProviderError("""{"code":429,"retry_after_ms":45000}""")!!

        assertEquals(45L, parsed.retryAfterSeconds)
    }

    @Test
    fun quotaWinsOverRateLimitCode() {
        val parsed = parseProviderError("""{"code":429,"type":"insufficient_quota"}""")!!

        assertEquals(ProviderErrorKind.QUOTA, parsed.kind)
    }

    @Test
    fun cooldownWinsOverRateLimitText() {
        val parsed = parseProviderError("429 model_cooldown: model cooling down")!!

        assertEquals(ProviderErrorKind.MODEL_COOLDOWN, parsed.kind)
    }

    @Test
    fun usesFallbackModelWhenPayloadOmitsIt() {
        val parsed = parseProviderError("HTTP 429: rate limit exceeded", "anthropic/claude-sonnet-4")!!

        assertEquals("anthropic", parsed.provider)
        assertEquals("claude-sonnet-4", parsed.model)
    }

    @Test
    fun ignoresUnrelatedFailures() {
        assertNull(parseProviderError("Invalid API key"))
        assertNull(parseProviderError("""{"error":{"message":"bad request","code":400}}"""))
        assertNull(parseProviderError(null))
        assertNull(parseProviderError("   "))
    }

    @Test
    fun doesNotTreatModelNameAs429() {
        assertNull(parseProviderError("unknown model gpt-429 is unavailable"))
    }

    @Test
    fun parsesNumericResetSeconds() {
        val parsed = parseProviderError("""{"quota_exceeded":true,"reset":1765296000}""")!!

        assertEquals("2025-12-09T16:00:00Z", parsed.resetAt)
        assertEquals(ProviderErrorKind.QUOTA, parsed.kind)
    }
}
