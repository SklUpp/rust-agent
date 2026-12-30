package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ModelPickerLogicTest {

    private fun model(id: String, provider: String = "prov", name: String = "") =
        ChatModelOption(provider = provider, modelId = id, displayName = name)

    @Test
    fun capabilityBadgesUseExplicitMetadataOnly() {
        val visionDeclared = ChatModelOption(
            provider = "p",
            modelId = "m",
            inputModalities = listOf("text", "image"),
        )
        assertEquals(listOf(ModelCapability.Vision), modelCapabilities(visionDeclared))
        assertEquals(
            listOf(ModelCapability.Reasoning),
            modelCapabilities(ChatModelOption(provider = "p", modelId = "m", reasoning = true)),
        )
        assertEquals(
            listOf(ModelCapability.Reasoning, ModelCapability.Vision),
            modelCapabilities(
                ChatModelOption(
                    provider = "p",
                    modelId = "m",
                    reasoning = true,
                    inputModalities = listOf("image"),
                ),
            ),
        )
        // Undeclared tri-state modalities must not paint a vision icon.
        assertEquals(
            emptyList<ModelCapability>(),
            modelCapabilities(ChatModelOption(provider = "p", modelId = "m")),
        )
        assertEquals(
            emptyList<ModelCapability>(),
            modelCapabilities(ChatModelOption(provider = "p", modelId = "m", reasoning = false)),
        )
        assertEquals(
            emptyList<ModelCapability>(),
            modelCapabilities(
                ChatModelOption(provider = "p", modelId = "m", inputModalities = listOf("text")),
            ),
        )
    }

    @Test
    fun modelPickerSubtitleHasNoVisionTextDuplicate() {
        val vision = ChatModelOption(
            provider = "prov",
            modelId = "m",
            inputModalities = listOf("text", "image"),
        )
        assertEquals("prov", modelPickerSubtitle(vision, contextBadge = null))
        assertEquals("prov 128k ctx", modelPickerSubtitle(vision, contextBadge = "128k ctx"))
        assertFalse(modelPickerSubtitle(vision, "128k ctx").contains("vision", ignoreCase = true))
        assertEquals(
            "",
            modelPickerSubtitle(ChatModelOption(provider = "", modelId = "m"), contextBadge = null),
        )
    }

    @Test
    fun recentsMoveToFrontDedupeAndCap() {
        var recents = listOf("a", "b", "c")
        recents = addRecentModel(recents, "b")
        assertEquals(listOf("b", "a", "c"), recents)
        recents = addRecentModel(recents, "b")
        assertEquals(listOf("b", "a", "c"), recents)
        val filled = (1..7).fold(emptyList<String>()) { acc, i -> addRecentModel(acc, "m$i") }
        assertEquals(listOf("m7", "m6", "m5", "m4", "m3"), filled)
        assertEquals(recents, addRecentModel(recents, "  "))
    }

    @Test
    fun effectiveThinkingLevelsRules() {
        fun option(reasoning: Boolean?, levels: List<String> = emptyList()) =
            ChatModelOption(
                provider = "prov",
                modelId = "m",
                reasoning = reasoning,
                thinkingLevels = levels,
            )
        // explicitly unsupported reasoning hides the selector entirely
        assertEquals(emptyList<String>(), option(false, listOf("low")).effectiveThinkingLevels())
        // declared levels win over the fallback ladder
        assertEquals(
            listOf("none", "high"),
            option(true, listOf("none", "high")).effectiveThinkingLevels(),
        )
        assertEquals(
            listOf("low"),
            option(null, listOf("low")).effectiveThinkingLevels(),
        )
        // reasoning-capable without declared levels uses the default ladder
        assertEquals(DEFAULT_THINKING_LEVELS, option(true).effectiveThinkingLevels())
        // undeclared reasoning with no levels stays hidden (no evidence)
        assertEquals(emptyList<String>(), option(null).effectiveThinkingLevels())
    }

    @Test
    fun toggleFavoriteAddsAndRemoves() {
        val added = toggleFavoriteModel(emptySet(), "a")
        assertEquals(setOf("a"), added)
        assertTrue(toggleFavoriteModel(added, "a").isEmpty())
        assertEquals(added, toggleFavoriteModel(added, " "))
    }

    @Test
    fun groupsFavoritesThenRecentsThenRestWithoutDuplicates() {
        val models = listOf(model("a"), model("b"), model("c"), model("d"), model("e"))
        val groups = groupModelsForPicker(
            models = models,
            favorites = setOf("c", "missing"),
            recents = listOf("e", "b", "c", "gone"),
        )
        assertEquals(listOf("c"), groups.favorites.map { it.modelId })
        assertEquals(listOf("e", "b"), groups.recents.map { it.modelId })
        assertEquals(listOf("a", "d"), groups.all.map { it.modelId })
    }

    @Test
    fun searchRanksCurrentAboveFavoriteAboveRecentAboveTextMatch() {
        val plain = model("gpt-plain", name = "Alpha model")
        val recent = model("gpt-recent", name = "Alpha recent")
        val favorite = model("gpt-favorite", name = "Alpha favorite")
        val current = model("gpt-current", name = "Alpha current")
        val ranked = rankModelsForSearch(
            models = listOf(plain, recent, favorite, current, model("other")),
            query = "alpha",
            currentModel = "gpt-current",
            favorites = setOf("gpt-favorite"),
            recents = listOf("gpt-recent"),
        )
        assertEquals(
            listOf("gpt-current", "gpt-favorite", "gpt-recent", "gpt-plain"),
            ranked.map { it.modelId },
        )
    }

    @Test
    fun encodeDecodeRecentsRoundTripsOrder() {
        val recents = listOf("b", "a", "c")
        assertEquals(recents, decodeModelIds(encodeModelIds(recents)))
        assertEquals(emptyList<String>(), decodeModelIds(null))
        assertEquals(emptyList<String>(), decodeModelIds(""))
    }

    @Test
    fun topOverscrollGuardConsumesOnlyPositiveResidualAtTop() {
        // Positive post-scroll residual at the top: absorbed so it cannot
        // drag/dismiss the sheet.
        assertTrue(shouldConsumeModelPickerTopOverscroll(atTop = true, deltaY = 1f))
        assertTrue(shouldConsumeModelPickerTopOverscroll(atTop = true, deltaY = 500f))
        // Negative deltas always belong to list scroll (free scrolling).
        assertFalse(shouldConsumeModelPickerTopOverscroll(atTop = true, deltaY = -1f))
        assertFalse(shouldConsumeModelPickerTopOverscroll(atTop = true, deltaY = -500f))
        assertFalse(shouldConsumeModelPickerTopOverscroll(atTop = true, deltaY = 0f))
        // Away from the exact top nothing is consumed.
        assertFalse(shouldConsumeModelPickerTopOverscroll(atTop = false, deltaY = 1f))
        assertFalse(shouldConsumeModelPickerTopOverscroll(atTop = false, deltaY = -1f))
    }
}
