@file:Suppress("LongParameterList", "NestedBlockDepth", "TooGenericExceptionCaught", "TooManyFunctions")

package dev.aragent.agent

import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
import java.nio.file.FileAlreadyExistsException
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardOpenOption
import java.util.zip.ZipEntry
import java.util.zip.ZipInputStream
import java.util.zip.ZipOutputStream

internal const val WORKSPACE_EDITOR_MAX_TEXT_BYTES = 512 * 1024
internal const val WORKSPACE_PREVIEW_MAX_BYTES = 32 * 1024
internal const val WORKSPACE_MAX_ZIP_ENTRIES = 4096
internal const val WORKSPACE_MAX_ZIP_TOTAL_BYTES = 256L * 1024 * 1024
internal const val WORKSPACE_MAX_STREAM_IMPORT_BYTES = 256L * 1024 * 1024

private const val WORKSPACE_READ_BUFFER_BYTES = 8192
private const val WORKSPACE_IO_BUFFER_BYTES = 64 * 1024
private const val WORKSPACE_MAX_LIST_ENTRIES = 5000
private const val WORKSPACE_UNIQUE_NAME_MAX_TRIES = 999
private const val WORKSPACE_MAX_ZIP_INPUT_BYTES = 512L * 1024 * 1024
private const val TREE_DIRECTORY_MIME = "vnd.android.document/directory"
private const val FALLBACK_IMPORT_NAME = "imported.bin"
private const val ZIP_EOCD_MIN_SIZE = 22
private const val ZIP_EOCD_MAX_COMMENT_SIZE = 65_535
private const val ZIP_EOCD_TOTAL_ENTRIES_OFFSET = 10
private const val ZIP_EOCD_CENTRAL_SIZE_OFFSET = 12
private const val ZIP_EOCD_CENTRAL_OFFSET_OFFSET = 16
private const val ZIP_EOCD_COMMENT_LEN_OFFSET = 20
private const val ZIP_CENTRAL_HEADER_SIZE = 46
private const val ZIP_CENTRAL_NAME_LEN_OFFSET = 28
private const val ZIP_CENTRAL_EXTRA_LEN_OFFSET = 30
private const val ZIP_CENTRAL_COMMENT_LEN_OFFSET = 32
private const val ZIP_CENTRAL_EXTERNAL_ATTRS_OFFSET = 38
private const val ZIP_CENTRAL_SIGNATURE = 0x02014b50
private const val ZIP_EOCD_SIGNATURE = 0x06054b50
private const val ZIP64_ENTRIES_SENTINEL = 0xFFFF
private const val ZIP64_WHOLE_VALUE_SENTINEL = 0xFFFFFFFFL
private const val UINT_VALUE_MASK = 0xFFFFFFFFL
private const val USHORT_VALUE_MASK = 0xFFFF
private const val UNIX_MODE_SHIFT = 16
private const val UNIX_FILE_TYPE_MASK = 0xF000
private const val UNIX_SYMLINK_FILE_TYPE = 0xA000

internal fun workspaceMutationsAllowed(running: Boolean, sessionBusy: Boolean): Boolean = !running && !sessionBusy

internal fun validateWorkspaceName(name: String): String? {
    val invalidCharacter = name.any { ch -> ch == '/' || ch == '\\' || ch == '\u0000' || ch < ' ' || ch == '\u007F' }
    val result = when {
        name.isBlank() -> "Name must not be blank"
        name == "." || name == ".." -> "Name must not be '.' or '..'"
        invalidCharacter -> "Name contains invalid characters"
        else -> null
    }
    return result
}

internal fun sanitizeImportedName(raw: String?): String? {
    val trimmed = raw?.trim().orEmpty()
    val invalidCharacter = trimmed.any { ch -> ch == '/' || ch == '\\' || ch == '\u0000' || ch < ' ' || ch == '\u007F' }
    val result = when {
        trimmed.isBlank() -> null
        trimmed == "." || trimmed == ".." -> null
        invalidCharacter -> null
        else -> trimmed
    }
    return result
}

internal fun uniqueChildName(dir: File, preferred: String): String {
    var candidate = preferred
    var index = 0
    while (childNameTaken(dir, candidate) && index <= WORKSPACE_UNIQUE_NAME_MAX_TRIES) {
        index++
        candidate = uniqueCandidateName(preferred, index)
    }
    return candidate
}

private fun childNameTaken(dir: File, name: String): Boolean {
    val child = File(dir, name)
    val taken = child.exists() || Files.isSymbolicLink(child.toPath())
    return taken
}

private fun uniqueCandidateName(preferred: String, index: Int): String {
    val dot = preferred.lastIndexOf('.')
    val candidate = if (dot > 0) {
        preferred.substring(0, dot) + " (" + index + ")" + preferred.substring(dot)
    } else {
        preferred + " (" + index + ")"
    }
    return candidate
}

internal data class WorkspaceEntry(
    val relativePath: String,
    val name: String,
    val isDirectory: Boolean,
    val size: Long,
    val lastModifiedMs: Long,
)

internal enum class WorkspaceSortMode { Name, Size, Modified }

/** Deterministic directory listing order: directories first, then the
 *  selected key (name ascending case-insensitive, or size/modified
 *  descending) with name ties broken deterministically. */
internal fun sortWorkspaceEntries(
    entries: List<WorkspaceEntry>,
    mode: WorkspaceSortMode,
): List<WorkspaceEntry> {
    val dirsFirst = compareBy<WorkspaceEntry> { if (it.isDirectory) 0 else 1 }
    val nameOrder = compareBy<WorkspaceEntry> { it.name.lowercase() }.thenBy { it.name }
    val secondary = when (mode) {
        WorkspaceSortMode.Name -> nameOrder
        WorkspaceSortMode.Size -> compareByDescending<WorkspaceEntry> { it.size }.then(nameOrder)
        WorkspaceSortMode.Modified -> compareByDescending<WorkspaceEntry> { it.lastModifiedMs }.then(nameOrder)
    }
    return entries.sortedWith(dirsFirst.then(secondary))
}

internal sealed interface WorkspaceReadResult {
    data class Text(val content: String, val size: Long) : WorkspaceReadResult

    data class TooLarge(val size: Long, val preview: String) : WorkspaceReadResult

    data class Binary(val size: Long, val preview: String) : WorkspaceReadResult

    data class Failure(val reason: String) : WorkspaceReadResult
}

internal class WorkspaceFiles(root: File) {
    private val rootFile: File = root

    fun ensureRoot(): Boolean {
        val canonicalRoot = rootFile.canonicalFile
        val ready = when {
            canonicalRoot.isDirectory -> true
            canonicalRoot.exists() -> false
            else -> canonicalRoot.mkdirs() && canonicalRoot.isDirectory
        }
        return ready
    }

    fun root(): File = rootFile.canonicalFile

    fun list(relativeDir: String = "", showHidden: Boolean = false): Result<List<WorkspaceEntry>> =
        listWorkspaceEntries(rootFile, relativeDir, showHidden)

    fun read(relativePath: String): WorkspaceReadResult = readWorkspaceFile(rootFile, relativePath)

    fun writeText(relativePath: String, content: String): Result<Unit> =
        writeWorkspaceText(rootFile, relativePath, content)

    fun createFile(relativePath: String): Result<Unit> = createWorkspaceFile(rootFile, relativePath)

    fun createDirectory(relativePath: String): Result<Unit> = createWorkspaceDirectory(rootFile, relativePath)

    fun rename(relativePath: String, newName: String): Result<String> =
        renameWorkspaceEntry(rootFile, relativePath, newName)

    fun delete(relativePath: String): Result<Unit> = deleteWorkspaceEntry(rootFile, relativePath)

    fun absoluteFile(relativePath: String): File? = resolveWorkspacePath(rootFile, relativePath, allowEmpty = true)

    fun containsSymlink(relativePath: String): Boolean = workspacePathContainsSymlink(rootFile, relativePath)
}

internal data class ZipImportOptions(
    val maxEntries: Int = WORKSPACE_MAX_ZIP_ENTRIES,
    val maxTotalBytes: Long = WORKSPACE_MAX_ZIP_TOTAL_BYTES,
    val skipHeavyDirs: Boolean = true,
    val heavyDirNames: Set<String> = setOf(".git", "node_modules", "target", "build"),
)

internal sealed interface ImportResult {
    data class Success(val files: Int, val dirs: Int, val bytes: Long, val skipped: Int) : ImportResult

    data class Failure(val reason: String) : ImportResult

    data object Cancelled : ImportResult
}

