package dev.aragent.agent

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonArray
import kotlinx.serialization.json.add
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** ATT-45 8.3 pure seams: DTO → display mapping (status keys, warning
 *  selection, trust-hash fence), stable server ordering, and
 *  snake_case wire decode of the generated MCP DTOs. No Android
 *  framework — the ViewModel itself cannot be instantiated here. */
class Att45McpUiTest {

    private fun server(
        id: String = "fs",
        transport: String = "stdio",
        trusted: Boolean = true,
        trustHash: String? = "sha256:abc",
        status: String = "ready",
    ) = McpServerView(
        id = id,
        transport = transport,
        command = "npx -y server",
        trusted = trusted,
        trustHash = trustHash,
        status = status,
    )

    // Status label keys: wire values normalize; unknown passes through.

    @Test
    fun statusKeysNormalizeKnownValues() {
        assertEquals("disabled", mcpStatusKey(server(status = "disabled")))
        assertEquals("untrusted", mcpStatusKey(server(status = "untrusted")))
        assertEquals("ready", mcpStatusKey(server(status = " READY ")))
        assertEquals("pending_restart", mcpStatusKey(server(status = "pending_restart")))
        assertEquals("weird_state", mcpStatusKey(server(status = "weird_state")))
    }

    // Warning selection: rug_pull flag alone, untrusted code, other codes.

    @Test
    fun warningKindsSelectRugPullThenUntrustedThenOther() {
        val rug = server().copy(
            rugPull = true,
            warnings = listOf(McpWarningView(code = "mcp_untrusted")),
        )
        assertEquals(
            listOf(McpWarningKind.RUG_PULL, McpWarningKind.UNTRUSTED),
            mcpWarningKinds(rug),
        )
        assertEquals(
            listOf(McpWarningKind.RUG_PULL),
            mcpWarningKinds(server().copy(warnings = listOf(McpWarningView(code = "mcp_rug_pull")))),
        )
        assertEquals(
            listOf(McpWarningKind.UNTRUSTED),
            mcpWarningKinds(server().copy(warnings = listOf(McpWarningView(code = "MCP_UNTRUSTED")))),
        )
        assertEquals(
            listOf(McpWarningKind.OTHER),
            mcpWarningKinds(server().copy(warnings = listOf(McpWarningView(code = "mcp_slow")))),
        )
        assertTrue(mcpWarningKinds(server()).isEmpty())
    }

    // Trust offer + hash requirement: never trust without the exact hash.

    @Test
    fun trustOfferedOnlyWhenUntrustedOrRugPull() {
        assertFalse(mcpOffersTrust(server(trusted = true)))
        assertTrue(mcpOffersTrust(server(trusted = false)))
        assertTrue(mcpOffersTrust(server(trusted = true).copy(rugPull = true)))
    }

    @Test
    fun expectedHashComesFromTrustHashOnlyWhenOffered() {
        assertEquals("sha256:abc", expectedMcpTrustHash(server(trusted = false)))
        assertEquals("sha256:abc", expectedMcpTrustHash(server(trusted = true).copy(rugPull = true)))
        assertNull(expectedMcpTrustHash(server(trusted = true)))
        assertNull(expectedMcpTrustHash(server(trusted = false, trustHash = null)))
        assertNull(expectedMcpTrustHash(server(trusted = false, trustHash = "  ")))
    }

    @Test
    fun canTrustRequiresExactExpectedHash() {
        val untrusted = server(trusted = false, trustHash = "sha256:abc")
        assertTrue(canTrustMcp(untrusted, "sha256:abc"))
        assertTrue(canTrustMcp(untrusted, "  sha256:abc  "))
        assertFalse(canTrustMcp(untrusted, null))
        assertFalse(canTrustMcp(untrusted, ""))
        assertFalse(canTrustMcp(untrusted, "sha256:other"))
        // Trusted server: even the matching hash trusts nothing.
        assertFalse(canTrustMcp(server(trusted = true), "sha256:abc"))
        // No known hash: nothing can be trusted blind.
        assertFalse(canTrustMcp(server(trusted = false, trustHash = null), "sha256:abc"))
    }

