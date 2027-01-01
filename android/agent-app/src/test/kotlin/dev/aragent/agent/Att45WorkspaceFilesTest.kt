package dev.aragent.agent

import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileOutputStream
import java.io.InputStream
import java.io.OutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.StandardCharsets
import java.nio.file.Files
import java.util.zip.ZipEntry
import java.util.zip.ZipInputStream
import java.util.zip.ZipOutputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

private const val ZIP_CENTRAL_DIRECTORY_SIGNATURE = 0x02014b50
private const val ZIP_SIGNATURE_SIZE = 4
private const val ZIP_CENTRAL_NAME_LENGTH_OFFSET = 28
private const val ZIP_CENTRAL_EXTERNAL_ATTRIBUTES_OFFSET = 38
private const val ZIP_CENTRAL_NAME_OFFSET = 46
private const val ZIP_USHORT_MASK = 0xFFFF
private const val ZIP_SYMLINK_EXTERNAL_ATTRIBUTES = 0xA1FF0000
private const val LARGE_EXTRA_BYTES = 10
private const val ZIP_BOMB_PAYLOAD_MULTIPLIER = 10
private const val ZIP_BOMB_LIMIT_BYTES = 10L
private const val ZIP_ENTRY_LIMIT = 1
private const val STREAM_LIMIT_BYTES = 4L

class Att45WorkspaceFilesTest {

    @Test
    fun mutationHelperBlocksRunningAndBusy() {
        assertTrue(workspaceMutationsAllowed(running = false, sessionBusy = false))
        assertFalse(workspaceMutationsAllowed(running = true, sessionBusy = false))
        assertFalse(workspaceMutationsAllowed(running = false, sessionBusy = true))
        assertFalse(workspaceMutationsAllowed(running = true, sessionBusy = true))
    }

    @Test
    fun workspaceNameValidation() {
        val valid = listOf("file.txt", ".hidden", "my file.txt", "..hidden", "a..b", " leading-space.txt")
        valid.forEach { name -> assertNull("expected valid: $name", validateWorkspaceName(name)) }
        val invalid = listOf("", " ", ".", "..", "a/b", "a\\b", "a\u0000b", "a\u0001b", "a\nb")
        invalid.forEach { name -> assertNotNull("expected invalid", validateWorkspaceName(name)) }
    }

    @Test
    fun sanitizeImportedNameRules() {
        assertNull(sanitizeImportedName(null))
        assertNull(sanitizeImportedName(""))
        assertNull(sanitizeImportedName("   "))
        assertNull(sanitizeImportedName("../../x"))
        assertNull(sanitizeImportedName("dir/file.txt"))
        assertNull(sanitizeImportedName("dir\\file.txt"))
        assertNull(sanitizeImportedName("."))
        assertNull(sanitizeImportedName(".."))
        assertNull(sanitizeImportedName("bad\u0000name"))
        assertNull(sanitizeImportedName("bad\u0001name"))
        assertEquals("report.txt", sanitizeImportedName("  report.txt "))
        assertEquals(".hidden", sanitizeImportedName(".hidden"))
    }

    @Test
    fun containmentRejectsTraversalAbsoluteAndBackslash() {
        withTempParent { parent ->
            val workspace = workspaceUnder(parent)
            val outside = File(parent, "outside.txt")
            outside.writeText("sentinel")
            assertNull(workspace.absoluteFile("../outside.txt"))
            assertNull(workspace.absoluteFile(outside.absolutePath))
            assertNull(workspace.absoluteFile("a\\b.txt"))
            assertNull(workspace.absoluteFile("a/../b.txt"))
            assertNull(workspace.absoluteFile("a//b.txt"))
            assertNull(workspace.absoluteFile("a/./b.txt"))
            assertNotNull(workspace.absoluteFile(""))
            assertTrue(workspace.writeText("../outside.txt", "evil").isFailure)
            assertTrue(workspace.createFile(outside.absolutePath).isFailure)
            assertTrue(workspace.delete("../outside.txt").isFailure)
            assertFalse(File(parent, "evil.txt").exists())
            assertEquals("sentinel", outside.readText())
        }
    }