internal enum class ConflictPolicy { Overwrite, Skip, Rename }

internal object WorkspaceArchives {
    fun importZip(
        input: InputStream,
        tempDir: File,
        workspace: WorkspaceFiles,
        targetDir: String = "",
        options: ZipImportOptions = ZipImportOptions(),
        isCancelled: () -> Boolean = { false },
        onProgress: (bytes: Long, entries: Int) -> Unit = { _, _ -> },
    ): ImportResult = importZipImpl(input, tempDir, workspace, targetDir, options, isCancelled, onProgress)

    fun exportZip(
        workspace: WorkspaceFiles,
        sourceDir: String,
        output: OutputStream,
        isCancelled: () -> Boolean = { false },
        onProgress: (bytes: Long, files: Int) -> Unit = { _, _ -> },
    ): ImportResult = exportZipImpl(workspace, sourceDir, output, isCancelled, onProgress)

    fun exportZipFile(
        workspace: WorkspaceFiles,
        relativePath: String,
        output: OutputStream,
        isCancelled: () -> Boolean = { false },
        onProgress: (bytes: Long, files: Int) -> Unit = { _, _ -> },
    ): ImportResult = exportZipFileImpl(workspace, relativePath, output, isCancelled, onProgress)

    fun importStreamAsFile(
        input: InputStream,
        workspace: WorkspaceFiles,
        targetDir: String,
        displayName: String?,
        maxBytes: Long = WORKSPACE_MAX_STREAM_IMPORT_BYTES,
        isCancelled: () -> Boolean = { false },
        onProgress: (Long) -> Unit = {},
    ): ImportResult = importStreamImpl(input, workspace, targetDir, displayName, maxBytes, isCancelled, onProgress)

    fun exportFolderToTree(
        workspace: WorkspaceFiles,
        sourceDir: String,
        tree: WorkspaceTreeWriter,
        policy: ConflictPolicy = ConflictPolicy.Rename,
        isCancelled: () -> Boolean = { false },
        onProgress: (Long, Int) -> Unit = { _, _ -> },
    ): ImportResult = exportFolderToTreeImpl(workspace, sourceDir, tree, policy, isCancelled, onProgress)
}

internal interface WorkspaceTreeWriter {
    fun exists(parentPath: List<String>, name: String): Boolean

    fun createDirectory(parentPath: List<String>, name: String): Boolean

    fun openFile(parentPath: List<String>, name: String, overwrite: Boolean): OutputStream?
}

internal data class TreeDocument(
    val id: String,
    val name: String,
    val mimeType: String,
    val isDirectory: Boolean,
    val size: Long,
)

internal interface WorkspaceTreeReader {
    fun children(parentId: String): List<TreeDocument>

    fun openDocument(docId: String): InputStream?
}

internal object WorkspaceTreeImport {
    fun importTree(
        reader: WorkspaceTreeReader,
        rootId: String,
        workspace: WorkspaceFiles,
        targetDir: String = "",
        options: ZipImportOptions = ZipImportOptions(),
        isCancelled: () -> Boolean = { false },
        onProgress: (bytes: Long, entries: Int) -> Unit = { _, _ -> },
    ): ImportResult = importTreeImpl(reader, rootId, workspace, targetDir, options, isCancelled, onProgress)
}

private val WORKSPACE_CHILD_COMPARATOR: Comparator<File> =
    compareBy<File> { child -> if (child.isDirectory) 0 else 1 }
        .thenBy { child -> child.name.lowercase() }
        .thenBy { child -> child.name }

private fun hasDrivePrefix(path: String): Boolean {
    val drivePrefixed = path.length > 1 && path[1] == ':' && path[0].isLetter()
    return drivePrefixed
}

private fun workspaceSegmentsOf(relativePath: String): List<String>? {
    val segments = relativePath.split('/')
    val validSegments = segments.all { segment -> segment.isNotEmpty() && validateWorkspaceName(segment) == null }
    val result = when {
        relativePath.isEmpty() -> null
        hasDrivePrefix(relativePath) -> null
        relativePath.contains('\\') -> null
        relativePath.contains('\u0000') -> null
        !validSegments -> null
        else -> segments
    }
    return result
}

private fun rootPathPrefix(canonicalRoot: File): String {
    val separator = File.separator
    val prefix = if (canonicalRoot.path.endsWith(separator)) canonicalRoot.path else canonicalRoot.path + separator
    return prefix
}

private fun isUnderRoot(canonicalRoot: File, candidate: File): Boolean {
    val underRoot = candidate.path == canonicalRoot.path || candidate.path.startsWith(rootPathPrefix(canonicalRoot))
    return underRoot
}

private fun resolvedPathForSegments(canonicalRoot: File, segments: List<String>): File? {
    var current = canonicalRoot
    var blocked = false
    var index = 0
    while (index < segments.size && !blocked) {
        current = File(current, segments[index])
        blocked = Files.isSymbolicLink(current.toPath())
        index++
    }
    val escapesExisting = current.exists() && !isUnderRoot(canonicalRoot, current.canonicalFile)
    val resolved = if (blocked || escapesExisting) null else current
    return resolved
}

private fun resolveWorkspacePath(rootFile: File, relativePath: String, allowEmpty: Boolean): File? {
    val canonicalRoot = rootFile.canonicalFile
    val segments = if (relativePath.isEmpty() && allowEmpty) emptyList() else workspaceSegmentsOf(relativePath)
    val resolved = if (segments == null) null else resolvedPathForSegments(canonicalRoot, segments)
    return resolved
}

private fun ensureCanonicalRoot(canonicalRoot: File): Boolean {
    val ready = when {
        canonicalRoot.isDirectory -> true
        canonicalRoot.exists() -> false
        else -> canonicalRoot.mkdirs() && canonicalRoot.isDirectory
    }
    return ready
}

private fun ensureOneDirectory(directory: File): Boolean {
    val symlink = Files.isSymbolicLink(directory.toPath())
    val existingDirectory = directory.isDirectory
    val created = !symlink && !existingDirectory && directory.mkdir()
    val ready = !symlink && (existingDirectory || created) && directory.isDirectory
    return ready
}

private fun createDirectoryChain(canonicalRoot: File, relative: Path): Boolean {
    var current = canonicalRoot
    var ready = ensureCanonicalRoot(canonicalRoot)
    var index = 0
    while (ready && index < relative.nameCount) {
        current = File(current, relative.getName(index).toString())
        ready = ensureOneDirectory(current)
        index++
    }
    return ready
}

private fun ensureDirectoryChain(canonicalRoot: File, directory: File): Boolean {
    val relative = runCatching { canonicalRoot.toPath().relativize(directory.toPath()) }.getOrNull()
    val ready = if (relative == null) false else createDirectoryChain(canonicalRoot, relative)
    return ready
}

private fun ensureWorkspaceDirectory(workspace: WorkspaceFiles, relativeDir: String): Boolean {
    val directory = workspace.absoluteFile(relativeDir)
    val ready = directory != null && ensureDirectoryChain(workspace.root(), directory)
    return ready
}

private fun joinRelativePath(base: String, name: String): String {
    val joined = if (base.isEmpty()) name else base + "/" + name
    return joined
}

private fun normalizedTargetDir(rawDir: String): String {
    var value = rawDir
    while (value.length > 1 && value.endsWith("/")) {
        value = value.dropLast(1)
    }
    while (value.startsWith("./")) {
        value = value.drop(2)
    }
    val normalized = if (value == ".") "" else value
    return normalized
}

private fun isVisibleWorkspaceChild(child: File, showHidden: Boolean): Boolean {
    val visible = showHidden || !child.name.startsWith(".")
    return visible
}

private fun visibleSortedChildren(directory: File, showHidden: Boolean): List<File> {
    val children = directory.listFiles()?.toList().orEmpty()
    val visible = children.filter { child ->
        !Files.isSymbolicLink(child.toPath()) && isVisibleWorkspaceChild(child, showHidden)
    }
    return visible.sortedWith(WORKSPACE_CHILD_COMPARATOR)
}

private fun buildWorkspaceEntries(directory: File, relativeDir: String, showHidden: Boolean): List<WorkspaceEntry> {
    val children = visibleSortedChildren(directory, showHidden).take(WORKSPACE_MAX_LIST_ENTRIES)
    return children.map { child ->
        WorkspaceEntry(
            relativePath = joinRelativePath(relativeDir, child.name),
            name = child.name,
            isDirectory = child.isDirectory,
            size = if (child.isDirectory) 0L else child.length(),
            lastModifiedMs = child.lastModified(),
        )
    }
}

