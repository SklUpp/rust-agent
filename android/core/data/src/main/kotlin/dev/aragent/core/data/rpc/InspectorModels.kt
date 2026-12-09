package dev.aragent.core.data.rpc

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject

/** Sections rendered by the Settings inspector. */
enum class InspectorSection { MCP, SKILLS, CONTEXT, MEMORY }

/** One MCP server as reported by the runtime inspector. */
@Serializable
data class InspectorMcpServer(
    val name: String = "",
    val status: String = "",
    val transport: String? = null,
    val url: String? = null,
    val oauth: Boolean = false,
    val authenticated: Boolean = false,
    val toolCount: Int = 0,
    val error: String? = null,
    val authUrl: String? = null,
)

/** One skill visible to the runtime. */
@Serializable
data class InspectorSkill(
    val name: String = "",
    val description: String = "",
    val source: String? = null,
    val enabled: Boolean = true,
)

/** One file contributing to the session context window. */
@Serializable
data class InspectorContextFile(
    val path: String = "",
    val tokens: Long = 0L,
    val kind: String? = null,
    val exists: Boolean = true,
)

/** One stored memory entry. */
@Serializable
data class InspectorMemoryEntry(
    val id: String = "",
    val text: String = "",
    val scope: String? = null,
    val createdAt: Long? = null,
)

/**
 * Tolerant `get_inspector` snapshot. Missing sections and malformed entries
 * degrade to empty lists so the settings sheet still renders.
 */
@Serializable
data class InspectorSnapshot(
    val mcpServers: List<InspectorMcpServer> = emptyList(),
    val skills: List<InspectorSkill> = emptyList(),
    val contextFiles: List<InspectorContextFile> = emptyList(),
    val memoryEntries: List<InspectorMemoryEntry> = emptyList(),
    val generatedAt: Long? = null,
) {
    val isEmpty: Boolean
        get() = mcpServers.isEmpty() && skills.isEmpty() &&
            contextFiles.isEmpty() && memoryEntries.isEmpty()

    val totalCount: Int
        get() = mcpServers.size + skills.size + contextFiles.size + memoryEntries.size

    fun count(section: InspectorSection): Int = when (section) {
        InspectorSection.MCP -> mcpServers.size
        InspectorSection.SKILLS -> skills.size
        InspectorSection.CONTEXT -> contextFiles.size
        InspectorSection.MEMORY -> memoryEntries.size
    }

    fun isSectionEmpty(section: InspectorSection): Boolean = count(section) == 0
}

private const val MAX_TEXT_CHARS = 500

/**
 * Decodes a `get_inspector` response. Accepts `{data:{...}}`,
 * `{inspector:{...}}`, `{mcp:[...], skills:[...]}`, section wrappers such as
 * `{context:{files:[...]}}`, and bare string arrays. Never throws.
 */
fun parseInspectorSnapshot(element: JsonElement?): InspectorSnapshot {
    val payload = element.unwrapEnvelope(
        "data",
        "result",
        "payload",
        "inspector",
        "snapshot",
    )
    val root = payload as? JsonObject ?: return InspectorSnapshot()
    return InspectorSnapshot(
        mcpServers = root.sectionValues(
            "mcpServers",
            "mcp_servers",
            "mcp",
            "servers",
            "mcpServerList",
            "mcp_server_list",
        ).mapNotNull(::parseMcpServer),
        skills = root.sectionValues("skills", "skillList", "skill_list")
            .mapNotNull(::parseSkill),
        contextFiles = root.sectionValues(
            "contextFiles",
            "context_files",
            "context",
            "files",
            "contextFileList",
            "context_file_list",
        ).mapNotNull(::parseContextFile),
        memoryEntries = root.sectionValues(
            "memoryEntries",
            "memory_entries",
            "memory",
            "memories",
            "memoryList",
            "memory_list",
        ).mapNotNull(::parseMemoryEntry),
        generatedAt = root.longValue("generatedAt", "generated_at", "timestamp", "time"),
    )
}

private fun parseMcpServer(item: JsonElement): InspectorMcpServer? {
    val obj = item as? JsonObject ?: run {
        val name = item.stringOrNull() ?: return null
        return InspectorMcpServer(name = name)
    }
    val name = obj.stringValue("name", "serverName", "server_name", "server", "id") ?: return null
    val status = obj.stringValue("status", "state").orEmpty()
    val tools = obj["tools"] ?: obj["toolNames"] ?: obj["tool_names"]
    val toolCount = obj.longValue("toolCount", "tool_count", "toolsCount", "tools_count")
        ?.toInt()
        ?: (tools as? JsonArray)?.size
        ?: 0
    val authenticated = obj.boolValue(
        "authenticated",
        "connected",
        "authorized",
        "loggedIn",
        "logged_in",
    ) ?: status.contains("connect", ignoreCase = true) ||
        status.contains("ready", ignoreCase = true)
    return InspectorMcpServer(
        name = name,
        status = status,
        transport = obj.stringValue("transport", "type", "kind"),
        url = obj.stringValue("url", "endpoint", "serverUrl", "server_url"),
        oauth = obj.boolValue(
            "oauth",
            "requiresAuth",
            "requires_auth",
            "oauthRequired",
            "oauth_required",
        ) ?: false,
        authenticated = authenticated,
        toolCount = toolCount,
        error = obj.stringValue("error", "errorMessage", "error_message"),
        authUrl = obj.stringValue("authUrl", "auth_url", "oauthUrl", "oauth_url", "launchUrl"),
    )
}

private fun parseSkill(item: JsonElement): InspectorSkill? {
    val obj = item as? JsonObject ?: run {
        val name = item.stringOrNull() ?: return null
        return InspectorSkill(name = name)
    }
    val name = obj.stringValue("name", "skill", "id") ?: return null
    return InspectorSkill(
        name = name,
        description = obj.stringValue("description", "summary", "text")
            ?.take(MAX_TEXT_CHARS)
            .orEmpty(),
        source = obj.stringValue("source", "origin", "path", "file"),
        enabled = obj.boolValue(
            "enabled",
            "active",
            "available",
            "isEnabled",
            "is_enabled",
        ) ?: true,
    )
}

private fun parseContextFile(item: JsonElement): InspectorContextFile? {
    val obj = item as? JsonObject ?: run {
        val path = item.stringOrNull() ?: return null
        return InspectorContextFile(path = path)
    }
    val path = obj.stringValue(
        "path",
        "file",
        "name",
        "relativePath",
        "relative_path",
        "source",
    ) ?: return null
    return InspectorContextFile(
        path = path,
        tokens = obj.longValue("tokens", "tokenCount", "token_count", "tokensEstimate") ?: 0L,
        kind = obj.stringValue("kind", "type", "category"),
        exists = obj.boolValue("exists", "present", "available") ?: true,
    )
}

private fun parseMemoryEntry(item: JsonElement): InspectorMemoryEntry? {
    val obj = item as? JsonObject ?: run {
        val text = item.stringOrNull() ?: return null
        return InspectorMemoryEntry(text = text)
    }
    val text = obj.stringValue("text", "content", "memory", "value", "summary")
        ?.take(MAX_TEXT_CHARS)
    val id = obj.stringValue("id", "memoryId", "memory_id", "key")
    if (text.isNullOrEmpty() && id == null) return null
    return InspectorMemoryEntry(
        id = id.orEmpty(),
        text = text.orEmpty(),
        scope = obj.stringValue("scope", "namespace", "kind"),
        createdAt = obj.longValue("createdAt", "created_at", "timestamp", "asserted", "at"),
    )
}
