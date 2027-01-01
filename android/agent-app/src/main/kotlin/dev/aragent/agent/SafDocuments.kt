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

    override fun children(parentId: String): List<TreeDocument> {
        val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentId)
        val projection = arrayOf(
            DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            DocumentsContract.Document.COLUMN_MIME_TYPE,
            DocumentsContract.Document.COLUMN_SIZE,
        )
        val out = ArrayList<TreeDocument>()
        val cursor = resolver.query(childrenUri, projection, null, null, null) ?: return out
        cursor.use { c ->
            val indexes = TreeColumns(
                id = c.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_DOCUMENT_ID),
                name = c.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_DISPLAY_NAME),
                mime = c.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_MIME_TYPE),
                size = c.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_SIZE),
            )
            while (c.moveToNext()) {
                readTreeDocument(c, indexes)?.let(out::add)
            }
        }
        return out
    }

    override fun openDocument(docId: String): InputStream? {
        val uri = DocumentsContract.buildDocumentUriUsingTree(treeUri, docId)
        return runCatching { resolver.openInputStream(uri) }.getOrNull()
    }

    fun rootDocumentId(): String = DocumentsContract.getTreeDocumentId(treeUri)
}

private data class TreeColumns(val id: Int, val name: Int, val mime: Int, val size: Int)

private fun readTreeDocument(cursor: Cursor, indexes: TreeColumns): TreeDocument? {
    val id = cursor.getString(indexes.id)
    val name = cursor.getString(indexes.name)
    if (id == null || name == null) return null
    val mime = cursor.getString(indexes.mime) ?: ""
    val size = if (cursor.isNull(indexes.size)) 0L else cursor.getLong(indexes.size)
    return TreeDocument(
        id = id,
        name = name,
        mimeType = mime,
        isDirectory = mime == DocumentsContract.Document.MIME_TYPE_DIR,
        size = size,
    )
}

/** SAF tree writer for folder export. Keeps a small doc-id cache so
 *  each created/queried child is addressed without re-listing the
 *  whole tree. */
internal class SafTreeWriter(
    private val resolver: ContentResolver,
    private val treeUri: Uri,
) : WorkspaceTreeWriter {

    private val rootId = DocumentsContract.getTreeDocumentId(treeUri)
    private val childIds = HashMap<List<String>, String>()
    private val childNames = HashMap<List<String>, MutableMap<String, String>>()

    private fun parentId(parentPath: List<String>): String {
        val cached = if (parentPath.isEmpty()) rootId else childIds[parentPath]
        if (cached != null) return cached
        val parent = parentId(parentPath.dropLast(1))
        val existing = findChild(parent, parentPath.dropLast(1), parentPath.last())
        return existing ?: error("tree parent missing: ${parentPath.joinToString("/")}")
    }

    private fun findChild(parentDocId: String, parentPath: List<String>, name: String): String? {
        val cached = childNames[parentPath]?.get(name)
        if (cached != null) return cached
        val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentDocId)
        val projection = arrayOf(
            DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            DocumentsContract.Document.COLUMN_DISPLAY_NAME,
        )
        val cache = childNames.getOrPut(parentPath) { HashMap() }
        resolver.query(childrenUri, projection, null, null, null)?.use { c ->
            val idIndex = c.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_DOCUMENT_ID)
            val nameIndex = c.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_DISPLAY_NAME)
            while (c.moveToNext()) {
                val id = c.getString(idIndex)
                val childName = c.getString(nameIndex)
                if (id != null && childName != null) {
                    cache[childName] = id
                    childIds[parentPath + childName] = id
                }
            }
        }
        return cache[name]
    }

    private fun createChildDoc(
        parentDocId: String,
        parentPath: List<String>,
        name: String,
        mimeType: String,
    ): String? {
        val parentDocUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, parentDocId)
        val created = runCatching {
            DocumentsContract.createDocument(resolver, parentDocUri, mimeType, name)
        }.getOrNull() ?: return null
        val id = DocumentsContract.getDocumentId(created)
        childIds[parentPath + name] = id
        childNames.getOrPut(parentPath) { HashMap() }[name] = id
        return id
    }

    override fun exists(parentPath: List<String>, name: String): Boolean {
        val parent = parentId(parentPath)
        return findChild(parent, parentPath, name) != null
    }

    override fun createDirectory(parentPath: List<String>, name: String): Boolean {
        val parent = parentId(parentPath)
        if (findChild(parent, parentPath, name) != null) return true
        return createChildDoc(parent, parentPath, name, DocumentsContract.Document.MIME_TYPE_DIR) != null
    }

    private fun ensureFileDoc(parentPath: List<String>, name: String, overwrite: Boolean): String? {
        val parent = parentId(parentPath)
        val existing = findChild(parent, parentPath, name)
        if (existing != null) return if (overwrite) existing else null
        return createChildDoc(parent, parentPath, name, "application/octet-stream")
    }

    override fun openFile(
        parentPath: List<String>,
        name: String,
        overwrite: Boolean,
    ): OutputStream? {
        val docId = ensureFileDoc(parentPath, name, overwrite) ?: return null
        val docUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, docId)
        return runCatching { resolver.openOutputStream(docUri, "wt") }.getOrNull()
    }
}