    @Test
    fun readWriteRoundtripCreateRenameDelete() {
        withTempParent { parent ->
            val workspace = workspaceUnder(parent)
            val content = "héllo\nworld"
            assertTrue(workspace.writeText("notes/hello.txt", content).isSuccess)
            val read = workspace.read("notes/hello.txt") as WorkspaceReadResult.Text
            assertEquals(content, read.content)
            assertEquals(content.toByteArray(StandardCharsets.UTF_8).size.toLong(), read.size)
            assertTrue(workspace.writeText("notes/hello.txt", "updated").isSuccess)
            assertEquals("updated", textContent(workspace.read("notes/hello.txt")))
            assertTrue(workspace.createFile("notes/empty.txt").isSuccess)
            assertTrue(workspace.createFile("notes/empty.txt").isFailure)
            assertTrue(workspace.createDirectory("a/b/c").isSuccess)
            assertTrue(File(workspace.root(), "a/b/c").isDirectory)
            val renamed = workspace.rename("notes/hello.txt", "renamed.txt").getOrThrow()
            assertEquals("notes/renamed.txt", renamed)
            assertTrue(workspace.rename("notes/renamed.txt", "empty.txt").isFailure)
            assertTrue(workspace.rename("notes/renamed.txt", "../bad.txt").isFailure)
            assertTrue(workspace.rename("", "x.txt").isFailure)
            assertTrue(workspace.delete("a").isSuccess)
            assertFalse(File(workspace.root(), "a").exists())
            assertTrue(workspace.delete("").isFailure)
        }
    }

    @Test
    fun listSortsDirsFirstAndFiltersHidden() {
        withTempParent { parent ->
            val workspace = workspaceUnder(parent)
            workspace.createDirectory("Zebra")
            workspace.createDirectory("apple/sub")
            workspace.writeText("B.txt", "b")
            workspace.writeText("a.txt", "a")
            workspace.writeText(".hidden.txt", "hidden")
            val entries = workspace.list().getOrThrow()
            assertEquals(listOf("apple", "Zebra", "a.txt", "B.txt"), entries.map { it.name })
            assertEquals("apple", entries.first().relativePath)
            val withHidden = workspace.list(showHidden = true).getOrThrow().map { it.name }
            assertTrue(".hidden.txt" in withHidden)
            assertEquals(listOf("sub"), workspace.list("apple").getOrThrow().map { it.name })
            assertTrue(workspace.list("missing").isFailure)
            assertTrue(workspace.list("../").isFailure)
        }
    }

    @Test
    fun tooLargeBinaryAndLimitReads() {
        withTempParent { parent ->
            val workspace = workspaceUnder(parent)
            val largeBytes = ByteArray(WORKSPACE_EDITOR_MAX_TEXT_BYTES + LARGE_EXTRA_BYTES) { 'a'.code.toByte() }
            writeDirectBytes(workspace, "large.txt", largeBytes)
            val tooLarge = workspace.read("large.txt") as WorkspaceReadResult.TooLarge
            assertEquals(largeBytes.size.toLong(), tooLarge.size)
            assertEquals(WORKSPACE_PREVIEW_MAX_BYTES, tooLarge.preview.length)
            assertTrue(tooLarge.preview.all { it == 'a' })
            val limitText = "a".repeat(WORKSPACE_EDITOR_MAX_TEXT_BYTES)
            assertTrue(workspace.writeText("limit.txt", limitText).isSuccess)
            assertEquals(limitText, textContent(workspace.read("limit.txt")))
            assertTrue(workspace.writeText("huge.txt", limitText + "a").isFailure)
            assertTrue(workspace.read("huge.txt") is WorkspaceReadResult.Failure)
            val binaryBytes = byteArrayOf(0, 1, 2) + "abc".toByteArray(StandardCharsets.UTF_8)
            writeDirectBytes(workspace, "binary.bin", binaryBytes)
            val binary = workspace.read("binary.bin") as WorkspaceReadResult.Binary
            assertEquals(binaryBytes.size.toLong(), binary.size)
            assertEquals('\u0000', binary.preview[0])
            writeDirectBytes(workspace, "invalid.bin", byteArrayOf(0xFF.toByte(), 0xFE.toByte()))
            assertTrue(workspace.read("invalid.bin") is WorkspaceReadResult.Binary)
            assertTrue(workspace.read("notes") is WorkspaceReadResult.Failure)
        }
    }

