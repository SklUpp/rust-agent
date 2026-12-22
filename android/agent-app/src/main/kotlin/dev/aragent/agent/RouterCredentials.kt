package dev.aragent.agent

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import android.util.Log
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** Per-install loopback router credentials sealed with an Android Keystore key. */
internal class RouterCredentials private constructor(
    private val preferences: android.content.SharedPreferences,
) {
    private val lock = Any()
    private val memory = mutableMapOf<String, String>()

    val apiKey: String get() = synchronized(lock) { readOrCreate(KEY_API) }

    val managementSecret: String get() = synchronized(lock) { readOrCreate(KEY_MANAGEMENT) }

    /** User-entered OpenCode Go plugin key; empty when unset (never auto-generated). */
    val openCodeKey: String get() = synchronized(lock) { readStored(KEY_OPENCODE_GO) }

    fun setOpenCodeKey(value: String) {
        synchronized(lock) {
            val trimmed = value.trim()
            if (trimmed.isEmpty()) {
                memory.remove(KEY_OPENCODE_GO)
                if (!preferences.edit().remove(KEY_OPENCODE_GO).commit()) {
                    Log.w(TAG, "credential clear persist failed")
                }
            } else {
                memory[KEY_OPENCODE_GO] = trimmed
                runCatching { encrypt(trimmed) }.onSuccess { encrypted ->
                    persist(KEY_OPENCODE_GO, encrypted)
                }
            }
        }
    }

    private fun readOrCreate(key: String): String {
        memory[key]?.let { return it }
        preferences.getString(key, null)?.let { stored ->
            decrypt(stored)?.takeIf { it.isNotBlank() }?.let { plain ->
                memory[key] = plain
                return plain
            }
        }
        val generated = newKey()
        memory[key] = generated
        runCatching { encrypt(generated) }.onSuccess { encrypted ->
            persist(key, encrypted)
        }
        return generated
    }

    private fun persist(key: String, encrypted: String) {
        if (!preferences.edit().putString(key, encrypted).commit()) {
            Log.w(TAG, "credential persist failed for $key")
        }
    }
    private fun readStored(key: String): String {
        memory[key]?.let { return it }
        val stored = preferences.getString(key, null) ?: return ""
        val plain = decrypt(stored)?.takeIf { it.isNotBlank() } ?: return ""
        memory[key] = plain
        return plain
    }


    companion object {
        private const val PREFERENCES = "agent_router_keys"
        private const val KEY_API = "api_key"
        private const val KEY_MANAGEMENT = "management_secret"
        private const val KEY_OPENCODE_GO = "opencode_go_key"
        private const val TAG = "RouterCredentials"
        private const val KEYSTORE = "AndroidKeyStore"
        private const val ALIAS = "aragent_router_keys"
        private const val TRANSFORMATION = "AES/GCM/NoPadding"

        @Volatile
        private var instance: RouterCredentials? = null

        fun from(context: Context): RouterCredentials =
            instance ?: synchronized(this) {
                instance ?: RouterCredentials(
                    context.applicationContext.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE),
                ).also { instance = it }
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
