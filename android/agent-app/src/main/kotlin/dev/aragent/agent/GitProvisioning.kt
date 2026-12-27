package dev.aragent.agent

import android.content.Context
import android.system.Os
import dev.aragent.core.nativebridge.NativeLog
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import java.nio.file.Files

/**
 * Stages the bundled bionic `git` CLI and its HTTPS remote helper for the
 * standalone agent app (D83).
 *
 * Git ships as a separate executable (`libaragent_git.so`) plus its
 * `git-remote-http` helper (`libaragent_git_https.so`), built statically
 * against libcurl + mbedTLS + zlib by `scripts/build-native-git.sh`. This
 * object links them into `filesDir/bin/git` and
 * `filesDir/libexec/git-core/git-remote-http(s)`, extracts the pinned CA
 * bundle asset to `filesDir/ssl/cacert.pem`, and exports the process env
 * consumed by `pi-vcs` (`PI_GIT_BIN`) and by the git binary itself
 * (`GIT_EXEC_PATH`, `GIT_SSL_CAINFO`, `GIT_CONFIG_NOSYSTEM`,
 * `GIT_TEMPLATE_DIR`, `GIT_TERMINAL_PROMPT`).
 *
 * Credentials are never placed in env, URLs, config, or logs here: callers
 * pass HTTPS auth one-shot through git's `http.extraHeader`/askpass
 * mechanisms, and diagnostics should go through [redactSecrets].
 *
 * No-op when the CI-staged native artifacts are absent (dev builds assembled
 * without them): nothing is extracted, linked, or exported, and git network
 * operations report the pinned binary as unavailable.
 */
internal object GitProvisioning {
    private const val GIT_BINARY_NAME = "libaragent_git.so"
    private const val GIT_HTTPS_NAME = "libaragent_git_https.so"
    private const val GIT_BIN_ENV = "PI_GIT_BIN"
    private const val CA_BUNDLE_ASSET = "cacert.pem"
    private const val CA_BUNDLE_DIR = "ssl"

    /** Outcome of native git staging. [FAILED] (artifacts present but
     *  staging failed) must stay unlatched so a later [provision] call
     *  retries; [ABSENT] is a legitimate dev-build no-op. */
    internal enum class GitBundleResult { INSTALLED, ABSENT, FAILED }

    /** Ready-latch rule for [done]: installed git latches; absent native git
     *  is the no-op latch; staging failure never latches. Pure
     *  (unit-testable). */
    internal fun shouldMarkDone(result: GitBundleResult): Boolean =
        when (result) {
            GitBundleResult.INSTALLED -> true
            GitBundleResult.ABSENT -> true
            GitBundleResult.FAILED -> false
        }

    internal data class SymlinkSpec(val linkPath: String, val targetPath: String)

    /** Symlinks created under `filesDir` so `bin/git` and the exec-path
     *  remote helpers resolve to the executables in `nativeLibraryDir`.
     *  Pure (unit-testable). */
    internal fun symlinks(filesDir: String, nativeLibraryDir: String): List<SymlinkSpec> {
        val files = File(filesDir)
        val binDir = File(files, "bin")
        val libexecDir = File(File(files, "libexec"), "git-core")
        val nativeDir = File(nativeLibraryDir)
        val gitTarget = File(nativeDir, GIT_BINARY_NAME).absolutePath
        val httpsTarget = File(nativeDir, GIT_HTTPS_NAME).absolutePath
        return listOf(
            SymlinkSpec(File(binDir, "git").absolutePath, gitTarget),
            SymlinkSpec(File(binDir, "git-upload-pack").absolutePath, gitTarget),
            SymlinkSpec(File(binDir, "git-receive-pack").absolutePath, gitTarget),
            SymlinkSpec(File(binDir, "git-pack-objects").absolutePath, gitTarget),
            SymlinkSpec(File(binDir, "git-index-pack").absolutePath, gitTarget),
            SymlinkSpec(File(binDir, "git-unpack-objects").absolutePath, gitTarget),
            SymlinkSpec(File(libexecDir, "git-remote-http").absolutePath, httpsTarget),
            SymlinkSpec(File(libexecDir, "git-remote-https").absolutePath, httpsTarget),
            SymlinkSpec(File(libexecDir, "git-upload-pack").absolutePath, gitTarget),
            SymlinkSpec(File(libexecDir, "git-receive-pack").absolutePath, gitTarget),
            SymlinkSpec(File(libexecDir, "git-pack-objects").absolutePath, gitTarget),
            SymlinkSpec(File(libexecDir, "git-index-pack").absolutePath, gitTarget),
            SymlinkSpec(File(libexecDir, "git-unpack-objects").absolutePath, gitTarget),
        )
    }