    @Test
    fun symlinkComponentsRejectedAndDeleteDoesNotFollow() {
        withTempParent { parent ->
            val workspace = workspaceUnder(parent)
            val outside = File(parent, "secret.txt")
            outside.writeText("sentinel")
            val link = File(workspace.root(), "link.txt")
            Files.createSymbolicLink(link.toPath(), outside.toPath())
            assertNull(workspace.absoluteFile("link.txt"))
            assertTrue(workspace.containsSymlink("link.txt"))
            assertFalse(workspace.containsSymlink("missing.txt"))
            assertTrue(workspace.read("link.txt") is WorkspaceReadResult.Failure)
            workspace.writeText("tree/inner.txt", "inner")
            Files.createSymbolicLink(File(workspace.root(), "tree/link").toPath(), outside.toPath())
            assertTrue(workspace.delete("tree").isSuccess)
            assertEquals("sentinel", outside.readText())
            assertFalse(File(workspace.root(), "tree").exists())
            assertTrue(workspace.delete("link.txt").isFailure)
            assertTrue(Files.isSymbolicLink(link.toPath()))
            assertTrue(outside.exists())
        }
    }

    @Test
    fun uniqueChildNameFormatsExtensionAndHidden() {
        withTempParent { parent ->
            val dir = File(parent, "dir")
            dir.mkdirs()
            File(dir, "a.txt").writeText("a")
            File(dir, "a (1).txt").writeText("a")
            File(dir, ".hidden").writeText("h")
            assertEquals("a (2).txt", uniqueChildName(dir, "a.txt"))
            assertEquals("new.txt", uniqueChildName(dir, "new.txt"))
            assertEquals(".hidden (1)", uniqueChildName(dir, ".hidden"))
        }
    }

    @Test
    fun zipSlipFailsAndWritesNothingOutside() {
        withTempParent { parent ->
            val workspace = workspaceUnder(parent)
            val zipBytes = createZipBytes(
                listOf(
                    "../evil.txt" to "evil".toByteArray(StandardCharsets.UTF_8),
                    "ok.txt" to "ok".toByteArray(StandardCharsets.UTF_8),
                ),
            )
            val result = WorkspaceArchives.importZip(
                ByteArrayInputStream(zipBytes),
                File(parent, "zip-temp"),
                workspace,
            )
            val failure = result as ImportResult.Failure
            assertTrue(failure.reason.contains("evil.txt"))
            assertFalse(File(parent, "evil.txt").exists())
            assertFalse(File(workspace.root(), "evil.txt").exists())
        }
    }

    @Test
    fun zipBombLimitFails() {
        withTempParent { parent ->
            val workspace = workspaceUnder(parent)
            val payloadSize = ZIP_BOMB_LIMIT_BYTES.toInt() * ZIP_BOMB_PAYLOAD_MULTIPLIER
            val payload = ByteArray(payloadSize) { 'a'.code.toByte() }
            val zipBytes = createZipBytes(listOf("big.txt" to payload))
            val result = WorkspaceArchives.importZip(
                ByteArrayInputStream(zipBytes),
                File(parent, "zip-temp"),
                workspace,
                options = ZipImportOptions(maxTotalBytes = ZIP_BOMB_LIMIT_BYTES),
            )
            val failure = result as ImportResult.Failure
            assertTrue(failure.reason.contains("limit"))
            assertFalse(File(workspace.root(), "big.txt").exists())
        }
    }

