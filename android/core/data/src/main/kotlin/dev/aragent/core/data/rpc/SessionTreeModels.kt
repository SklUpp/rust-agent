package dev.aragent.core.data.rpc

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject

/**
 * One node of the `/tree` view. Entries are decoded tolerantly: an old or
 * partial `get_session_tree` response yields an empty list instead of a crash.
 */
@Serializable
data class SessionTreeEntry(
    val id: String = "",
    val parentId: String? = null,
    val role: String? = null,
    val branch: String? = null,
    val label: String = "",
    val preview: String = "",
    val timestamp: Long? = null,
    val active: Boolean = false,
    val children: List<SessionTreeEntry> = emptyList(),
)

private const val MAX_TREE_DEPTH = 32
private const val MAX_LABEL_CHARS = 80

/**
 * Decodes a `get_session_tree` payload. Accepts `{entries:[...]}`,
 * `{tree:{...}}`, a bare array, or a single node object; unknown fields are
 * ignored and malformed entries are skipped.
 */
fun parseSessionTree(element: JsonElement?): List<SessionTreeEntry> {
    val payload = element.unwrapEnvelope(
        "data",
        "result",
        "payload",
        "sessionTree",
        "session_tree",
        "tree",
    )
    val array: JsonArray = when (payload) {
        is JsonArray -> payload
        is JsonObject -> payload.arrayValue(
            "entries",
            "nodes",
            "tree",
            "items",
            "messages",
            "branchMessages",
            "branch_messages",
        ) ?: return emptyList()
        else -> return emptyList()
    }
    val state = TreeParseState()
    return array.mapNotNull { item ->
        (item as? JsonObject)?.let { parseTreeEntry(it, parentId = null, state = state, depth = 0) }
    }
}

/**
 * Converts a flat list carrying [SessionTreeEntry.parentId] links into a tree.
 * Orphaned or cyclic entries stay roots/leaves; order is preserved.
 */
fun nestSessionTree(entries: List<SessionTreeEntry>): List<SessionTreeEntry> {
    if (entries.isEmpty()) return emptyList()
    val normalized = entries.mapIndexed { index, entry ->
        if (entry.id.isNotBlank()) entry else entry.copy(id = "entry-$index")
    }
    val known = normalized.mapTo(HashSet()) { it.id }
    val childrenOf = LinkedHashMap<String, MutableList<SessionTreeEntry>>()
    val roots = mutableListOf<SessionTreeEntry>()
    for (entry in normalized) {
        val parent = entry.parentId
        if (parent != null && parent != entry.id && parent in known) {
            childrenOf.getOrPut(parent) { mutableListOf() }.add(entry)
        } else {
            roots.add(entry)
        }
    }
    fun attach(entry: SessionTreeEntry, seen: MutableSet<String>, depth: Int): SessionTreeEntry {
        if (depth >= MAX_TREE_DEPTH || !seen.add(entry.id)) {
            return entry.copy(children = emptyList())
        }
        val children = childrenOf[entry.id].orEmpty().map { child ->
            attach(child, seen, depth + 1)
        }
        return entry.copy(children = children)
    }
    fun collectIds(entry: SessionTreeEntry, target: MutableSet<String>) {
        target += entry.id
        entry.children.forEach { collectIds(it, target) }
    }
    val emitted = mutableSetOf<String>()
    val result = mutableListOf<SessionTreeEntry>()
    roots.forEach { root ->
        if (emitted.add(root.id)) {
            val tree = attach(root, mutableSetOf(), 0)
            result += tree
            collectIds(tree, emitted)
        }
    }
    // Rootless cycles (A <-> B) are unreachable from any root; surface them at
    // depth 0 (cycle-cut) instead of silently dropping their nodes.
    for (entry in normalized) {
        if (entry.id !in emitted) {
            val tree = attach(entry, mutableSetOf(), 0)
            result += tree
            collectIds(tree, emitted)
        }
    }
    return result
}

private class TreeParseState {
    var counter = 0
}

private fun parseTreeEntry(
    obj: JsonObject,
    parentId: String?,
    state: TreeParseState,
    depth: Int,
): SessionTreeEntry? {
    val explicitId = obj.stringValue("id", "entryId", "entry_id", "nodeId", "node_id")
    val preview = obj.stringValue(
        "preview",
        "summary",
        "text",
        "content",
        "message",
        "description",
    ).orEmpty()
    val role = obj.stringValue("role", "kind")
    val label = obj.stringValue("label", "title", "name", "role", "kind", "type")
        ?: preview.lineSequence().firstOrNull()?.trim()?.take(MAX_LABEL_CHARS).orEmpty()
    val nodeId = explicitId ?: "entry-${state.counter++}"
    val children = if (depth < MAX_TREE_DEPTH) {
        obj.arrayValue("children", "branches", "entries")
            ?.mapNotNull { item ->
                (item as? JsonObject)?.let {
                    parseTreeEntry(it, nodeId, state, depth + 1)
                }
            }
            .orEmpty()
    } else {
        emptyList()
    }
    val hasContent = explicitId != null || preview.isNotEmpty() || label.isNotEmpty() ||
        role != null || children.isNotEmpty()
    if (!hasContent) return null
    return SessionTreeEntry(
        id = nodeId,
        parentId = obj.stringValue("parentId", "parent_id", "parent") ?: parentId,
        role = role,
        branch = obj.stringValue("branch", "branchName", "branch_name"),
        label = label,
        preview = preview,
        timestamp = obj.longValue("timestamp", "time", "createdAt", "created_at", "at", "ts"),
        active = obj.boolValue(
            "active",
            "current",
            "isActive",
            "is_active",
            "isCurrent",
            "is_current",
        ) ?: false,
        children = children,
    )
}