    /** Process env exported once staging succeeds. [GIT_BIN_ENV] is the
     *  canonical `PI_GIT_BIN` path consumed by `pi-vcs`; no credential
     *  variable is exported here. Pure (unit-testable). */
    internal fun environment(filesDir: String): Map<String, String> {
        val files = File(filesDir)
        return linkedMapOf(
            GIT_BIN_ENV to File(File(files, "bin"), "git").absolutePath,
            "GIT_EXEC_PATH" to File(File(files, "libexec"), "git-core").absolutePath,
            "GIT_SSL_CAINFO" to File(File(files, CA_BUNDLE_DIR), CA_BUNDLE_ASSET).absolutePath,
            "GIT_CONFIG_NOSYSTEM" to "1",
            "GIT_TEMPLATE_DIR" to "",
            "GIT_TERMINAL_PROMPT" to "0",
        )
    }

    /** Prepends [prefixes] to an existing PATH value, dropping blanks and
     *  duplicates while preserving order. Pure (unit-testable). */
    internal fun prependPath(existing: String?, prefixes: List<String>): String {
        val entries = LinkedHashSet<String>()
        prefixes.filterTo(entries) { it.isNotBlank() }
        existing
            ?.split(':')
            ?.filterTo(entries) { it.isNotBlank() }
        return entries.joinToString(":")
    }

    private val credentialUrlPattern = Regex("""(https?://)([^/\s@]+)@""")
    private val authorizationHeaderPattern =
        Regex("""(?i)\b((?:proxy-)?authorization\s*:\s*)[^\r\n]+""")
    private val tokenHeaderPattern =
        Regex("""(?i)\b((?:private-token|x-auth-token|x-access-token)\s*:\s*)[^\r\n]+""")
    private val querySecretPattern =
        Regex("""(?i)([?&](?:access_token|private_token|token|auth|key|signature|sig)=)[^&\s'"#]+""")

    /** Masks credentials in URLs, Authorization/token headers, and query
     *  parameters before a diagnostic is logged. Pure (unit-testable). */
    internal fun redactSecrets(text: String): String {
        var redacted = credentialUrlPattern.replace(text) { "${it.groupValues[1]}***@" }
        redacted = authorizationHeaderPattern.replace(redacted) { "${it.groupValues[1]}***" }
        redacted = tokenHeaderPattern.replace(redacted) { "${it.groupValues[1]}***" }
        return querySecretPattern.replace(redacted) { "${it.groupValues[1]}***" }
    }

    @Volatile
    private var done = false

    @Synchronized
    fun provision(context: Context) {
        if (done) return
        val appContext = context.applicationContext
        val files = appContext.filesDir
        val nativeLibraryDir = appContext.applicationInfo.nativeLibraryDir?.takeIf { it.isNotBlank() }
        val result = provisionGit(appContext, files, nativeLibraryDir)
        if (!shouldMarkDone(result)) {
            NativeLog.w("GitProvisioning: staging failed; not marking done, next provision() retries")
            return
        }
        done = true
        when (result) {
            GitBundleResult.INSTALLED ->
                NativeLog.i(
                    "GitProvisioning: ready bin=${File(files, "bin/git").absolutePath} " +
                        "execPath=${File(files, "libexec/git-core").absolutePath}",
                )
            GitBundleResult.ABSENT ->
                NativeLog.i(
                    "GitProvisioning: no bundled native git (libaragent_git.so absent); provisioning is a no-op",
                )
            GitBundleResult.FAILED -> Unit
        }
    }