    @Test
    fun zipEntryLimitFails() {
        withTempParent { parent ->
            val workspace = workspaceUnder(parent)
            val zipBytes = createZipBytes(
                listOf(
                    "one.txt" to "one".toByteArray(StandardCharsets.UTF_8),
                    "two.txt" to "two".toByteArray(StandardCharsets.UTF_8),
                ),
            )
            val result = WorkspaceArchives.importZip(
                ByteArrayInputStream(zipBytes),
                File(parent, "zip-temp"),
                workspace,
                options = ZipImportOptions(maxEntries = ZIP_ENTRY_LIMIT),
            )
            val failure = result as ImportResult.Failure
            assertTrue(failure.reason.contains("limit"))
            assertFalse(File(workspace.root(), "two.txt").exists())
        }
    }

    @Test
    fun symlinkZipEntrySkipped() {
        withTempParent { parent ->
            val workspace = workspaceUnder(parent)
            val zipBytes = createZipBytes(
                listOf(
                    "link" to "/etc/passwd".toByteArray(StandardCharsets.UTF_8),
                    "real.txt" to "real".toByteArray(StandardCharsets.UTF_8),
                ),
            )
            val patched = patchZipSymlinkEntry(zipBytes, "link")
            val result = WorkspaceArchives.importZip(
                ByteArrayInputStream(patched),
                File(parent, "zip-temp"),
                workspace,
            )
            val success = result as ImportResult.Success
            assertEquals(1, success.files)
            assertEquals(1, success.skipped)
            assertFalse(File(workspace.root(), "link").exists())
            assertEquals("real", textContent(workspace.read("real.txt")))
        }
    }

    @Test
    fun zipHeavyDirsSkipped() {
        withTempParent { parent ->
            val workspace = workspaceUnder(parent)
            val zipBytes = createZipBytes(
                listOf(
                    "node_modules/pkg.txt" to "pkg".toByteArray(StandardCharsets.UTF_8),
                    "src/keep.txt" to "keep".toByteArray(StandardCharsets.UTF_8),
                ),
            )
            val result = WorkspaceArchives.importZip(
                ByteArrayInputStream(zipBytes),
                File(parent, "zip-temp"),
                workspace,
            )
            val success = result as ImportResult.Success
            assertEquals(1, success.files)
            assertEquals(1, success.skipped)
            assertFalse(File(workspace.root(), "node_modules").exists())
            assertEquals("keep", textContent(workspace.read("src/keep.txt")))
        }
    }

    @Test
    fun zipExportImportRoundTrip() {
        withTempParent { parent ->
            val source = workspaceUnder(parent, "source")
            val destination = workspaceUnder(parent, "dest")
            val alphaBytes = "alpha".toByteArray(StandardCharsets.UTF_8)
            val rootBytes = "root".toByteArray(StandardCharsets.UTF_8)
            source.createDirectory("empty")
            source.writeText("docs/a.txt", "alpha")
            source.writeText("readme.txt", "root")
            val exported = ByteArrayOutputStream()
            val exportResult = WorkspaceArchives.exportZip(source, "", exported) as ImportResult.Success
            assertEquals(2, exportResult.files)
            assertEquals(2, exportResult.dirs)
            assertEquals((alphaBytes.size + rootBytes.size).toLong(), exportResult.bytes)
            val importResult = WorkspaceArchives.importZip(
                ByteArrayInputStream(exported.toByteArray()),
                File(parent, "zip-temp"),
                destination,
            ) as ImportResult.Success
            assertEquals(2, importResult.files)
            assertEquals(2, importResult.dirs)
            assertEquals(exportResult.bytes, importResult.bytes)
            assertEquals("alpha", textContent(destination.read("docs/a.txt")))
            assertEquals("root", textContent(destination.read("readme.txt")))
            assertTrue(File(destination.root(), "empty").isDirectory)
        }
    }