private fun listWorkspaceEntries(
    rootFile: File,
    relativeDir: String,
    showHidden: Boolean,
): Result<List<WorkspaceEntry>> {
    val canonicalRoot = rootFile.canonicalFile
    val directory = resolveWorkspacePath(rootFile, relativeDir, allowEmpty = true)
    val rootReady = ensureCanonicalRoot(canonicalRoot)
    val result: Result<List<WorkspaceEntry>> = when {
        !rootReady -> Result.failure(IllegalArgumentException("workspace root is not a directory"))
        directory == null -> Result.failure(IllegalArgumentException("invalid workspace path: $relativeDir"))
        !directory.isDirectory -> Result.failure(IllegalArgumentException("not a directory: $relativeDir"))
        else -> Result.success(buildWorkspaceEntries(directory, relativeDir, showHidden))
    }
    return result
}

private fun lenientPreview(bytes: ByteArray, maxBytes: Int): String {
    val previewLength = minOf(bytes.size, maxBytes)
    return String(bytes, 0, previewLength, StandardCharsets.UTF_8)
}

private fun containsBinaryControl(text: String): Boolean {
    val binary = text.any { ch -> ch == '\u007F' || (ch < ' ' && ch != '\t' && ch != '\n' && ch != '\r') }
    return binary
}

private fun decodeStrictUtf8(bytes: ByteArray): String? {
    val decoder = StandardCharsets.UTF_8.newDecoder()
        .onMalformedInput(CodingErrorAction.REPORT)
        .onUnmappableCharacter(CodingErrorAction.REPORT)
    return runCatching { decoder.decode(ByteBuffer.wrap(bytes)).toString() }.getOrNull()
}

private fun decodeWorkspaceText(bytes: ByteArray, size: Long): WorkspaceReadResult {
    val text = decodeStrictUtf8(bytes)
    return when {
        text == null || containsBinaryControl(text) ->
            WorkspaceReadResult.Binary(size, lenientPreview(bytes, WORKSPACE_PREVIEW_MAX_BYTES))
        else -> WorkspaceReadResult.Text(text, size)
    }
}

private fun classifyWorkspaceBytes(file: File, bytes: ByteArray): WorkspaceReadResult {
    val collectedSize = bytes.size.toLong()
    val size = if (bytes.size > WORKSPACE_EDITOR_MAX_TEXT_BYTES) maxOf(file.length(), collectedSize) else collectedSize
    val result = when {
        size > WORKSPACE_EDITOR_MAX_TEXT_BYTES -> {
            WorkspaceReadResult.TooLarge(size, lenientPreview(bytes, WORKSPACE_PREVIEW_MAX_BYTES))
        }
        bytes.any { byte -> byte == 0.toByte() } -> {
            WorkspaceReadResult.Binary(size, lenientPreview(bytes, WORKSPACE_PREVIEW_MAX_BYTES))
        }
        else -> decodeWorkspaceText(bytes, size)
    }
    return result
}

private fun readBoundedWorkspaceFile(file: File): WorkspaceReadResult {
    val limit = WORKSPACE_EDITOR_MAX_TEXT_BYTES + 1
    val buffer = ByteArray(WORKSPACE_READ_BUFFER_BYTES)
    val collected = ByteArrayOutputStream()
    var exhausted = false
    FileInputStream(file).use { input ->
        while (collected.size() < limit && !exhausted) {
            val read = input.read(buffer)
            if (read == -1) {
                exhausted = true
            } else if (read > 0) {
                val allowed = limit - collected.size()
                collected.write(buffer, 0, minOf(read, allowed))
            }
        }
    }
    return classifyWorkspaceBytes(file, collected.toByteArray())
}

private fun readWorkspaceFile(rootFile: File, relativePath: String): WorkspaceReadResult {
    val target = resolveWorkspacePath(rootFile, relativePath, allowEmpty = false)
    val result = when {
        target == null -> WorkspaceReadResult.Failure("invalid workspace path: $relativePath")
        !target.exists() -> WorkspaceReadResult.Failure("file not found: $relativePath")
        target.isDirectory -> WorkspaceReadResult.Failure("path is a directory: $relativePath")
        !target.isFile -> WorkspaceReadResult.Failure("not a regular file: $relativePath")
        else -> readRegularWorkspaceFile(target)
    }
    return result
}

private fun readRegularWorkspaceFile(file: File): WorkspaceReadResult {
    var result: WorkspaceReadResult
    try {
        result = readBoundedWorkspaceFile(file)
    } catch (error: IOException) {
        result = WorkspaceReadResult.Failure(error.message ?: "cannot read file")
    }
    return result
}

private fun writeWorkspaceTempFile(target: File, bytes: ByteArray, parent: File): Result<Unit> {
    var result: Result<Unit>
    var tempFile: File? = null
    try {
        val created = File.createTempFile(".workspace-", ".tmp", parent)
        tempFile = created
        FileOutputStream(created).use { out -> out.write(bytes) }
        val blockedBySymlink = Files.isSymbolicLink(target.toPath())
        val renamed = !blockedBySymlink && created.renameTo(target)
        result = if (renamed) {
            Result.success(Unit)
        } else {
            Result.failure(IOException("cannot move temporary file into place"))
        }
        if (result.isFailure) {
            created.delete()
        }
    } catch (error: IOException) {
        tempFile?.delete()
        result = Result.failure(error)
    }
    return result
}

private fun writeWorkspaceTextAtomically(target: File, bytes: ByteArray, canonicalRoot: File): Result<Unit> {
    val parent = target.parentFile
    val result: Result<Unit> = if (parent == null) {
        Result.failure(IOException("target has no parent directory"))
    } else if (!ensureDirectoryChain(canonicalRoot, parent)) {
        Result.failure(IOException("cannot create parent directory"))
    } else {
        writeWorkspaceTempFile(target, bytes, parent)
    }
    return result
}

private fun writeWorkspaceText(rootFile: File, relativePath: String, content: String): Result<Unit> {
    val bytes = content.toByteArray(StandardCharsets.UTF_8)
    val target = resolveWorkspacePath(rootFile, relativePath, allowEmpty = false)
    val result: Result<Unit> = when {
        bytes.size > WORKSPACE_EDITOR_MAX_TEXT_BYTES -> {
            Result.failure(IllegalArgumentException("text exceeds editor limit"))
        }
        target == null -> Result.failure(IllegalArgumentException("invalid workspace path: $relativePath"))
        target.isDirectory -> Result.failure(IllegalArgumentException("path is a directory: $relativePath"))
        target.exists() && !target.isFile ->
            Result.failure(IllegalArgumentException("not a regular file: $relativePath"))
        else -> writeWorkspaceTextAtomically(target, bytes, rootFile.canonicalFile)
    }
    return result
}

private fun createNewWorkspaceFile(target: File, canonicalRoot: File): Result<Unit> {
    val parent = target.parentFile
    val result: Result<Unit> = if (parent == null) {
        Result.failure(IOException("target has no parent directory"))
    } else if (!ensureDirectoryChain(canonicalRoot, parent)) {
        Result.failure(IOException("cannot create parent directory"))
    } else {
        try {
            Files.newOutputStream(target.toPath(), StandardOpenOption.CREATE_NEW, StandardOpenOption.WRITE).use { }
            Result.success(Unit)
        } catch (error: FileAlreadyExistsException) {
            Result.failure(IOException("already exists: ${target.name}", error))
        } catch (error: IOException) {
            Result.failure(error)
        }
    }
    return result
}

private fun createWorkspaceFile(rootFile: File, relativePath: String): Result<Unit> {
    val target = resolveWorkspacePath(rootFile, relativePath, allowEmpty = false)
    val alreadyExists = target != null && (target.exists() || Files.isSymbolicLink(target.toPath()))
    val result: Result<Unit> = when {
        target == null -> Result.failure(IllegalArgumentException("invalid workspace path: $relativePath"))
        alreadyExists -> Result.failure(IllegalArgumentException("already exists: $relativePath"))
        else -> createNewWorkspaceFile(target, rootFile.canonicalFile)
    }
    return result
}

private fun createWorkspaceDirectory(rootFile: File, relativePath: String): Result<Unit> {
    val target = resolveWorkspacePath(rootFile, relativePath, allowEmpty = false)
    val existingDirectory = target?.isDirectory == true
    val existingOther = target != null && !existingDirectory &&
        (target.exists() || Files.isSymbolicLink(target.toPath()))
    val result: Result<Unit> = when {
        target == null -> Result.failure(IllegalArgumentException("invalid workspace path: $relativePath"))
        existingDirectory -> Result.success(Unit)
        existingOther -> Result.failure(IllegalArgumentException("already exists: $relativePath"))
        else -> if (ensureDirectoryChain(rootFile.canonicalFile, target)) {
            Result.success(Unit)
        } else {
            Result.failure(IOException("cannot create directory: $relativePath"))
        }
    }
    return result
}

