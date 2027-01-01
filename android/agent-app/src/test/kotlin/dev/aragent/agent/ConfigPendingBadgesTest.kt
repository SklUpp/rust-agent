package dev.aragent.agent

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ConfigPendingBadgesTest {

    private fun obj(raw: String) = Json.parseToJsonElement(raw).jsonObject

    @Test
    fun reportSplitsAtCompactionAndNextSessionAndIgnoresModelSwitch() {
        val report = obj(
            """
            {
              "changed_keys": ["edit.mode", "edit.model_overrides", "edit.enforce_seen_lines"],
              "live_keys": [],
              "on_model_switch_keys": ["edit.model_overrides"],
              "at_compaction_keys": ["edit.mode"],
              "next_session_keys": ["edit.enforce_seen_lines"],
              "edited_keys": ["edit.mode", "edit.model_overrides", "edit.enforce_seen_lines"]
            }
            """.trimIndent(),
        )

        val badges = configPendingBadgesFromReport(report)

        assertEquals(listOf("edit.mode"), badges.atCompaction)
        assertEquals(listOf("edit.enforce_seen_lines"), badges.nextSession)
    }

    @Test
    fun modelSwitchOnlyReportProducesNoPendingBadge() {
        val report = obj(
            """
            {
              "changed_keys": ["edit.model_overrides"],
              "live_keys": [],
              "on_model_switch_keys": ["edit.model_overrides"],
              "at_compaction_keys": [],
              "next_session_keys": [],
              "edited_keys": ["edit.model_overrides"]
            }
            """.trimIndent(),
        )

        assertTrue(configPendingBadgesFromReport(report).isEmpty)
        assertTrue(mergeConfigPendingBadges(ConfigPendingBadges(), report).isEmpty)
    }

    @Test
    fun configPatchEnvelopeParsesNestedReport() {
        val result = obj(
            """
            {
              "report": {
                "changed_keys": ["tools.disabled"],
                "at_compaction_keys": ["tools.disabled"],
                "next_session_keys": ["tools.git_bin"]
              },
              "warnings": [],
              "config": {"tools.disabled": ["bash"]}
            }
            """.trimIndent(),
        )

        val badges = configPendingBadgesFromReport(result)

        assertEquals(listOf("tools.disabled"), badges.atCompaction)
        assertEquals(listOf("tools.git_bin"), badges.nextSession)
    }

    @Test
    fun pendingBadgesAccumulateAcrossReportsAndIgnoreLiveOnlyReport() {
        val first = configPendingBadgesFromReport(
            obj("""{"at_compaction_keys": ["edit.mode"]}"""),
        )
        val merged = mergeConfigPendingBadges(
            first,
            obj(
                """
                {
                  "at_compaction_keys": ["edit.mode", "tools.disabled"],
                  "next_session_keys": ["edit.enforce_seen_lines"]
                }
                """.trimIndent(),
            ),
        )

        assertEquals(listOf("edit.mode", "tools.disabled"), merged.atCompaction)
        assertEquals(listOf("edit.enforce_seen_lines"), merged.nextSession)

        val afterLiveReport = mergeConfigPendingBadges(merged, obj("""{"live_keys": ["permissions.mode"]}"""))
        assertEquals(merged, afterLiveReport)

        val afterModelSwitchReport = mergeConfigPendingBadges(
            merged,
            obj("""{"on_model_switch_keys": ["edit.model_overrides"]}"""),
        )
        assertEquals(merged, afterModelSwitchReport)
    }

    @Test
    fun compactionAndRewindClearAtCompactionOnly() {
        val pending = ConfigPendingBadges(
            atCompaction = listOf("edit.mode"),
            nextSession = listOf("edit.enforce_seen_lines"),
        )

        val compacted = configPendingAfterEvent(
            pending,
            AgentEvent.ContextCompacted("s1", 12, 230, compactedUntilSeq = 8),
        )
        assertTrue(compacted.atCompaction.isEmpty())
        assertEquals(pending.nextSession, compacted.nextSession)

        val rewound = configPendingAfterEvent(pending, AgentEvent.SessionRewound("s1", targetSeq = 5))
        assertTrue(rewound.atCompaction.isEmpty())
        assertEquals(pending.nextSession, rewound.nextSession)

        val masked = configPendingAfterEvent(
            pending,
            AgentEvent.ContextMasked("s1", 14, 250, maskedUntilSeq = 8),
        )
        assertTrue(masked.atCompaction.isEmpty())
        assertEquals(pending.nextSession, masked.nextSession)
    }

    @Test
    fun unrelatedEventsKeepPendingBadges() {
        val pending = ConfigPendingBadges(
            atCompaction = listOf("edit.mode"),
            nextSession = listOf("edit.enforce_seen_lines"),
        )
        val events = listOf(
            AgentEvent.TurnStarted("s1", "t1"),
            AgentEvent.AssistantMessage("s1", 7, 100, "t1", "hi"),
            AgentEvent.TurnFinished("s1", 10, 210, "t1", TurnStatus.Completed),
            AgentEvent.SessionRenamed("s1", 11, 220, "New"),
        )

        events.forEach { event ->
            assertEquals(event::class.simpleName, pending, configPendingAfterEvent(pending, event))
        }
    }

    @Test
    fun sessionReopenClearsBothPendingScopes() {
        val pending = ConfigPendingBadges(
            atCompaction = listOf("edit.mode"),
            nextSession = listOf("edit.enforce_seen_lines"),
        )

        assertEquals(
            ConfigPendingBadges(),
            configPendingAfterBoundary(pending, ConfigReloadBoundary.SessionReopen),
        )
    }

    @Test
    fun sessionReopenKeepsRestartKeysAndAnchorOnly() {
        val pending = ConfigPendingBadges(
            atCompaction = listOf("edit.mode"),
            nextSession = listOf("edit.enforce_seen_lines"),
            restart = listOf("embeddings.backend"),
            anchorTurnId = "t7",
        )

        assertEquals(
            ConfigPendingBadges(restart = listOf("embeddings.backend"), anchorTurnId = "t7"),
            configPendingAfterBoundary(pending, ConfigReloadBoundary.SessionReopen),
        )
    }

    @Test
    fun malformedReportFieldsAreIgnored() {
        val report = obj(
            """
            {
              "at_compaction_keys": ["edit.mode", "", 7, null],
              "next_session_keys": "not-an-array"
            }
            """.trimIndent(),
        )

        assertEquals(ConfigPendingBadges(atCompaction = listOf("edit.mode")), configPendingBadgesFromReport(report))
        assertTrue(configPendingBadgesFromReport(null).isEmpty)
    }

    @Test
    fun mergeCapturesAnchorTurnAndBoundaryPreservesIt() {
        val merged = mergeConfigPendingBadges(
            ConfigPendingBadges(),
            obj(
                """
            {
              "at_compaction_keys": ["edit.mode"],
              "next_session_keys": ["edit.enforce_seen_lines"]
            }
            """.trimIndent(),
            ),
            anchorTurnId = "t7",
        )
        assertEquals("t7", merged.anchorTurnId)
        val afterCompaction = configPendingAfterBoundary(merged, ConfigReloadBoundary.Compaction)
        assertTrue(afterCompaction.atCompaction.isEmpty())
        assertEquals(listOf("edit.enforce_seen_lines"), afterCompaction.nextSession)
        assertEquals("t7", afterCompaction.anchorTurnId)
        assertEquals(ConfigPendingBadges(), configPendingAfterBoundary(merged, ConfigReloadBoundary.SessionReopen))
    }
}