    @Test
    fun streamImportUsesUniqueNames() {
        withTempParent { parent ->
            val workspace = workspaceUnder(parent)
            workspace.createDirectory("in")
            val firstPayload = "one".toByteArray(StandardCharsets.UTF_8)
            val secondPayload = "two!!".toByteArray(StandardCharsets.UTF_8)
            val first = WorkspaceArchives.importStreamAsFile(
                ByteArrayInputStream(firstPayload),
                workspace,
                "in",
                "data.bin",
            ) as ImportResult.Success
            val second = WorkspaceArchives.importStreamAsFile(
                ByteArrayInputStream(secondPayload),
                workspace,
                "in",
                "data.bin",
            ) as ImportResult.Success
            assertEquals(1, first.files)
            assertEquals(firstPayload.size.toLong(), first.bytes)
            assertEquals(secondPayload.size.toLong(), second.bytes)
            assertEquals("one", textContent(workspace.read("in/data.bin")))
            assertEquals("two!!", textContent(workspace.read("in/data (1).bin")))
        }
    }

    @Test
    fun streamImportLimitAndCancelCleanPartial() {
        withTempParent { parent ->
            val workspace = workspaceUnder(parent)
            workspace.createDirectory("in")
            val payload = "0123456789".toByteArray(StandardCharsets.UTF_8)
            val limitResult = WorkspaceArchives.importStreamAsFile(
                ByteArrayInputStream(payload),
                workspace,
                "in",
                null,
                maxBytes = STREAM_LIMIT_BYTES,
            ) as ImportResult.Failure
            assertTrue(limitResult.reason.contains("limit"))
            assertFalse(File(workspace.root(), "in/imported.bin").exists())
            var cancelled = false
            val cancelResult = WorkspaceArchives.importStreamAsFile(
                ByteArrayInputStream(payload),
                workspace,
                "in",
                "payload.bin",
                isCancelled = { cancelled },
                onProgress = { cancelled = true },
            )
            assertEquals(ImportResult.Cancelled, cancelResult)
            assertFalse(File(workspace.root(), "in/payload.bin").exists())
        }
    }

    @Test
    fun treeImportSkipsMaliciousHeavyAndCycles() {
        withTempParent { parent ->
            val workspace = workspaceUnder(parent)
            val goodBytes = "hello".toByteArray(StandardCharsets.UTF_8)
            val docBytes = "doc".toByteArray(StandardCharsets.UTF_8)
            val directoryMime = "vnd.android.document/directory"
            val children = mapOf(
                "root" to listOf(
                    TreeDocument("good", "good.txt", "text/plain", false, goodBytes.size.toLong()),
                    TreeDocument("evil", "../../evil.txt", "text/plain", false, 4L),
                    TreeDocument("heavy", "node_modules", directoryMime, false, 0L),
                    TreeDocument("docs", "docs", directoryMime, false, 0L),
                ),
                "heavy" to listOf(
                    TreeDocument("heavy-file", "secret.txt", "text/plain", false, 6L),
                ),
                "docs" to listOf(
                    TreeDocument("doc-a", "a.md", "text/markdown", false, docBytes.size.toLong()),
                    TreeDocument("root", "loop", directoryMime, true, 0L),
                ),
            )
            val contents = mapOf(
                "good" to goodBytes,
                "doc-a" to docBytes,
            )
            val result = WorkspaceTreeImport.importTree(
                FakeTreeReader(children, contents),
                "root",
                workspace,
                targetDir = "imported",
            ) as ImportResult.Success
            assertEquals(2, result.files)
            assertEquals(1, result.dirs)
            assertEquals(3, result.skipped)
            assertEquals((goodBytes.size + docBytes.size).toLong(), result.bytes)
            assertEquals("hello", textContent(workspace.read("imported/good.txt")))
            assertEquals("doc", textContent(workspace.read("imported/docs/a.md")))
            assertFalse(File(workspace.root(), "imported/node_modules").exists())
            assertFalse(File(parent, "evil.txt").exists())
            assertFalse(File(workspace.root(), "imported/loop").exists())
        }
    }