private fun renameWorkspaceEntry(rootFile: File, relativePath: String, newName: String): Result<String> {
    val nameError = validateWorkspaceName(newName)
    val source = resolveWorkspacePath(rootFile, relativePath, allowEmpty = false)
    val parent = source?.parentFile
    val target = if (source == null || nameError != null || parent == null) null else File(parent, newName)
    val parentRelative = workspaceSegmentsOf(relativePath)?.dropLast(1)?.joinToString("/").orEmpty()
    val newRelative = joinRelativePath(parentRelative, newName)
    val targetExists = target != null && (target.exists() || Files.isSymbolicLink(target.toPath()))
    val result: Result<String> = when {
        nameError != null -> Result.failure(IllegalArgumentException(nameError))
        source == null -> Result.failure(IllegalArgumentException("invalid workspace path: $relativePath"))
        target == null -> Result.failure(IllegalArgumentException("invalid workspace path: $relativePath"))
        !source.exists() -> Result.failure(IllegalArgumentException("file not found: $relativePath"))
        targetExists -> Result.failure(IllegalArgumentException("already exists: $newRelative"))
        source.renameTo(target) -> Result.success(newRelative)
        else -> Result.failure(IOException("cannot rename: $relativePath"))
    }
    return result
}

private fun deleteRecursivelyWithoutFollowingLinks(file: File): Boolean {
    var deleted: Boolean
    val symlink = Files.isSymbolicLink(file.toPath())
    if (symlink) {
        deleted = file.delete()
    } else if (file.isDirectory) {
        val children = file.listFiles()?.toList().orEmpty()
        var allDeleted = true
        for (child in children) {
            val childDeleted = deleteRecursivelyWithoutFollowingLinks(child)
            allDeleted = childDeleted && allDeleted
        }
        deleted = allDeleted && file.delete()
    } else {
        deleted = file.delete()
    }
    return deleted
}

private fun deleteWorkspaceEntry(rootFile: File, relativePath: String): Result<Unit> {
    val target = resolveWorkspacePath(rootFile, relativePath, allowEmpty = false)
    val missing = target != null && !target.exists() && !Files.isSymbolicLink(target.toPath())
    val result: Result<Unit> = when {
        target == null -> Result.failure(IllegalArgumentException("invalid workspace path: $relativePath"))
        missing -> Result.failure(IllegalArgumentException("file not found: $relativePath"))
        deleteRecursivelyWithoutFollowingLinks(target) -> Result.success(Unit)
        else -> Result.failure(IOException("cannot delete: $relativePath"))
    }
    return result
}

private fun anySymlinkComponent(canonicalRoot: File, segments: List<String>): Boolean {
    var current = canonicalRoot
    var found = false
    var index = 0
    while (index < segments.size && !found) {
        current = File(current, segments[index])
        found = Files.isSymbolicLink(current.toPath())
        index++
    }
    return found
}

private fun workspacePathContainsSymlink(rootFile: File, relativePath: String): Boolean {
    val segments = workspaceSegmentsOf(relativePath)
    val result = when {
        relativePath.isEmpty() -> Files.isSymbolicLink(rootFile.toPath())
        segments == null -> true
        else -> anySymlinkComponent(rootFile.canonicalFile, segments)
    }
    return result
}

private data class WalkEntry(val relativePath: String, val file: File, val isDirectory: Boolean)

private fun isCollectableChild(child: File): Boolean {
    val notSymlink = !Files.isSymbolicLink(child.toPath())
    val regular = child.isDirectory || child.isFile
    val collectable = notSymlink && regular
    return collectable
}

private fun collectWalkInto(directory: File, prefix: String, out: MutableList<WalkEntry>) {
    val children = visibleSortedChildren(directory, showHidden = true).filter { child -> isCollectableChild(child) }
    for (child in children) {
        val relative = joinRelativePath(prefix, child.name)
        out.add(WalkEntry(relative, child, child.isDirectory))
        if (child.isDirectory) {
            collectWalkInto(child, relative, out)
        }
    }
}

private fun collectWalkEntries(sourceDirectory: File): List<WalkEntry> {
    val collected = mutableListOf<WalkEntry>()
    collectWalkInto(sourceDirectory, "", collected)
    return collected
}

private fun stripLeadingDotSlash(value: String): String {
    var path = value
    while (path.startsWith("./")) {
        path = path.drop(2)
    }
    return path
}

private fun hasInvalidZipSegment(rawSegments: List<String>): Boolean =
    rawSegments.any { segment ->
        segment == ".." || (segment.isNotEmpty() && segment != "." && validateWorkspaceName(segment) != null)
    }

private fun normalizedZipEntryName(rawName: String): String? {
    val rawSegments = stripLeadingDotSlash(rawName.removeSuffix("/")).split('/')
    val segments = rawSegments.filter { segment -> segment.isNotEmpty() && segment != "." }
    val forbidden = rawName.isEmpty() ||
        rawName.startsWith("/") ||
        hasDrivePrefix(rawName) ||
        rawName.contains('\\') ||
        rawName.contains('\u0000') ||
        hasInvalidZipSegment(rawSegments)
    return if (forbidden || segments.isEmpty()) null else segments.joinToString("/")
}

private fun isHeavyZipEntry(normalizedName: String, options: ZipImportOptions): Boolean {
    val heavy = options.skipHeavyDirs && normalizedName.split('/').any { segment -> segment in options.heavyDirNames }
    return heavy
}

private fun readUnsignedShort(buffer: ByteBuffer, offset: Int): Int {
    val value = buffer.getShort(offset).toInt() and USHORT_VALUE_MASK
    return value
}

private fun readUnsignedInt(buffer: ByteBuffer, offset: Int): Long {
    val value = buffer.getInt(offset).toLong() and UINT_VALUE_MASK
    return value
}

private fun findEndOfCentralDirectory(buffer: ByteBuffer, bytesSize: Int): Int {
    var found = -1
    var offset = bytesSize - ZIP_EOCD_MIN_SIZE
    while (found < 0 && offset >= 0) {
        val signatureMatches = buffer.getInt(offset) == ZIP_EOCD_SIGNATURE
        val commentLength = if (signatureMatches) {
            readUnsignedShort(buffer, offset + ZIP_EOCD_COMMENT_LEN_OFFSET)
        } else {
            0
        }
        val endMatches = offset + ZIP_EOCD_MIN_SIZE + commentLength == bytesSize
        if (signatureMatches && endMatches) {
            found = offset
        } else {
            offset--
        }
    }
    return found
}

private fun collectSymlinkNames(zipFile: File, totalEntries: Int, centralOffset: Long): Set<String> {
    val names = mutableSetOf<String>()
    var valid = true
    var remaining = totalEntries
    RandomAccessFile(zipFile, "r").use { random ->
        random.seek(centralOffset)
        while (valid && remaining > 0) {
            val header = ByteArray(ZIP_CENTRAL_HEADER_SIZE)
            random.readFully(header)
            val headerBuffer = ByteBuffer.wrap(header).order(ByteOrder.LITTLE_ENDIAN)
            if (headerBuffer.getInt(0) != ZIP_CENTRAL_SIGNATURE) {
                valid = false
            } else {
                val nameLength = readUnsignedShort(headerBuffer, ZIP_CENTRAL_NAME_LEN_OFFSET)
                val extraLength = readUnsignedShort(headerBuffer, ZIP_CENTRAL_EXTRA_LEN_OFFSET)
                val commentLength = readUnsignedShort(headerBuffer, ZIP_CENTRAL_COMMENT_LEN_OFFSET)
                val nameBytes = ByteArray(nameLength)
                random.readFully(nameBytes)
                val skipBytes = extraLength + commentLength
                if (skipBytes > 0) {
                    random.seek(random.filePointer + skipBytes.toLong())
                }
                val externalAttrs = headerBuffer.getInt(ZIP_CENTRAL_EXTERNAL_ATTRS_OFFSET)
                val unixMode = (externalAttrs ushr UNIX_MODE_SHIFT) and USHORT_VALUE_MASK
                val symlink = (unixMode and UNIX_FILE_TYPE_MASK) == UNIX_SYMLINK_FILE_TYPE
                if (symlink) {
                    names.add(String(nameBytes, StandardCharsets.UTF_8))
                }
                remaining--
            }
        }
    }
    return names
}