    // Stable ordering + empty/error surface states.

    @Test
    fun serverListOrderingIsStableById() {
        val b = server(id = "b")
        val a1 = server(id = "a", transport = "http")
        val a2 = server(id = "a", transport = "stdio")
        val c = server(id = "c")
        assertEquals(listOf(a1, a2, b, c), sortedMcpServers(listOf(b, a1, a2, c)))
        assertTrue(sortedMcpServers(emptyList()).isEmpty())
    }

    @Test
    fun listFoldSetsErrorOnFailureAndMapsServersOnSuccess() {
        val busy = McpUiState(
            servers = listOf(server(id = "old")),
            loading = true,
            busyServerIds = setOf("old"),
        )
        val failed = mcpUiStateAfterList(busy, decoded = null, error = "generic")
        assertFalse(failed.loading)
        assertEquals("generic", failed.error)
        assertEquals(listOf(server(id = "old")), failed.servers)
        assertEquals(setOf("old"), failed.busyServerIds)

        val succeeded = mcpUiStateAfterList(
            busy,
            decoded = McpListResult(servers = listOf(server(id = "z"), server(id = "a"))),
            error = "generic",
        )
        assertFalse(succeeded.loading)
        assertNull(succeeded.error)
        assertEquals(listOf("a", "z"), succeeded.servers.map { it.id })
        assertEquals(setOf("old"), succeeded.busyServerIds)
    }

    @Test
    fun trustFenceInStateRefusesMissingAndStaleServers() {
        val state = McpUiState(servers = listOf(server(trusted = false)))
        assertTrue(canTrustMcpIn(state, "fs", "sha256:abc"))
        assertFalse(canTrustMcpIn(state, "missing", "sha256:abc"))
        assertFalse(canTrustMcpIn(state, "fs", "sha256:stale"))
        assertFalse(canTrustMcpIn(state, "fs", null))
        assertFalse(canTrustMcpIn(McpUiState(), "fs", "sha256:abc"))
    }

    @Test
    fun sessionBoundaryResetClearsMcpState() {
        val withMcp = AgentChatUiState(
            mcpUiState = McpUiState(servers = listOf(server()), loading = true),
        )
        val cleared = withMcp.withoutMcpState()
        assertEquals(McpUiState(), cleared.mcpUiState)
        val clean = AgentChatUiState()
        assertEquals(clean, clean.withoutMcpState())
    }

    @Test
    fun decodeIgnoresUnknownKeysButRejectsMissingRequiredFields() {
        val wire = buildJsonObject {
            putJsonArray("servers") {
                add(
                    buildJsonObject {
                        put("id", "fs")
                        put("transport", "stdio")
                        put("future_field", "ignored")
                    },
                )
            }
        }
        assertEquals("fs", decodeMcpListResult(wire)?.servers?.single()?.id)
    }

    // Tool mapping: denied/disabled pass through verbatim for labels.

    @Test
    fun toolLabelsUseDeniedThenDisabledFlags() {
        val denied = McpToolView(
            name = "read",
            exposedName = "mcp__fs__read",
            description = "Read a file",
            enabled = true,
            denied = true,
        )
        val disabled = McpToolView(
            name = "write",
            exposedName = "mcp__fs__write",
            enabled = false,
        )
        val servers = sortedMcpServers(listOf(server().copy(tools = listOf(denied, disabled))))
        assertEquals("mcp__fs__read", servers.single().tools[0].exposedName)
        assertTrue(servers.single().tools[0].denied)
        assertFalse(servers.single().tools[1].enabled)
    }

    // Wire decode: snake_case `trust_hash` / `rug_pull` via generated
    // DTOs; malformed/absent results decode to null (generic error).