    @Test
    fun treeImportOpenFailure() {
        withTempParent { parent ->
            val workspace = workspaceUnder(parent)
            val declaredSize = "abc".length.toLong()
            val children = mapOf(
                "root" to listOf(TreeDocument("missing", "missing.txt", "text/plain", false, declaredSize)),
            )
            val result = WorkspaceTreeImport.importTree(FakeTreeReader(children, emptyMap()), "root", workspace)
            val failure = result as ImportResult.Failure
            assertTrue(failure.reason.contains("cannot open"))
            assertFalse(File(workspace.root(), "missing.txt").exists())
        }
    }

    @Test
    fun exportFolderToTreeRenamePolicy() {
        withTempParent { parent ->
            val workspace = treeSourceWorkspace(parent)
            val writer = FakeTreeWriter()
            writer.seedFile(emptyList(), "a.txt", "old-a")
            val result = WorkspaceArchives.exportFolderToTree(
                workspace,
                "src",
                writer,
                ConflictPolicy.Rename,
            ) as ImportResult.Success
            assertEquals(2, result.files)
            assertEquals(0, result.skipped)
            assertEquals("old-a", writer.fileText(emptyList(), "a.txt"))
            assertEquals("new-a", writer.fileText(emptyList(), "a (1).txt"))
            assertEquals("bee", writer.fileText(listOf("sub"), "b.txt"))
        }
    }

    @Test
    fun exportFolderToTreeSkipPolicy() {
        withTempParent { parent ->
            val workspace = treeSourceWorkspace(parent)
            val writer = FakeTreeWriter()
            writer.seedFile(emptyList(), "a.txt", "old-a")
            val result = WorkspaceArchives.exportFolderToTree(
                workspace,
                "src",
                writer,
                ConflictPolicy.Skip,
            ) as ImportResult.Success
            assertEquals(1, result.files)
            assertEquals(1, result.skipped)
            assertEquals("old-a", writer.fileText(emptyList(), "a.txt"))
            assertNull(writer.fileText(emptyList(), "a (1).txt"))
            assertEquals("bee", writer.fileText(listOf("sub"), "b.txt"))
        }
    }

    @Test
    fun exportFolderToTreeOverwritePolicy() {
        withTempParent { parent ->
            val workspace = treeSourceWorkspace(parent)
            val writer = FakeTreeWriter()
            writer.seedFile(emptyList(), "a.txt", "old-a")
            val result = WorkspaceArchives.exportFolderToTree(
                workspace,
                "src",
                writer,
                ConflictPolicy.Overwrite,
            ) as ImportResult.Success
            assertEquals(2, result.files)
            assertEquals("new-a", writer.fileText(emptyList(), "a.txt"))
            assertTrue(writer.openedFiles.any { opened -> opened.first == "a.txt" && opened.second })
        }
    }

    @Test
    fun exportSingleFileZipRoundTrip() {
        withTempParent { parent ->
            val workspace = workspaceUnder(parent)
            workspace.writeText("docs/report.txt", "hello archive")
            val out = ByteArrayOutputStream()
            val result = WorkspaceArchives.exportZipFile(workspace, "docs/report.txt", out) as ImportResult.Success
            assertEquals(1, result.files)
            assertTrue(result.bytes > 0L)
            val entries = mutableMapOf<String, String>()
            ZipInputStream(ByteArrayInputStream(out.toByteArray())).use { zip ->
                var entry = zip.nextEntry
                while (entry != null) {
                    entries[entry.name] = String(zip.readBytes(), StandardCharsets.UTF_8)
                    entry = zip.nextEntry
                }
            }
            assertEquals(mapOf("report.txt" to "hello archive"), entries)
        }
    }