private fun readSymlinkNamesFromCentralDirectory(
    zipFile: File,
    buffer: ByteBuffer,
    eocdOffset: Int,
): Set<String>? {
    val totalEntries = readUnsignedShort(buffer, eocdOffset + ZIP_EOCD_TOTAL_ENTRIES_OFFSET)
    val centralSize = readUnsignedInt(buffer, eocdOffset + ZIP_EOCD_CENTRAL_SIZE_OFFSET)
    val centralOffset = readUnsignedInt(buffer, eocdOffset + ZIP_EOCD_CENTRAL_OFFSET_OFFSET)
    val unsupportedZip64 = totalEntries == ZIP64_ENTRIES_SENTINEL ||
        centralSize == ZIP64_WHOLE_VALUE_SENTINEL ||
        centralOffset == ZIP64_WHOLE_VALUE_SENTINEL
    val names = if (unsupportedZip64) null else collectSymlinkNames(zipFile, totalEntries, centralOffset)
    return names
}

private fun parseSymlinkZipEntryNames(zipFile: File): Set<String>? {
    val length = zipFile.length()
    var names: Set<String>? = null
    if (length >= ZIP_EOCD_MIN_SIZE) {
        val searchSize = minOf(length, (ZIP_EOCD_MAX_COMMENT_SIZE + ZIP_EOCD_MIN_SIZE).toLong())
        val bytes = ByteArray(searchSize.toInt())
        RandomAccessFile(zipFile, "r").use { random ->
            random.seek(length - searchSize)
            random.readFully(bytes)
        }
        val buffer = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
        val eocdOffset = findEndOfCentralDirectory(buffer, bytes.size)
        if (eocdOffset >= 0) {
            names = readSymlinkNamesFromCentralDirectory(zipFile, buffer, eocdOffset)
        }
    }
    return names
}

private fun symlinkZipEntryNames(zipFile: File): Set<String>? = parseSymlinkZipEntryNames(zipFile)

private data class ZipTempCopyOutcome(val file: File?, val failure: ImportResult?)

private data class ZipTempCreateOutcome(val file: File?, val failure: ImportResult?)

private fun createZipTempFile(tempDir: File): ZipTempCreateOutcome {
    var tempFile: File? = null
    var failure: ImportResult? = null
    try {
        if (tempDir.exists() && !tempDir.isDirectory) {
            failure = ImportResult.Failure("temp dir is not a directory")
        } else {
            if (!tempDir.exists()) {
                tempDir.mkdirs()
            }
            if (!tempDir.isDirectory) {
                failure = ImportResult.Failure("cannot create temp dir")
            } else {
                tempFile = File.createTempFile("workspace-import-", ".zip", tempDir)
            }
        }
    } catch (error: IOException) {
        failure = ImportResult.Failure(error.message ?: "cannot create temp zip file")
    }
    return ZipTempCreateOutcome(tempFile, failure)
}

private fun copyZipInputToFile(input: InputStream, createdFile: File, isCancelled: () -> Boolean): ImportResult? {
    var failure: ImportResult? = null
    var totalBytes = 0L
    try {
        FileOutputStream(createdFile).use { out ->
            val buffer = ByteArray(WORKSPACE_IO_BUFFER_BYTES)
            var exhausted = false
            while (failure == null && !exhausted) {
                if (isCancelled()) {
                    failure = ImportResult.Cancelled
                } else {
                    val read = input.read(buffer)
                    if (read == -1) {
                        exhausted = true
                    } else if (read > 0) {
                        totalBytes += read.toLong()
                        if (totalBytes > WORKSPACE_MAX_ZIP_INPUT_BYTES) {
                            failure = ImportResult.Failure("zip input limit exceeded")
                        } else {
                            out.write(buffer, 0, read)
                        }
                    }
                }
            }
        }
    } catch (error: IOException) {
        if (failure == null) {
            failure = ImportResult.Failure(error.message ?: "cannot read zip input")
        }
    }
    return failure
}

private fun copyZipInputToTemp(
    input: InputStream,
    tempDir: File,
    isCancelled: () -> Boolean,
): ZipTempCopyOutcome {
    val createOutcome = createZipTempFile(tempDir)
    val createdFile = createOutcome.file
    val failure = if (createOutcome.failure == null && createdFile != null) {
        copyZipInputToFile(input, createdFile, isCancelled)
    } else {
        createOutcome.failure
    }
    return ZipTempCopyOutcome(createdFile, failure)
}

private class ZipImportState {
    var files: Int = 0
    var dirs: Int = 0
    var bytes: Long = 0L
    var skipped: Int = 0
    var entries: Int = 0
}

private data class ZipImportContext(
    val workspace: WorkspaceFiles,
    val targetDir: String,
    val options: ZipImportOptions,
    val isCancelled: () -> Boolean,
    val onProgress: (Long, Int) -> Unit,
    val symlinkNames: Set<String>,
    val state: ZipImportState,
)

private fun copyZipEntryStream(input: ZipInputStream, out: OutputStream, context: ZipImportContext): ImportResult? {
    val state = context.state
    var terminal: ImportResult? = null
    var exhausted = false
    val buffer = ByteArray(WORKSPACE_IO_BUFFER_BYTES)
    while (terminal == null && !exhausted) {
        if (context.isCancelled()) {
            terminal = ImportResult.Cancelled
        } else {
            val read = input.read(buffer)
            if (read == -1) {
                exhausted = true
            } else if (read > 0) {
                if (state.bytes + read > context.options.maxTotalBytes) {
                    terminal = ImportResult.Failure("zip total bytes limit exceeded")
                } else {
                    out.write(buffer, 0, read)
                    state.bytes += read.toLong()
                    context.onProgress(state.bytes, state.entries)
                }
            }
        }
    }
    if (terminal == null) {
        state.files++
        context.onProgress(state.bytes, state.entries)
    }
    return terminal
}

private fun streamZipEntryData(
    input: ZipInputStream,
    context: ZipImportContext,
    destination: File,
): ImportResult? {
    val parent = destination.parentFile
    var terminal: ImportResult? = if (parent == null) {
        ImportResult.Failure("zip entry has no parent directory")
    } else if (!ensureDirectoryChain(context.workspace.root(), parent)) {
        ImportResult.Failure("cannot create zip entry directory")
    } else {
        null
    }
    if (terminal == null) {
        try {
            Files.newOutputStream(
                destination.toPath(),
                StandardOpenOption.CREATE_NEW,
                StandardOpenOption.WRITE,
            ).use { out ->
                terminal = copyZipEntryStream(input, out, context)
            }
        } catch (error: IOException) {
            terminal = ImportResult.Failure(error.message ?: "cannot write zip entry")
        }
    }
    if (terminal != null) {
        destination.delete()
    }
    return terminal
}

private fun copyZipEntryData(
    input: ZipInputStream,
    entry: ZipEntry,
    context: ZipImportContext,
    targetRelative: String,
): ImportResult? {
    val destination = context.workspace.absoluteFile(targetRelative)
    val state = context.state
    val alreadyExists = destination != null &&
        (destination.exists() || Files.isSymbolicLink(destination.toPath()))
    val overLimit = entry.size >= 0 && state.bytes + entry.size > context.options.maxTotalBytes
    val terminal = when {
        destination == null -> ImportResult.Failure("zip entry escapes workspace: $targetRelative")
        alreadyExists -> ImportResult.Failure("already exists: $targetRelative")
        overLimit -> ImportResult.Failure("zip total bytes limit exceeded")
        else -> streamZipEntryData(input, context, destination)
    }
    return terminal
}

private fun createZipDirectoryEntry(context: ZipImportContext, targetRelative: String): ImportResult? {
    val destination = context.workspace.absoluteFile(targetRelative)
    val blockedByFile = destination != null && destination.exists() && !destination.isDirectory
    val terminal: ImportResult? = when {
        destination == null -> ImportResult.Failure("zip entry escapes workspace: $targetRelative")
        blockedByFile -> ImportResult.Failure("already exists: $targetRelative")
        destination.isDirectory -> {
            context.state.dirs++
            null
        }
        ensureDirectoryChain(context.workspace.root(), destination) -> {
            context.state.dirs++
            null
        }
        else -> ImportResult.Failure("cannot create directory: $targetRelative")
    }
    return terminal
}