    @Test
    fun decodeMcpListResultMapsSnakeCaseWire() {
        val wire = buildJsonObject {
            putJsonArray("servers") {
                add(
                    buildJsonObject {
                        put("id", "fs")
                        put("transport", "stdio")
                        put("command", "npx -y server")
                        put("enabled", true)
                        put("trusted", false)
                        put("trust_hash", "sha256:abc")
                        put("status", "untrusted")
                        put("rug_pull", false)
                        putJsonArray("tools") {
                            add(
                                buildJsonObject {
                                    put("name", "read")
                                    put("exposed_name", "mcp__fs__read")
                                    put("description", "Read a file")
                                    put("enabled", true)
                                    put("denied", false)
                                },
                            )
                        }
                        putJsonArray("warnings") {
                            add(
                                buildJsonObject {
                                    put("code", "mcp_untrusted")
                                    put("server", "fs")
                                    put("message", "untrusted server")
                                },
                            )
                        }
                    },
                )
            }
        }
        val decoded = decodeMcpListResult(wire)
        assertEquals(1, decoded?.servers?.size)
        val view = decoded!!.servers.single()
        assertEquals("fs", view.id)
        assertEquals("stdio", view.transport)
        assertEquals("npx -y server", view.command)
        assertNull(view.url)
        assertTrue(view.enabled)
        assertFalse(view.trusted)
        assertEquals("sha256:abc", view.trustHash)
        assertEquals("untrusted", view.status)
        assertFalse(view.rugPull)
        assertEquals("Read a file", view.tools.single().description)
        assertEquals("untrusted server", view.warnings.single().message)
        assertEquals(listOf(McpWarningKind.UNTRUSTED), mcpWarningKinds(view))
        assertTrue(canTrustMcp(view, "sha256:abc"))
    }

    @Test
    fun decodeMcpListResultRejectsAbsentAndMalformed() {
        assertNull(decodeMcpListResult(null))
        // Missing required `id`/`transport`: malformed → null, never a
        // half-trusted list.
        val incomplete = buildJsonObject {
            putJsonArray("servers") {
                add(buildJsonObject { put("status", "ready") })
            }
        }
        assertNull(decodeMcpListResult(incomplete))
        // Round-trip through the shared Json instance shape: an empty
        // servers array is a valid empty state, not an error.
        val emptyWire = Json.parseToJsonElement("""{"servers":[]}""").let {
            it as kotlinx.serialization.json.JsonObject
        }
        assertEquals(emptyList<McpServerView>(), decodeMcpListResult(emptyWire)?.servers)
    }

    // Destination restore keys include Mcp (process-death round-trip).

    @Test
    fun mcpDestinationKeyRoundTrips() {
        assertEquals("mcp", appDestinationKey(AppDestination.Mcp))
        assertEquals(AppDestination.Mcp, appDestinationForKey("mcp"))
        assertEquals(AppDestination.Chat, appDestinationForKey("bogus"))
    }

    @Test
    fun dismissMcpOnlyLeavesMcp() {
        val mcp = AgentChatUiState(destination = AppDestination.Mcp)
        assertEquals(AppDestination.Chat, mcp.dismissMcpDestination().destination)
        val chat = AgentChatUiState(destination = AppDestination.Chat)
        assertEquals(chat, chat.dismissMcpDestination())
        val providers = AgentChatUiState(destination = AppDestination.Providers)
        assertEquals(providers, providers.dismissMcpDestination())
    }

    @Test
    fun mcpNavigationGuardMatchesProvidersGuard() {
        val idleConnected = AgentChatUiState(connecting = false, connected = true)
        assertTrue(canNavigateToMcp(idleConnected))
        assertFalse(canNavigateToMcp(idleConnected.copy(connected = false)))
        assertFalse(canNavigateToMcp(idleConnected.copy(connecting = true)))
        assertFalse(canNavigateToMcp(idleConnected.copy(running = true)))
        assertFalse(canNavigateToMcp(idleConnected.copy(sessionBusy = true)))
    }
}