    private fun provisionGit(
        context: Context,
        files: File,
        nativeLibraryDir: String?,
    ): GitBundleResult {
        if (nativeLibraryDir.isNullOrBlank()) return GitBundleResult.ABSENT
        val nativeGit = File(nativeLibraryDir, GIT_BINARY_NAME)
        val nativeHttps = File(nativeLibraryDir, GIT_HTTPS_NAME)
        val hasGit = nativeGit.isFile
        val hasHttps = nativeHttps.isFile
        if (!hasGit && !hasHttps) return GitBundleResult.ABSENT
        if (!hasGit || !hasHttps) {
            NativeLog.w(
                "GitProvisioning: incomplete native git artifacts " +
                    "(libaragent_git.so=$hasGit, libaragent_git_https.so=$hasHttps)",
            )
            return GitBundleResult.FAILED
        }
        if (!extractCaBundle(context, files)) return GitBundleResult.FAILED
        for (spec in symlinks(files.absolutePath, nativeLibraryDir)) {
            ensureExecutableDir(File(spec.linkPath).parentFile)
            if (!linkRuntime(spec)) return GitBundleResult.FAILED
        }
        for ((name, value) in environment(files.absolutePath)) {
            Os.setenv(name, value, true)
        }
        val binDir = File(files, "bin")
        Os.setenv("PATH", prependPath(Os.getenv("PATH"), listOf(binDir.absolutePath)), true)
        return GitBundleResult.INSTALLED
    }

    private fun extractCaBundle(context: Context, filesDir: File): Boolean {
        val caDir = File(filesDir, CA_BUNDLE_DIR)
        val caBundle = File(caDir, CA_BUNDLE_ASSET)
        val staging = File(caDir, "$CA_BUNDLE_ASSET.extracting")
        if (!caDir.mkdirs() && !caDir.isDirectory) {
            NativeLog.w("GitProvisioning: cannot create ${caDir.absolutePath}")
            return false
        }
        staging.delete()
        val extracted = try {
            context.assets.open(CA_BUNDLE_ASSET).use { input ->
                staging.outputStream().use { output -> input.copyTo(output) }
            }
            staging.length() > 0L
        } catch (_: FileNotFoundException) {
            NativeLog.w("GitProvisioning: missing $CA_BUNDLE_ASSET asset")
            false
        } catch (error: IOException) {
            NativeLog.w(
                "GitProvisioning: failed to extract $CA_BUNDLE_ASSET: " +
                    redactSecrets(error.message ?: error.javaClass.simpleName),
            )
            false
        }
        if (!extracted) {
            staging.delete()
            return false
        }
        val installed = runCatching {
            if (!staging.renameTo(caBundle)) {
                staging.copyTo(caBundle, overwrite = true)
                staging.delete()
            }
            caBundle.isFile && caBundle.length() > 0L
        }.getOrElse { error ->
            NativeLog.w(
                "GitProvisioning: failed to install $CA_BUNDLE_ASSET: " +
                    redactSecrets(error.message ?: error.javaClass.simpleName),
            )
            false
        }
        if (!installed) staging.delete()
        return installed
    }

    private fun linkRuntime(spec: SymlinkSpec): Boolean {
        val link = File(spec.linkPath)
        val target = File(spec.targetPath)
        return runCatching {
            Files.deleteIfExists(link.toPath())
            Os.symlink(target.absolutePath, link.absolutePath)
        }.fold(
            onSuccess = { true },
            onFailure = { error ->
                NativeLog.w(
                    "GitProvisioning: cannot link ${link.absolutePath} -> ${target.absolutePath}: " +
                        redactSecrets(error.message ?: error.javaClass.simpleName),
                )
                false
            },
        )
    }

    private fun ensureExecutableDir(dir: File?) {
        if (dir == null) return
        dir.mkdirs()
        runCatching { Os.chmod(dir.absolutePath, 493) }
    }
}