private fun writeZipEntry(
    input: ZipInputStream,
    entry: ZipEntry,
    context: ZipImportContext,
    normalizedName: String,
): ImportResult? {
    val targetRelative = joinRelativePath(context.targetDir, normalizedName)
    val terminal = if (entry.isDirectory) {
        createZipDirectoryEntry(context, targetRelative)
    } else {
        copyZipEntryData(input, entry, context, targetRelative)
    }
    return terminal
}

private fun processValidatedZipEntry(
    input: ZipInputStream,
    entry: ZipEntry,
    context: ZipImportContext,
): ImportResult? {
    val normalizedName = normalizedZipEntryName(entry.name)
    val terminal = when {
        normalizedName == null -> ImportResult.Failure("invalid zip entry: ${entry.name}")
        isHeavyZipEntry(normalizedName, context.options) -> {
            context.state.skipped++
            null
        }
        else -> writeZipEntry(input, entry, context, normalizedName)
    }
    return terminal
}

private fun processZipEntry(input: ZipInputStream, entry: ZipEntry, context: ZipImportContext): ImportResult? {
    context.state.entries++
    val terminal = when {
        context.isCancelled() -> ImportResult.Cancelled
        context.state.entries > context.options.maxEntries -> ImportResult.Failure("zip entries limit exceeded")
        entry.name in context.symlinkNames -> {
            context.state.skipped++
            null
        }
        else -> processValidatedZipEntry(input, entry, context)
    }
    return terminal
}

private fun importZipEntries(zipFile: File, context: ZipImportContext): ImportResult {
    var terminal: ImportResult? = null
    ZipInputStream(FileInputStream(zipFile)).use { input ->
        var entry = input.nextEntry
        while (entry != null && terminal == null) {
            terminal = processZipEntry(input, entry, context)
            if (terminal == null) {
                entry = input.nextEntry
            }
        }
    }
    val state = context.state
    val result = terminal ?: ImportResult.Success(state.files, state.dirs, state.bytes, state.skipped)
    return result
}

private fun importZipFromTemp(
    tempFile: File,
    workspace: WorkspaceFiles,
    targetDir: String,
    options: ZipImportOptions,
    isCancelled: () -> Boolean,
    onProgress: (Long, Int) -> Unit,
): ImportResult {
    var result: ImportResult
    try {
        val symlinkNames = symlinkZipEntryNames(tempFile)
        if (symlinkNames == null) {
            result = ImportResult.Failure("not a supported zip archive")
        } else {
            val context = ZipImportContext(
                workspace,
                targetDir,
                options,
                isCancelled,
                onProgress,
                symlinkNames,
                ZipImportState(),
            )
            result = importZipEntries(tempFile, context)
        }
    } catch (error: IOException) {
        result = ImportResult.Failure(error.message ?: "cannot import zip")
    } finally {
        tempFile.delete()
    }
    return result
}

private fun importZipImpl(
    input: InputStream,
    tempDir: File,
    workspace: WorkspaceFiles,
    targetDir: String,
    options: ZipImportOptions,
    isCancelled: () -> Boolean,
    onProgress: (Long, Int) -> Unit,
): ImportResult {
    val normalizedTarget = normalizedTargetDir(targetDir)
    val ready = workspace.ensureRoot() && ensureWorkspaceDirectory(workspace, normalizedTarget)
    var result: ImportResult
    if (!ready) {
        result = ImportResult.Failure("invalid zip target directory: $targetDir")
    } else {
        val copyOutcome = copyZipInputToTemp(input, tempDir, isCancelled)
        val copyFailure = copyOutcome.failure
        val tempFile = copyOutcome.file
        result = when {
            copyFailure != null -> {
                tempFile?.delete()
                copyFailure
            }
            tempFile == null -> ImportResult.Failure("cannot create temp zip file")
            else -> importZipFromTemp(tempFile, workspace, normalizedTarget, options, isCancelled, onProgress)
        }
    }
    return result
}

private class ExportZipState {
    var files: Int = 0
    var dirs: Int = 0
    var bytes: Long = 0L
}

private fun setZipEntryTime(zipEntry: ZipEntry, source: File) {
    val modified = source.lastModified()
    if (modified > 0) {
        zipEntry.time = modified
    }
}

private fun addZipDirectoryEntry(zipOutput: ZipOutputStream, entry: WalkEntry) {
    val zipEntry = ZipEntry(entry.relativePath + "/")
    setZipEntryTime(zipEntry, entry.file)
    zipOutput.putNextEntry(zipEntry)
    zipOutput.closeEntry()
}

private fun copyFileToZipEntry(
    zipOutput: ZipOutputStream,
    entry: WalkEntry,
    state: ExportZipState,
    isCancelled: () -> Boolean,
    onProgress: (Long, Int) -> Unit,
): ImportResult? {
    val zipEntry = ZipEntry(entry.relativePath)
    setZipEntryTime(zipEntry, entry.file)
    zipOutput.putNextEntry(zipEntry)
    var terminal: ImportResult? = null
    var exhausted = false
    val buffer = ByteArray(WORKSPACE_IO_BUFFER_BYTES)
    FileInputStream(entry.file).use { input ->
        while (terminal == null && !exhausted) {
            if (isCancelled()) {
                terminal = ImportResult.Cancelled
            } else {
                val read = input.read(buffer)
                if (read == -1) {
                    exhausted = true
                } else if (read > 0) {
                    zipOutput.write(buffer, 0, read)
                    state.bytes += read.toLong()
                    onProgress(state.bytes, state.files)
                }
            }
        }
    }
    zipOutput.closeEntry()
    if (terminal == null) {
        state.files++
        onProgress(state.bytes, state.files)
    }
    return terminal
}

private fun exportZipEntry(
    zipOutput: ZipOutputStream,
    entry: WalkEntry,
    state: ExportZipState,
    isCancelled: () -> Boolean,
    onProgress: (Long, Int) -> Unit,
): ImportResult? {
    val terminal = when {
        isCancelled() -> ImportResult.Cancelled
        entry.isDirectory -> {
            addZipDirectoryEntry(zipOutput, entry)
            state.dirs++
            null
        }
        else -> copyFileToZipEntry(zipOutput, entry, state, isCancelled, onProgress)
    }
    return terminal
}

private fun writeExportZipEntries(
    sourceDirectory: File,
    output: OutputStream,
    isCancelled: () -> Boolean,
    onProgress: (Long, Int) -> Unit,
): ImportResult {
    val entries = collectWalkEntries(sourceDirectory)
    val state = ExportZipState()
    var terminal: ImportResult? = null
    try {
        val zipOutput = ZipOutputStream(output)
        var index = 0
        while (index < entries.size && terminal == null) {
            terminal = exportZipEntry(zipOutput, entries[index], state, isCancelled, onProgress)
            index++
        }
        if (terminal == null) {
            zipOutput.finish()
            terminal = ImportResult.Success(state.files, state.dirs, state.bytes, 0)
        }
    } catch (error: IOException) {
        terminal = ImportResult.Failure(error.message ?: "cannot export zip")
    }
    val result = terminal ?: ImportResult.Failure("cannot export zip")
    return result
}

private fun exportZipImpl(
    workspace: WorkspaceFiles,
    sourceDir: String,
    output: OutputStream,
    isCancelled: () -> Boolean,
    onProgress: (Long, Int) -> Unit,
): ImportResult {
    val normalizedSource = normalizedTargetDir(sourceDir)
    val sourceFile = if (workspace.ensureRoot()) workspace.absoluteFile(normalizedSource) else null
    val result = when {
        sourceFile == null -> ImportResult.Failure("invalid source directory: $sourceDir")
        !sourceFile.isDirectory -> ImportResult.Failure("source is not a directory: $sourceDir")
        else -> writeExportZipEntries(sourceFile, output, isCancelled, onProgress)
    }
    return result
}

private fun exportZipFileImpl(
    workspace: WorkspaceFiles,
    relativePath: String,
    output: OutputStream,
    isCancelled: () -> Boolean,
    onProgress: (Long, Int) -> Unit,
): ImportResult {
    val normalized = normalizedTargetDir(relativePath)
    val entryName = normalized.substringAfterLast('/')
    val sourceFile = if (workspace.ensureRoot() && normalized.isNotEmpty()) {
        workspace.absoluteFile(normalized)
    } else {
        null
    }
    val result = when {
        entryName.isEmpty() || entryName == "." || entryName == ".." ->
            ImportResult.Failure("invalid source file: $relativePath")
        sourceFile == null -> ImportResult.Failure("invalid source file: $relativePath")
        workspace.containsSymlink(normalized) || Files.isSymbolicLink(sourceFile.toPath()) ->
            ImportResult.Failure("source is a symlink: $relativePath")
        !sourceFile.exists() || sourceFile.isDirectory || !sourceFile.isFile ->
            ImportResult.Failure("source is not a regular file: $relativePath")
        else -> writeExportZipFile(sourceFile, entryName, output, isCancelled, onProgress)
    }
    return result
}