    @Test
    fun exportSingleFileRejectsDirectoriesTraversalAndSymlinks() {
        withTempParent { parent ->
            val workspace = workspaceUnder(parent)
            workspace.writeText("sub/a.txt", "a")
            val out = ByteArrayOutputStream()
            assertTrue(WorkspaceArchives.exportZipFile(workspace, "sub", out) is ImportResult.Failure)
            assertTrue(WorkspaceArchives.exportZipFile(workspace, "../outside.txt", out) is ImportResult.Failure)
            assertTrue(WorkspaceArchives.exportZipFile(workspace, "", out) is ImportResult.Failure)
            val outside = File(parent, "outside.txt")
            outside.writeText("sentinel")
            Files.createSymbolicLink(File(workspace.root(), "link.txt").toPath(), outside.toPath())
            assertTrue(WorkspaceArchives.exportZipFile(workspace, "link.txt", out) is ImportResult.Failure)
        }
    }

    @Test
    fun exportSingleFileCancellationReturnsCancelled() {
        withTempParent { parent ->
            val workspace = workspaceUnder(parent)
            workspace.writeText("a.txt", "a")
            val out = ByteArrayOutputStream()
            val result = WorkspaceArchives.exportZipFile(workspace, "a.txt", out, isCancelled = { true })
            assertEquals(ImportResult.Cancelled, result)
        }
    }

    @Test
    fun sortWorkspaceEntriesHonoursModeAndDirectoriesFirst() {
        val entries = listOf(
            WorkspaceEntry("d/z", "z-dir", true, 50L, 1L),
            WorkspaceEntry("a/small.txt", "small.txt", false, 2L, 30L),
            WorkspaceEntry("a/big.txt", "big.txt", false, 20L, 10L),
            WorkspaceEntry("a/other.bin", "other.bin", false, 5L, 20L),
            WorkspaceEntry("d/a", "a-dir", true, 10L, 5L),
        )
        assertEquals(
            listOf("a-dir", "z-dir", "big.txt", "other.bin", "small.txt"),
            sortWorkspaceEntries(entries, WorkspaceSortMode.Name).map { it.name },
        )
        assertEquals(
            listOf("z-dir", "a-dir", "big.txt", "other.bin", "small.txt"),
            sortWorkspaceEntries(entries, WorkspaceSortMode.Size).map { it.name },
        )
        assertEquals(
            listOf("a-dir", "z-dir", "small.txt", "other.bin", "big.txt"),
            sortWorkspaceEntries(entries, WorkspaceSortMode.Modified).map { it.name },
        )
    }
}

private fun withTempParent(block: (File) -> Unit) {
    val parent = Files.createTempDirectory("att45-workspace").toFile()
    try {
        block(parent)
    } finally {
        parent.deleteRecursively()
    }
}

private fun workspaceUnder(parent: File, name: String = "workspace"): WorkspaceFiles {
    val workspace = WorkspaceFiles(File(parent, name))
    check(workspace.ensureRoot()) { "workspace root unavailable" }
    return workspace
}

private fun createZipBytes(entries: List<Pair<String, ByteArray>>): ByteArray {
    val out = ByteArrayOutputStream()
    ZipOutputStream(out).use { zip ->
        for ((name, bytes) in entries) {
            zip.putNextEntry(ZipEntry(name))
            zip.write(bytes)
            zip.closeEntry()
        }
    }
    return out.toByteArray()
}

private fun writeDirectBytes(workspace: WorkspaceFiles, relativePath: String, bytes: ByteArray) {
    val target = checkNotNull(workspace.absoluteFile(relativePath))
    target.parentFile?.mkdirs()
    FileOutputStream(target).use { out -> out.write(bytes) }
}

private fun textContent(result: WorkspaceReadResult): String {
    val text = result as WorkspaceReadResult.Text
    return text.content
}

