package dev.aragent.core.data

import dev.aragent.core.data.rpc.InspectorSection
import dev.aragent.core.data.rpc.RpcCommand
import dev.aragent.core.data.rpc.RpcJson
import dev.aragent.core.data.rpc.SessionTreeEntry
import dev.aragent.core.data.rpc.nestSessionTree
import dev.aragent.core.data.rpc.parseInspectorSnapshot
import dev.aragent.core.data.rpc.parseSessionTree
import dev.aragent.core.data.rpc.toJson
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class InspectorRpcParsingTest {

    private val json = Json { ignoreUnknownKeys = true }

    @Test
    fun inspectorParsesEnvelopeAndAllSections() {
        val snapshot = parseInspectorSnapshot(
            json.parseToJsonElement(
                """
                {"data":{
                  "mcpServers":[{
                    "name":"files","status":"connected","transport":"stdio",
                    "oauth":true,"tools":["read","write"],"error":""
                  }],
                  "skills":[{
                    "name":"review","description":"Review code","source":"builtin","enabled":false
                  }],
                  "contextFiles":[{
                    "path":"src/a.kt","tokens":42,"kind":"file","exists":false
                  }],
                  "memory":[{
                    "id":"m1","text":"remember this","scope":"session",
                    "createdAt":1700000000000
                  }]
                }}
                """.trimIndent(),
            ),
        )

        val server = snapshot.mcpServers.single()
        assertEquals("files", server.name)
        assertEquals("connected", server.status)
        assertEquals("stdio", server.transport)
        assertTrue(server.oauth)
        assertTrue(server.authenticated)
        assertEquals(2, server.toolCount)

        val skill = snapshot.skills.single()
        assertEquals("review", skill.name)
        assertEquals("Review code", skill.description)
        assertFalse(skill.enabled)

        val contextFile = snapshot.contextFiles.single()
        assertEquals("src/a.kt", contextFile.path)
        assertEquals(42L, contextFile.tokens)
        assertFalse(contextFile.exists)

        val memory = snapshot.memoryEntries.single()
        assertEquals("remember this", memory.text)
        assertEquals("session", memory.scope)
        assertEquals(1700000000000L, memory.createdAt)

        assertEquals(1, snapshot.count(InspectorSection.MCP))
        assertEquals(1, snapshot.count(InspectorSection.SKILLS))
        assertEquals(1, snapshot.count(InspectorSection.CONTEXT))
        assertEquals(1, snapshot.count(InspectorSection.MEMORY))
        assertEquals(4, snapshot.totalCount)
        assertFalse(snapshot.isEmpty)
    }

    @Test
    fun inspectorAcceptsSectionWrappersAndStringEntries() {
        val snapshot = parseInspectorSnapshot(
            json.parseToJsonElement(
                """
                {"inspector":{
                  "mcp":{"servers":[{"serverName":"shell","status":"ready"}]},
                  "skills":["alpha","beta"],
                  "context":{"files":[{"path":"AGENTS.md","tokens":"12"}]},
                  "memory":{"entries":[{"content":"note","createdAt":"1700000000"}]}
                }}
                """.trimIndent(),
            ),
        )

        assertEquals("shell", snapshot.mcpServers.single().name)
        assertTrue(snapshot.mcpServers.single().authenticated)
        assertEquals(listOf("alpha", "beta"), snapshot.skills.map { it.name })
        assertEquals(12L, snapshot.contextFiles.single().tokens)
        assertEquals("note", snapshot.memoryEntries.single().text)
        assertEquals(1700000000L, snapshot.memoryEntries.single().createdAt)
    }

    @Test
    fun inspectorDegradesOnMissingOrMalformedSections() {
        assertTrue(parseInspectorSnapshot(null).isEmpty)
        assertEquals(0, parseInspectorSnapshot(json.parseToJsonElement("\"nope\"")).totalCount)

        val partial = parseInspectorSnapshot(
            json.parseToJsonElement(
                """
                {"skills":[{"description":"missing name"},{"name":"ok"}],"memory":[{"text":"x"},null]}
                """.trimIndent(),
            ),
        )
        assertEquals(listOf("ok"), partial.skills.map { it.name })
        assertEquals(1, partial.memoryEntries.size)
        assertTrue(partial.mcpServers.isEmpty())
        assertTrue(partial.contextFiles.isEmpty())
    }

    @Test
    fun sessionTreeParsesNestedChildrenWithParentLinks() {
        val entries = parseSessionTree(
            json.parseToJsonElement(
                """
                {"data":{"entries":[{
                  "id":"root","role":"user","label":"Root","active":true,
                  "children":[{"id":"child","role":"assistant","preview":"answer"}]
                }]}}
                """.trimIndent(),
            ),
        )

        val root = entries.single()
        assertEquals("root", root.id)
        assertEquals("user", root.role)
        assertTrue(root.active)
        val child = root.children.single()
        assertEquals("child", child.id)
        assertEquals("answer", child.preview)
        assertEquals("root", child.parentId)
    }

    @Test
    fun sessionTreeAcceptsFlatEntriesAndOrphanRoots() {
        val roots = nestSessionTree(
            listOf(
                SessionTreeEntry(id = "a", label = "A"),
                SessionTreeEntry(id = "b", parentId = "a", label = "B"),
                SessionTreeEntry(id = "orphan", parentId = "missing", label = "C"),
            ),
        )

        assertEquals(listOf("a", "orphan"), roots.map { it.id })
        assertEquals("b", roots.first().children.single().id)
        assertTrue(roots.last().children.isEmpty())
    }

    @Test
    fun sessionTreeDegradesOnMalformedPayload() {
        assertTrue(parseSessionTree(null).isEmpty())
        assertTrue(
            parseSessionTree(json.parseToJsonElement("""{"entries":[null,42,{}]}""")).isEmpty(),
        )
    }

    @Test
    fun sessionTreeSurfacesRootlessCycles() {
        val roots = nestSessionTree(
            listOf(
                SessionTreeEntry(id = "a", parentId = "b", label = "A"),
                SessionTreeEntry(id = "b", parentId = "a", label = "B"),
                SessionTreeEntry(id = "root", label = "R"),
            ),
        )

        assertEquals(listOf("root", "a"), roots.map { it.id })
        val cycle = roots.last().children.single()
        assertEquals("b", cycle.id)
        assertEquals("a", cycle.children.single().id)
        assertTrue(cycle.children.single().children.isEmpty())
    }

    @Test
    fun forkEncodesOptionalEntryId() {
        val withEntry = RpcJson.parseToJsonElement(
            RpcCommand.Fork(entryId = "branch-7").toJson(),
        ).jsonObject
        assertEquals("fork", withEntry["type"]?.jsonPrimitive?.contentOrNull)
        assertEquals("branch-7", withEntry["entryId"]?.jsonPrimitive?.contentOrNull)

        val defaultFork = RpcCommand.Fork().toJson()
        assertFalse(defaultFork.contains("entryId"))
    }

    @Test
    fun newCommandsEncodeDiscriminatorsAndBashContextFlag() {
        fun encoded(command: RpcCommand): String =
            RpcJson.parseToJsonElement(command.toJson()).jsonObject["type"]
                ?.jsonPrimitive?.contentOrNull.orEmpty()

        assertEquals("get_inspector", encoded(RpcCommand.GetInspector()))
        assertEquals("get_session_tree", encoded(RpcCommand.GetSessionTree()))
        assertEquals("mcp_login", encoded(RpcCommand.McpLogin(serverName = "files")))
        assertEquals("mcp_logout", encoded(RpcCommand.McpLogout(serverName = "files")))

        val login = RpcJson.parseToJsonElement(
            RpcCommand.McpLogin(serverName = "files").toJson(),
        ).jsonObject
        assertEquals("files", login["serverName"]?.jsonPrimitive?.contentOrNull)

        val excluded = RpcJson.parseToJsonElement(
            RpcCommand.Bash(command = "ls", excludeFromContext = true).toJson(),
        ).jsonObject
        assertTrue(excluded["excludeFromContext"]?.jsonPrimitive?.contentOrNull == "true")

        val included = RpcJson.parseToJsonElement(
            RpcCommand.Bash(command = "ls", excludeFromContext = false).toJson(),
        ).jsonObject
        assertTrue(included["excludeFromContext"]?.jsonPrimitive?.contentOrNull == "false")

        val defaultBash = RpcCommand.Bash(command = "ls").toJson()
        assertFalse(defaultBash.contains("excludeFromContext"))
    }
}