private fun writeExportZipFile(
    sourceFile: File,
    entryName: String,
    output: OutputStream,
    isCancelled: () -> Boolean,
    onProgress: (Long, Int) -> Unit,
): ImportResult {
    val entry = WalkEntry(entryName, sourceFile, isDirectory = false)
    val state = ExportZipState()
    var terminal: ImportResult? = null
    try {
        val zipOutput = ZipOutputStream(output)
        terminal = exportZipEntry(zipOutput, entry, state, isCancelled, onProgress)
        if (terminal == null) {
            zipOutput.finish()
            terminal = ImportResult.Success(state.files, state.dirs, state.bytes, 0)
        }
    } catch (error: IOException) {
        terminal = ImportResult.Failure(error.message ?: "cannot export zip")
    }
    val result = terminal ?: ImportResult.Failure("cannot export zip")
    return result
}

private fun streamImportedFile(
    input: InputStream,
    destination: File,
    maxBytes: Long,
    isCancelled: () -> Boolean,
    onProgress: (Long) -> Unit,
): ImportResult {
    var terminal: ImportResult? = null
    var totalBytes = 0L
    try {
        Files.newOutputStream(
            destination.toPath(),
            StandardOpenOption.CREATE_NEW,
            StandardOpenOption.WRITE,
        ).use { out ->
            val buffer = ByteArray(WORKSPACE_IO_BUFFER_BYTES)
            var exhausted = false
            while (terminal == null && !exhausted) {
                if (isCancelled()) {
                    terminal = ImportResult.Cancelled
                } else {
                    val read = input.read(buffer)
                    if (read == -1) {
                        exhausted = true
                    } else if (read > 0) {
                        if (totalBytes + read > maxBytes) {
                            terminal = ImportResult.Failure("stream import limit exceeded")
                        } else {
                            out.write(buffer, 0, read)
                            totalBytes += read.toLong()
                            onProgress(totalBytes)
                        }
                    }
                }
            }
        }
    } catch (error: IOException) {
        if (terminal == null) {
            terminal = ImportResult.Failure(error.message ?: "cannot import stream")
        }
    }
    if (terminal != null) {
        destination.delete()
    }
    val result = terminal ?: ImportResult.Success(1, 0, totalBytes, 0)
    return result
}

private fun copyImportedStream(
    input: InputStream,
    workspace: WorkspaceFiles,
    targetDir: String,
    finalName: String,
    maxBytes: Long,
    isCancelled: () -> Boolean,
    onProgress: (Long) -> Unit,
): ImportResult {
    val destinationRelative = joinRelativePath(targetDir, finalName)
    val destination = workspace.absoluteFile(destinationRelative)
    val result = if (destination == null) {
        ImportResult.Failure("stream destination escapes workspace: $destinationRelative")
    } else {
        streamImportedFile(input, destination, maxBytes, isCancelled, onProgress)
    }
    return result
}

private fun importStreamImpl(
    input: InputStream,
    workspace: WorkspaceFiles,
    targetDir: String,
    displayName: String?,
    maxBytes: Long,
    isCancelled: () -> Boolean,
    onProgress: (Long) -> Unit,
): ImportResult {
    val normalizedTarget = normalizedTargetDir(targetDir)
    val preferredName = sanitizeImportedName(displayName) ?: FALLBACK_IMPORT_NAME
    val targetFile = workspace.absoluteFile(normalizedTarget)
    val ready = workspace.ensureRoot() && targetFile != null && ensureDirectoryChain(workspace.root(), targetFile)
    var result: ImportResult
    if (!ready || targetFile == null) {
        result = ImportResult.Failure("invalid stream target directory: $targetDir")
    } else {
        val finalName = uniqueChildName(targetFile, preferredName)
        result = copyImportedStream(input, workspace, normalizedTarget, finalName, maxBytes, isCancelled, onProgress)
    }
    return result
}

private class TreeExportState {
    var files: Int = 0
    var dirs: Int = 0
    var bytes: Long = 0L
    var skipped: Int = 0
}

private data class TreeFileTarget(val name: String, val overwrite: Boolean, val skip: Boolean)

private fun uniqueTreeChildName(tree: WorkspaceTreeWriter, parentPath: List<String>, name: String): String? {
    var candidate = name
    var found = !tree.exists(parentPath, name)
    var index = 0
    while (!found && index < WORKSPACE_UNIQUE_NAME_MAX_TRIES) {
        index++
        candidate = uniqueCandidateName(name, index)
        found = !tree.exists(parentPath, candidate)
    }
    val result = if (found) candidate else null
    return result
}

private fun resolveTreeFileTarget(
    tree: WorkspaceTreeWriter,
    parentPath: List<String>,
    name: String,
    policy: ConflictPolicy,
): TreeFileTarget? {
    val exists = tree.exists(parentPath, name)
    val target = when (policy) {
        ConflictPolicy.Overwrite -> TreeFileTarget(name, overwrite = true, skip = false)
        ConflictPolicy.Skip -> TreeFileTarget(name, overwrite = false, skip = exists)
        ConflictPolicy.Rename -> uniqueTreeChildName(tree, parentPath, name)
            ?.let { uniqueName -> TreeFileTarget(uniqueName, overwrite = false, skip = false) }
    }
    return target
}

private fun streamFileToTree(
    source: File,
    tree: WorkspaceTreeWriter,
    parentPath: List<String>,
    target: TreeFileTarget,
    state: TreeExportState,
    isCancelled: () -> Boolean,
    onProgress: (Long, Int) -> Unit,
): ImportResult? {
    var terminal: ImportResult? = null
    try {
        val destination = tree.openFile(parentPath, target.name, target.overwrite)
        if (destination == null) {
            terminal = ImportResult.Failure("cannot open destination: ${target.name}")
        } else {
            FileInputStream(source).use { input ->
                destination.use { out ->
                    val buffer = ByteArray(WORKSPACE_IO_BUFFER_BYTES)
                    var exhausted = false
                    while (terminal == null && !exhausted) {
                        if (isCancelled()) {
                            terminal = ImportResult.Cancelled
                        } else {
                            val read = input.read(buffer)
                            if (read == -1) {
                                exhausted = true
                            } else if (read > 0) {
                                out.write(buffer, 0, read)
                                state.bytes += read.toLong()
                                onProgress(state.bytes, state.files)
                            }
                        }
                    }
                }
            }
            if (terminal == null) {
                state.files++
                onProgress(state.bytes, state.files)
            }
        }
    } catch (error: IOException) {
        terminal = ImportResult.Failure(error.message ?: "cannot export file to tree")
    }
    return terminal
}

private fun copyFileToTree(
    entry: WalkEntry,
    tree: WorkspaceTreeWriter,
    parentPath: List<String>,
    name: String,
    policy: ConflictPolicy,
    state: TreeExportState,
    isCancelled: () -> Boolean,
    onProgress: (Long, Int) -> Unit,
): ImportResult? {
    val target = resolveTreeFileTarget(tree, parentPath, name, policy)
    val terminal = when {
        target == null -> ImportResult.Failure("cannot find unique destination: $name")
        target.skip -> {
            state.skipped++
            null
        }
        else -> streamFileToTree(entry.file, tree, parentPath, target, state, isCancelled, onProgress)
    }
    return terminal
}

private fun ensureTreeDirectory(
    tree: WorkspaceTreeWriter,
    parentPath: List<String>,
    name: String,
    state: TreeExportState,
): ImportResult? {
    val exists = tree.exists(parentPath, name)
    val ready = exists || tree.createDirectory(parentPath, name)
    val terminal = if (ready) {
        state.dirs++
        null
    } else {
        ImportResult.Failure("cannot create directory: $name")
    }
    return terminal
}

private fun exportTreeEntry(
    entry: WalkEntry,
    tree: WorkspaceTreeWriter,
    policy: ConflictPolicy,
    state: TreeExportState,
    isCancelled: () -> Boolean,
    onProgress: (Long, Int) -> Unit,
): ImportResult? {
    val segments = entry.relativePath.split('/')
    val parentPath = segments.dropLast(1)
    val name = segments.last()
    val terminal = when {
        isCancelled() -> ImportResult.Cancelled
        entry.isDirectory -> ensureTreeDirectory(tree, parentPath, name, state)
        else -> copyFileToTree(entry, tree, parentPath, name, policy, state, isCancelled, onProgress)
    }
    return terminal
}

