package dev.aragent.agent

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import android.util.Log
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.stringPreferencesKey
import java.io.IOException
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
 * Per-install loopback router credentials sealed with an Android Keystore
 * key. The [store] holds only `iv:ciphertext` blobs (never plaintext)
 * and is accessed only from the UI process via [AgentPreferences];
 * every operation is suspending so no Keystore/DataStore work runs on
 * the main thread. Plaintexts are cached in memory under [mutex].
 */
internal class RouterCredentials(
    private val store: DataStore<Preferences>,
) {
    private val mutex = Mutex()
    private val memory = mutableMapOf<String, String>()

    suspend fun apiKey(): String = mutex.withLock { readOrCreateLocked(KEY_API) }

    suspend fun managementSecret(): String = mutex.withLock { readOrCreateLocked(KEY_MANAGEMENT) }

    /** User-entered OpenCode Go plugin key; empty when unset (never auto-generated). */
    suspend fun openCodeKey(): String = mutex.withLock { readStoredLocked(KEY_OPENCODE_GO) }

    suspend fun setOpenCodeKey(value: String) {
        mutex.withLock {
            val trimmed = value.trim()
            if (trimmed.isEmpty()) {
                try {
                    store.edit { it.remove(KEY_OPENCODE_GO) }
                } catch (error: IOException) {
                    Log.w(TAG, "credential clear persist failed")
                }
                memory.remove(KEY_OPENCODE_GO.name)
            } else {
                runCatching { encrypt(trimmed) }.onSuccess { encrypted ->
                    persistLocked(KEY_OPENCODE_GO, encrypted)
                }
                memory[KEY_OPENCODE_GO.name] = trimmed
            }
        }
    }

    private suspend fun readOrCreateLocked(key: Preferences.Key<String>): String {
        memory[key.name]?.let { return it }
        readStoredPreferences()?.get(key)?.let { stored ->
            decrypt(stored)?.takeIf { it.isNotBlank() }?.let { plain ->
                memory[key.name] = plain
                return plain
            }
        }
        val generated = newKey()
        runCatching { encrypt(generated) }.onSuccess { encrypted ->
            persistLocked(key, encrypted)
        }
        memory[key.name] = generated
        return generated
    }

    private suspend fun persistLocked(key: Preferences.Key<String>, encrypted: String) {
        try {
            store.edit { it[key] = encrypted }
        } catch (error: IOException) {
            Log.w(TAG, "credential persist failed for ${key.name}")
        }
    }

    private suspend fun readStoredPreferences(): Preferences? =
        try {
            store.data.first()
        } catch (error: CancellationException) {
            throw error
        } catch (error: IOException) {
            Log.w(TAG, "credential read failed")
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
        private const val TAG = "RouterCredentials"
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