private fun patchZipSymlinkEntry(zipBytes: ByteArray, entryName: String): ByteArray {
    val patched = zipBytes.copyOf()
    val buffer = ByteBuffer.wrap(patched).order(ByteOrder.LITTLE_ENDIAN)
    val entryNameBytes = entryName.toByteArray(StandardCharsets.UTF_8)
    var offset = 0
    while (offset + ZIP_SIGNATURE_SIZE <= patched.size) {
        patchCentralHeaderAt(buffer, patched, offset, entryNameBytes)
        offset++
    }
    return patched
}

private fun patchCentralHeaderAt(buffer: ByteBuffer, patched: ByteArray, offset: Int, entryNameBytes: ByteArray) {
    val headerAvailable = offset + ZIP_CENTRAL_NAME_OFFSET <= patched.size
    val signatureMatches = headerAvailable && buffer.getInt(offset) == ZIP_CENTRAL_DIRECTORY_SIGNATURE
    if (signatureMatches) {
        val nameLength = buffer.getShort(offset + ZIP_CENTRAL_NAME_LENGTH_OFFSET).toInt() and ZIP_USHORT_MASK
        val nameStart = offset + ZIP_CENTRAL_NAME_OFFSET
        val nameEnd = nameStart + nameLength
        val nameMatches = nameLength == entryNameBytes.size && nameEnd <= patched.size &&
            patched.copyOfRange(nameStart, nameEnd).contentEquals(entryNameBytes)
        if (nameMatches) {
            val attrsIndex = offset + ZIP_CENTRAL_EXTERNAL_ATTRIBUTES_OFFSET
            buffer.putInt(attrsIndex, ZIP_SYMLINK_EXTERNAL_ATTRIBUTES.toInt())
        }
    }
}

private fun treeSourceWorkspace(parent: File): WorkspaceFiles {
    val workspace = workspaceUnder(parent)
    workspace.writeText("src/a.txt", "new-a")
    workspace.writeText("src/sub/b.txt", "bee")
    return workspace
}

private class FakeTreeReader(
    private val childrenByParent: Map<String, List<TreeDocument>>,
    private val contentById: Map<String, ByteArray>,
) : WorkspaceTreeReader {
    override fun children(parentId: String): List<TreeDocument> = childrenByParent[parentId].orEmpty()

    override fun openDocument(docId: String): InputStream? {
        val bytes = contentById[docId]
        return bytes?.let { content -> ByteArrayInputStream(content) }
    }
}

private class FakeTreeWriter : WorkspaceTreeWriter {
    private val directories: MutableSet<List<String>> = mutableSetOf()
    private val files: MutableMap<List<String>, ByteArrayOutputStream> = mutableMapOf()
    val openedFiles: MutableList<Pair<String, Boolean>> = mutableListOf()

    override fun exists(parentPath: List<String>, name: String): Boolean {
        val path = parentPath + name
        val found = path in directories || path in files
        return found
    }

    override fun createDirectory(parentPath: List<String>, name: String): Boolean {
        val path = parentPath + name
        val created = if (path in files) {
            false
        } else {
            directories.add(path)
            true
        }
        return created
    }

    override fun openFile(parentPath: List<String>, name: String, overwrite: Boolean): OutputStream? {
        val path = parentPath + name
        val blocked = path in directories || (path in files && !overwrite)
        var stream: OutputStream? = null
        if (!blocked) {
            val created = ByteArrayOutputStream()
            files[path] = created
            openedFiles.add(name to overwrite)
            stream = created
        }
        return stream
    }

    fun seedFile(parentPath: List<String>, name: String, text: String) {
        val stream = ByteArrayOutputStream()
        stream.write(text.toByteArray(StandardCharsets.UTF_8))
        files[parentPath + name] = stream
        for (depth in 1..parentPath.size) {
            directories.add(parentPath.subList(0, depth))
        }
    }

    fun fileText(parentPath: List<String>, name: String): String? {
        val stream = files[parentPath + name]
        val text = stream?.let { content -> String(content.toByteArray(), StandardCharsets.UTF_8) }
        return text
    }
}