private fun exportWalkToTree(
    sourceDirectory: File,
    tree: WorkspaceTreeWriter,
    policy: ConflictPolicy,
    isCancelled: () -> Boolean,
    onProgress: (Long, Int) -> Unit,
): ImportResult {
    val entries = collectWalkEntries(sourceDirectory)
    val state = TreeExportState()
    var terminal: ImportResult? = null
    var index = 0
    while (index < entries.size && terminal == null) {
        terminal = exportTreeEntry(entries[index], tree, policy, state, isCancelled, onProgress)
        index++
    }
    val result = terminal ?: ImportResult.Success(state.files, state.dirs, state.bytes, state.skipped)
    return result
}

private fun exportFolderToTreeImpl(
    workspace: WorkspaceFiles,
    sourceDir: String,
    tree: WorkspaceTreeWriter,
    policy: ConflictPolicy,
    isCancelled: () -> Boolean,
    onProgress: (Long, Int) -> Unit,
): ImportResult {
    val normalizedSource = normalizedTargetDir(sourceDir)
    val sourceFile = if (workspace.ensureRoot()) workspace.absoluteFile(normalizedSource) else null
    val result = when {
        sourceFile == null -> ImportResult.Failure("invalid source directory: $sourceDir")
        !sourceFile.isDirectory -> ImportResult.Failure("source is not a directory: $sourceDir")
        else -> exportWalkToTree(sourceFile, tree, policy, isCancelled, onProgress)
    }
    return result
}

private class TreeImportRunner(
    private val reader: WorkspaceTreeReader,
    private val workspace: WorkspaceFiles,
    private val options: ZipImportOptions,
    private val isCancelled: () -> Boolean,
    private val onProgress: (Long, Int) -> Unit,
) {
    private var files: Int = 0
    private var dirs: Int = 0
    private var bytes: Long = 0L
    private var skipped: Int = 0
    private var entries: Int = 0
    private val visited: MutableSet<String> = mutableSetOf()

    fun run(rootId: String, targetDir: String): ImportResult {
        val normalizedTarget = normalizedTargetDir(targetDir)
        val ready = workspace.ensureRoot() && ensureWorkspaceDirectory(workspace, normalizedTarget)
        var result: ImportResult
        if (!ready) {
            result = ImportResult.Failure("invalid tree target directory: $targetDir")
        } else {
            visited.add(rootId)
            result = importTreeChildren(rootId, normalizedTarget)
                ?: ImportResult.Success(files, dirs, bytes, skipped)
        }
        return result
    }

    private fun importTreeChildren(parentId: String, currentRelative: String): ImportResult? {
        var terminal: ImportResult? = null
        var children: List<TreeDocument> = emptyList()
        try {
            children = reader.children(parentId)
        } catch (error: RuntimeException) {
            terminal = ImportResult.Failure(error.message ?: "cannot list tree folder")
        }
        var index = 0
        while (index < children.size && terminal == null) {
            terminal = importTreeChild(children[index], currentRelative)
            index++
        }
        return terminal
    }

    private fun importTreeChild(doc: TreeDocument, currentRelative: String): ImportResult? {
        entries++
        val terminal = when {
            doc.id in visited -> {
                skipped++
                null
            }
            isCancelled() -> ImportResult.Cancelled
            entries > options.maxEntries -> ImportResult.Failure("tree import entries limit exceeded")
            else -> {
                visited.add(doc.id)
                processTreeChild(doc, currentRelative)
            }
        }
        return terminal
    }

    private fun processTreeChild(doc: TreeDocument, currentRelative: String): ImportResult? {
        val cleanName = sanitizeImportedName(doc.name)
        val terminal = when {
            cleanName == null -> {
                skipped++
                null
            }
            isTreeDirectory(doc) -> importTreeDirectory(doc, cleanName, currentRelative)
            else -> importTreeFile(doc, cleanName, currentRelative)
        }
        return terminal
    }

    private fun isTreeDirectory(doc: TreeDocument): Boolean {
        val directory = doc.isDirectory || doc.mimeType == TREE_DIRECTORY_MIME
        return directory
    }

    private fun importTreeDirectory(doc: TreeDocument, cleanName: String, currentRelative: String): ImportResult? {
        val heavy = options.skipHeavyDirs && cleanName in options.heavyDirNames
        var terminal: ImportResult? = null
        if (heavy) {
            skipped++
        } else {
            val currentDirectory = workspace.absoluteFile(currentRelative)
            if (currentDirectory == null) {
                terminal = ImportResult.Failure("tree entry escapes workspace: $cleanName")
            } else {
                val uniqueName = uniqueChildName(currentDirectory, cleanName)
                val childRelative = joinRelativePath(currentRelative, uniqueName)
                val created = createWorkspaceDirectory(workspace.root(), childRelative)
                if (created.isFailure) {
                    terminal = ImportResult.Failure("cannot create directory: $cleanName")
                } else {
                    dirs++
                    onProgress(bytes, entries)
                    terminal = importTreeChildren(doc.id, childRelative)
                }
            }
        }
        return terminal
    }

    private fun importTreeFile(doc: TreeDocument, cleanName: String, currentRelative: String): ImportResult? {
        val currentDirectory = workspace.absoluteFile(currentRelative)
        val overEarlyLimit = doc.size > 0 && bytes + doc.size > options.maxTotalBytes
        val terminal = when {
            currentDirectory == null -> ImportResult.Failure("tree entry escapes workspace: $cleanName")
            overEarlyLimit -> ImportResult.Failure("tree import bytes limit exceeded")
            else -> copyTreeDocument(doc, cleanName, currentRelative, currentDirectory)
        }
        return terminal
    }

    private fun copyTreeDocument(
        doc: TreeDocument,
        cleanName: String,
        currentRelative: String,
        currentDirectory: File,
    ): ImportResult? {
        val uniqueName = uniqueChildName(currentDirectory, cleanName)
        val destinationRelative = joinRelativePath(currentRelative, uniqueName)
        val destination = workspace.absoluteFile(destinationRelative)
        var terminal: ImportResult? = if (destination == null) {
            ImportResult.Failure("tree entry escapes workspace: $destinationRelative")
        } else {
            null
        }
        if (terminal == null && destination != null) {
            terminal = streamTreeDocument(doc, destination)
        }
        return terminal
    }

    private fun streamTreeDocument(doc: TreeDocument, destination: File): ImportResult? {
        var terminal: ImportResult? = null
        try {
            val source = reader.openDocument(doc.id)
            if (source == null) {
                terminal = ImportResult.Failure("cannot open document: ${doc.name}")
            } else {
                source.use { input ->
                    Files.newOutputStream(
                        destination.toPath(),
                        StandardOpenOption.CREATE_NEW,
                        StandardOpenOption.WRITE,
                    ).use { out ->
                        terminal = copyTreeDocumentStream(input, out)
                    }
                }
            }
        } catch (error: IOException) {
            terminal = ImportResult.Failure(error.message ?: "cannot import tree document")
        }
        if (terminal != null) {
            destination.delete()
        }
        return terminal
    }

    private fun copyTreeDocumentStream(input: InputStream, out: OutputStream): ImportResult? {
        var terminal: ImportResult? = null
        var exhausted = false
        val buffer = ByteArray(WORKSPACE_IO_BUFFER_BYTES)
        while (terminal == null && !exhausted) {
            if (isCancelled()) {
                terminal = ImportResult.Cancelled
            } else {
                val read = input.read(buffer)
                if (read == -1) {
                    exhausted = true
                } else if (read > 0) {
                    if (bytes + read > options.maxTotalBytes) {
                        terminal = ImportResult.Failure("tree import bytes limit exceeded")
                    } else {
                        out.write(buffer, 0, read)
                        bytes += read.toLong()
                        onProgress(bytes, entries)
                    }
                }
            }
        }
        if (terminal == null) {
            files++
            onProgress(bytes, entries)
        }
        return terminal
    }
}

private fun importTreeImpl(
    reader: WorkspaceTreeReader,
    rootId: String,
    workspace: WorkspaceFiles,
    targetDir: String,
    options: ZipImportOptions,
    isCancelled: () -> Boolean,
    onProgress: (Long, Int) -> Unit,
): ImportResult {
    var result: ImportResult
    try {
        val runner = TreeImportRunner(reader, workspace, options, isCancelled, onProgress)
        result = runner.run(rootId, targetDir)
    } catch (error: RuntimeException) {
        result = ImportResult.Failure(error.message ?: "cannot import tree")
    }
    return result
}
