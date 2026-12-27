package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class GitProvisioningTest {

    @Test
    fun installedNativeGitLatchesDone() {
        assertTrue(GitProvisioning.shouldMarkDone(GitProvisioning.GitBundleResult.INSTALLED))
    }

    @Test
    fun absentNativeGitLatchesAsNoOp() {
        assertTrue(GitProvisioning.shouldMarkDone(GitProvisioning.GitBundleResult.ABSENT))
    }

    @Test
    fun failedStagingNeverLatchesDone() {
        assertFalse(GitProvisioning.shouldMarkDone(GitProvisioning.GitBundleResult.FAILED))
    }

    @Test
    fun symlinksExposeGitAndRemoteHelperBinaries() {
        val files = "/data/user/0/dev.aragent.agent/files"
        val nativeLib = "/data/app/dev.aragent.agent/lib/arm64"
        val links = GitProvisioning.symlinks(files, nativeLib)
        assertEquals(13, links.size)
        assertEquals(
            mapOf(
                "$files/bin/git" to "$nativeLib/libaragent_git.so",
                "$files/bin/git-upload-pack" to "$nativeLib/libaragent_git.so",
                "$files/bin/git-receive-pack" to "$nativeLib/libaragent_git.so",
                "$files/bin/git-pack-objects" to "$nativeLib/libaragent_git.so",
                "$files/bin/git-index-pack" to "$nativeLib/libaragent_git.so",
                "$files/bin/git-unpack-objects" to "$nativeLib/libaragent_git.so",
                "$files/libexec/git-core/git-remote-http" to "$nativeLib/libaragent_git_https.so",
                "$files/libexec/git-core/git-remote-https" to "$nativeLib/libaragent_git_https.so",
                "$files/libexec/git-core/git-upload-pack" to "$nativeLib/libaragent_git.so",
                "$files/libexec/git-core/git-receive-pack" to "$nativeLib/libaragent_git.so",
                "$files/libexec/git-core/git-pack-objects" to "$nativeLib/libaragent_git.so",
                "$files/libexec/git-core/git-index-pack" to "$nativeLib/libaragent_git.so",
                "$files/libexec/git-core/git-unpack-objects" to "$nativeLib/libaragent_git.so",
            ),
            links.associate { it.linkPath to it.targetPath },
        )
    }

    @Test
    fun environmentExportsBundledPathsAndHardenedFlags() {
        val files = "/data/user/0/dev.aragent.agent/files"
        val env = GitProvisioning.environment(files)
        assertEquals("$files/bin/git", env["PI_GIT_BIN"])
        assertEquals("$files/libexec/git-core", env["GIT_EXEC_PATH"])
        assertEquals("$files/ssl/cacert.pem", env["GIT_SSL_CAINFO"])
        assertEquals("1", env["GIT_CONFIG_NOSYSTEM"])
        assertEquals("", env["GIT_TEMPLATE_DIR"])
        assertEquals("0", env["GIT_TERMINAL_PROMPT"])
        assertEquals(6, env.size)
        assertTrue(env.keys.none { it.contains("TOKEN", ignoreCase = true) || it.contains("PASS", ignoreCase = true) })
        assertTrue(env.values.none { it.contains("ghp_") || it.contains("Bearer ") })
    }

    @Test
    fun prependPathKeepsOrderAndDropsBlanksAndDuplicates() {
        assertEquals(
            "/files/bin:/system/bin:/vendor/bin",
            GitProvisioning.prependPath(
                "/system/bin:/vendor/bin",
                listOf("/files/bin", " ", "/vendor/bin"),
            ),
        )
        assertEquals("/files/bin", GitProvisioning.prependPath(null, listOf("/files/bin")))
        assertEquals("/files/bin", GitProvisioning.prependPath("", listOf("/files/bin", "")))
    }

    @Test
    fun redactSecretsMasksCredentialsHeadersAndQueryTokens() {
        val raw = listOf(
            "fatal: unable to access 'https://x-access-token:ghp_secret@github.com/org/repo.git/'",
            "Authorization: Basic dXNlcjpwYXNz",
            "http.extraHeader=Authorization: Bearer eyJsecret",
            "https://example.test/repo?access_token=tok123&ref=main",
            "PRIVATE-TOKEN: glpat-secret",
        ).joinToString("\n")
        val redacted = GitProvisioning.redactSecrets(raw)
        for (secret in listOf("ghp_secret", "dXNlcjpwYXNz", "eyJsecret", "tok123", "glpat-secret")) {
            assertFalse("secret leaked: $secret", redacted.contains(secret))
        }
        assertTrue(redacted.contains("https://***@github.com/org/repo.git/"))
        assertTrue(redacted.contains("Authorization: ***"))
        assertTrue(redacted.contains("access_token=***&ref=main"))
        assertEquals(
            "https://github.com/org/repo.git/",
            GitProvisioning.redactSecrets("https://github.com/org/repo.git/"),
        )
    }
}
