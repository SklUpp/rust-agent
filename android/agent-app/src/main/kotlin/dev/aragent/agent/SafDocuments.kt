package dev.aragent.agent

import android.content.ContentResolver
import android.database.Cursor
import android.net.Uri
import android.provider.DocumentsContract
import java.io.InputStream
import java.io.OutputStream

/**
 * SAF tree access through [DocumentsContract] + one-projection
 * [ContentResolver.query] per directory. Deliberately avoids
 * `DocumentFile`: its lazy per-attribute IPC makes recursive imports
 * ~20x slower and issues one binder call per stat.
 */
internal class SafTreeReader(
    private val resolver: ContentResolver,
    private val treeUri: Uri,
) : WorkspaceTreeReader {

    private val rootId: String? = treeRootIdOrNull(treeUri)

    override fun children(parentId: String): List<TreeDocument> {
        if (rootId == null) return emptyList()
        val projection = arrayOf(
            DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            DocumentsContract.Document.COLUMN_MIME_TYPE,
            DocumentsContract.Document.COLUMN_SIZE,
        )
        return runCatching {
            val childrenUri =
                DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentId)
            resolver.query(childrenUri, projection, null, null, null)?.use { cursor ->
                val indexes = TreeColumns(
                    id = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DOCUMENT_ID),
                    name = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DISPLAY_NAME),
                    mime = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_MIME_TYPE),
                    size = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_SIZE),
                )
                val out = ArrayList<TreeDocument>()
                while (cursor.moveToNext()) {
                    readTreeDocument(cursor, indexes)?.let(out::add)
                }
                out
            }
        }.getOrNull() ?: emptyList()
    }

    override fun openDocument(docId: String): InputStream? {
        if (rootId == null) return null
        return runCatching {
            val uri = DocumentsContract.buildDocumentUriUsingTree(treeUri, docId)
            resolver.openInputStream(uri)
        }.getOrNull()
    }

    fun rootDocumentId(): String = rootId.orEmpty()
}

private fun treeRootIdOrNull(treeUri: Uri): String? =
    if (!DocumentsContract.isTreeUri(treeUri)) {
        null
    } else {
        runCatching { DocumentsContract.getTreeDocumentId(treeUri) }
            .getOrNull()
            ?.takeIf { it.isNotBlank() }
    }

private data class TreeColumns(val id: Int, val name: Int, val mime: Int, val size: Int)

private fun Cursor.stringOrNull(index: Int): String? =
    if (index < 0 || isNull(index)) null else getString(index)

private fun readTreeDocument(cursor: Cursor, indexes: TreeColumns): TreeDocument? {
    val id = cursor.stringOrNull(indexes.id)
    val name = cursor.stringOrNull(indexes.name)
    if (id == null || name == null) return null
    val mime = cursor.stringOrNull(indexes.mime) ?: ""
    val size = if (indexes.size < 0 || cursor.isNull(indexes.size)) 0L else cursor.getLong(indexes.size)
    return TreeDocument(
        id = id,
        name = name,
        mimeType = mime,
        isDirectory = mime == DocumentsContract.Document.MIME_TYPE_DIR,
        size = size,
    )
}

/** Resolves a child through the name cache, re-listing the parent on a
 *  miss so externally created siblings are found; a cache hit never
 *  triggers another provider query. */
internal fun resolveSafChild(
    name: String,
    cache: MutableMap<String, String>,
    query: (MutableMap<String, String>) -> Unit,
): String? {
    if (name !in cache) query(cache)
    return cache[name]
}

/** SAF tree writer for folder export. Keeps a small doc-id cache so
 *  each created/queried child is addressed without re-listing the
 *  whole tree. */
internal class SafTreeWriter(
    private val resolver: ContentResolver,
    private val treeUri: Uri,
) : WorkspaceTreeWriter {

    private val rootId: String? = treeRootIdOrNull(treeUri)
    private val childIds = HashMap<List<String>, String>()
    private val childNames = HashMap<List<String>, MutableMap<String, String>>()

    private fun parentId(parentPath: List<String>): String? {
        var docId = rootId
        for (depth in parentPath.indices) {
            if (docId == null) return null
            val path = parentPath.subList(0, depth + 1)
            docId = childIds[path] ?: findChild(docId, parentPath.subList(0, depth), parentPath[depth])
        }
        return docId
    }

    private fun queryChildren(
        parentDocId: String,
        parentPath: List<String>,
        cache: MutableMap<String, String>,
    ) {
        val projection = arrayOf(
            DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            DocumentsContract.Document.COLUMN_DISPLAY_NAME,
        )
        val cursor = runCatching {
            val childrenUri =
                DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentDocId)
            resolver.query(childrenUri, projection, null, null, null)
        }.getOrNull() ?: return
        cursor.use { c ->
            val idIndex = c.getColumnIndex(DocumentsContract.Document.COLUMN_DOCUMENT_ID)
            val nameIndex = c.getColumnIndex(DocumentsContract.Document.COLUMN_DISPLAY_NAME)
            if (idIndex < 0 || nameIndex < 0) return@use
            while (c.moveToNext()) {
                val id = c.stringOrNull(idIndex)
                val childName = c.stringOrNull(nameIndex)
                if (id != null && childName != null) {
                    cache[childName] = id
                    childIds[parentPath + childName] = id
                }
            }
        }
    }

    private fun findChild(parentDocId: String, parentPath: List<String>, name: String): String? {
        val cache = childNames.getOrPut(parentPath) { HashMap() }
        return resolveSafChild(name, cache) {
            queryChildren(parentDocId, parentPath, it)
        }
    }

    private fun createChildDoc(
        parentDocId: String,
        parentPath: List<String>,
        name: String,
        mimeType: String,
    ): String? {
        val created = runCatching {
            val parentDocUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, parentDocId)
            DocumentsContract.createDocument(resolver, parentDocUri, mimeType, name)
        }.getOrNull()
        val id = created?.let { doc ->
            runCatching { DocumentsContract.getDocumentId(doc) }.getOrNull()
        }
        return id?.also {
            childIds[parentPath + name] = it
            childNames.getOrPut(parentPath) { HashMap() }[name] = it
        }
    }

    override fun exists(parentPath: List<String>, name: String): Boolean {
        val parent = parentId(parentPath) ?: return false
        return findChild(parent, parentPath, name) != null
    }

    override fun createDirectory(parentPath: List<String>, name: String): Boolean {
        val parent = parentId(parentPath) ?: return false
        return findChild(parent, parentPath, name) != null ||
            createChildDoc(parent, parentPath, name, DocumentsContract.Document.MIME_TYPE_DIR) != null
    }

    private fun ensureFileDoc(parentPath: List<String>, name: String, overwrite: Boolean): String? {
        val parent = parentId(parentPath) ?: return null
        val existing = findChild(parent, parentPath, name)
        return when {
            existing == null -> createChildDoc(parent, parentPath, name, "application/octet-stream")
            overwrite -> existing
            else -> null
        }
    }

    override fun openFile(
        parentPath: List<String>,
        name: String,
        overwrite: Boolean,
    ): OutputStream? {
        val docId = ensureFileDoc(parentPath, name, overwrite) ?: return null
        return runCatching {
            val docUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, docId)
            resolver.openOutputStream(docUri, "wt")
        }.getOrNull()
    }
}
