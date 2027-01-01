package dev.aragent.agent

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.security.keystore.ProviderException
import android.util.Base64
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.stringPreferencesKey
import dev.aragent.core.diagnostics.DiagLog
import java.io.IOException
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/**
 * Per-install loopback router credentials. The loopback-generated
 * [api_key]/[management_secret] keys are stored as plaintext in the
 * app-private [store] only (local-only credentials regenerated on
 * router start; no Keystore cost on the hot path) and accessed only
 * from the UI process via [AgentPreferences]; every operation is
 * suspending so no DataStore work runs on the main thread.
 * Plaintexts are cached in memory under [mutex].
 *
 * Only the user-entered [KEY_OPENCODE_GO] key stays sealed with an
 * Android Keystore AES-GCM key: the [store] then holds only an
 * `iv:ciphertext` blob for that key (never plaintext).
 */
internal class RouterCredentials(
    private val store: DataStore<Preferences>,
) {
    private val mutex = Mutex()
    private val memory = mutableMapOf<String, String>()

    suspend fun apiKey(): String = mutex.withLock { readOrCreatePlaintextLocked(KEY_API) }

    suspend fun managementSecret(): String = mutex.withLock { readOrCreatePlaintextLocked(KEY_MANAGEMENT) }

    /** User-entered OpenCode Go plugin key; empty when unset (never auto-generated). */
    suspend fun openCodeKey(): String = mutex.withLock { readStoredLocked(KEY_OPENCODE_GO) }

    /**
     * Persists (or clears) the OpenCode key. Failures (Keystore seal or
     * DataStore persist) are logged without key material and rethrown
     * so the caller can surface the error instead of reporting a
     * false "saved"; the in-memory cache is only updated after the
     * store write succeeds.
     */
    suspend fun setOpenCodeKey(value: String) {
        mutex.withLock {
            val trimmed = value.trim()
            if (trimmed.isEmpty()) {
                clearOpenCodeKeyLocked()
            } else {
                persistOpenCodeKeyLocked(sealOpenCodeKey(trimmed), trimmed)
            }
        }
    }

    private suspend fun clearOpenCodeKeyLocked() {
        try {
            store.edit { it.remove(KEY_OPENCODE_GO) }
        } catch (error: IOException) {
            DiagLog.w(
                "credentials",
                "credential_clear_persist_failed",
                "credential clear persist failed",
                mapOf("err" to error.javaClass.simpleName),
                error,
            )
            throw error
        }
        memory.remove(KEY_OPENCODE_GO.name)
    }

    private fun sealOpenCodeKey(trimmed: String): String =
        try {
            encrypt(trimmed)
        } catch (error: GeneralSecurityException) {
            DiagLog.e(
                "credentials",
                "opencode_key_encrypt_failed",
                "OpenCode key seal failed",
                mapOf("err" to error.javaClass.simpleName),
                error,
            )
            throw error
        } catch (error: ProviderException) {
            DiagLog.e(
                "credentials",
                "opencode_key_encrypt_failed",
                "OpenCode key seal failed",
                mapOf("err" to error.javaClass.simpleName),
                error,
            )
            throw error
        } catch (error: SecurityException) {
            DiagLog.e(
                "credentials",
                "opencode_key_encrypt_failed",
                "OpenCode key seal failed",
                mapOf("err" to error.javaClass.simpleName),
                error,
            )
            throw error
        }

    private suspend fun persistOpenCodeKeyLocked(encrypted: String, trimmed: String) {
        try {
            store.edit { it[KEY_OPENCODE_GO] = encrypted }
        } catch (error: IOException) {
            DiagLog.w(
                "credentials",
                "credential_persist_failed",
                "credential persist failed for ${KEY_OPENCODE_GO.name}",
                mapOf("err" to error.javaClass.simpleName),
                error,
            )
            throw error
        }
        memory[KEY_OPENCODE_GO.name] = trimmed
    }

    /**
     * Reads (or generates) a loopback key stored as plaintext.
     * Legacy installs sealed these keys too (`iv:ciphertext` blobs);
     * such a value is detected by the `:` separator, decrypted once,
     * and rewritten as plaintext so an upgrade keeps the same key
     * instead of rotating it. Generated keys are 64-char hex and
     * never contain `:`, so the discriminator cannot misfire on a
     * plaintext value. A legacy blob that no longer decrypts (lost
     * Keystore entry, corruption) falls through to regeneration —
     * safe here because the router config is rebuilt on every start.
     */
    private suspend fun readOrCreatePlaintextLocked(key: Preferences.Key<String>): String {
        memory[key.name]?.let { return it }
        readStoredPreferences()?.get(key)?.takeIf { it.isNotBlank() }?.let { stored ->
            val plain = if (stored.contains(':')) {
                decrypt(stored)?.takeIf { it.isNotBlank() }
            } else {
                stored
            }
            if (plain != null) {
                if (stored != plain) {
                    persistLocked(key, plain)
                }
                memory[key.name] = plain
                return plain
            }
        }
        val generated = newKey()
        persistLocked(key, generated)
        memory[key.name] = generated
        return generated
    }

    private suspend fun persistLocked(key: Preferences.Key<String>, value: String) {
        try {
            store.edit { it[key] = value }
        } catch (error: IOException) {
            DiagLog.w(
                "credentials",
                "credential_persist_failed",
                "credential persist failed for ${key.name}",
                mapOf("err" to error.javaClass.simpleName),
                error,
            )
        }
    }

    private suspend fun readStoredPreferences(): Preferences? =
        try {
            store.data.first()
        } catch (error: CancellationException) {
            throw error
        } catch (error: IOException) {
            DiagLog.w(
                "credentials",
                "credential_read_failed",
                "credential read failed",
                mapOf("err" to error.javaClass.simpleName),
                error,
            )
            null
        }

    private suspend fun readStoredLocked(key: Preferences.Key<String>): String {
        memory[key.name]?.let { return it }
        val stored = readStoredPreferences()?.get(key) ?: return ""
        val plain = decrypt(stored)?.takeIf { it.isNotBlank() } ?: return ""
        memory[key.name] = plain
        return plain
    }

    companion object {
        private val KEY_API = stringPreferencesKey("api_key")
        private val KEY_MANAGEMENT = stringPreferencesKey("management_secret")
        private val KEY_OPENCODE_GO = stringPreferencesKey("opencode_go_key")
        private const val KEYSTORE = "AndroidKeyStore"
        private const val ALIAS = "aragent_router_keys"
        private const val TRANSFORMATION = "AES/GCM/NoPadding"

        @Volatile
        private var instance: RouterCredentials? = null

        fun from(store: DataStore<Preferences>): RouterCredentials =
            instance ?: synchronized(this) {
                instance ?: RouterCredentials(store).also { instance = it }
            }

        fun newKey(random: SecureRandom = SecureRandom()): String {
            val bytes = ByteArray(32)
            random.nextBytes(bytes)
            val hex = CharArray(bytes.size * 2)
            val digits = "0123456789abcdef"
            bytes.forEachIndexed { index, byte ->
                val value = byte.toInt() and 0xFF
                hex[index * 2] = digits[value ushr 4]
                hex[index * 2 + 1] = digits[value and 0x0F]
            }
            return String(hex)
        }
    }

    private fun encrypt(plaintext: String): String {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        val iv = Base64.encodeToString(cipher.iv, Base64.NO_WRAP)
        val encrypted = Base64.encodeToString(
            cipher.doFinal(plaintext.toByteArray(Charsets.UTF_8)),
            Base64.NO_WRAP,
        )
        return "$iv:$encrypted"
    }

    private fun decrypt(stored: String): String? = runCatching {
        val separator = stored.indexOf(':')
        if (separator <= 0) return@runCatching null
        val iv = Base64.decode(stored.substring(0, separator), Base64.NO_WRAP)
        val encrypted = Base64.decode(stored.substring(separator + 1), Base64.NO_WRAP)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, iv))
        String(cipher.doFinal(encrypted), Charsets.UTF_8)
    }.getOrNull()

    private fun key(): SecretKey {
        val keyStore = KeyStore.getInstance(KEYSTORE).apply { load(null) }
        (keyStore.getEntry(ALIAS, null) as? KeyStore.SecretKeyEntry)?.let { return it.secretKey }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE)
        generator.init(
            KeyGenParameterSpec.Builder(
                ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .setRandomizedEncryptionRequired(true)
                .build(),
        )
        return generator.generateKey()
    }
}
