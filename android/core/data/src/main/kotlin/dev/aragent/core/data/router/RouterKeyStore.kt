package dev.aragent.core.data.router

import android.content.Context
import android.content.SharedPreferences
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import dev.aragent.core.data.log.AragentLog
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey

/**
 * Per-install loopback credentials. Values are AES-GCM encrypted with an
 * Android Keystore key before touching app-private SharedPreferences; plaintext
 * is never logged or rendered in the router WebView.
 */
class RouterKeyStore(
    private val preferences: SharedPreferences,
    private val cipher: KeyCipher = AndroidKeyCipher(),
) {
    private val lock = Any()
    private val memory = mutableMapOf<String, String>()

    val apiKey: String get() = synchronized(lock) { readOrCreate(KEY_API) }

    val managementSecret: String get() = synchronized(lock) { readOrCreate(KEY_MANAGEMENT) }

    private fun readOrCreate(key: String): String {
        memory[key]?.let { return it }
        preferences.getString(key, null)?.let { stored ->
            // One retry: a cold-start KeyStore/decrypt hiccup must not
            // silently rotate credentials against a live router/panel
            // session (re-auth after process death, user QA).
            val decrypted = cipher.decrypt(stored)?.takeIf { it.isNotBlank() }
                ?: cipher.decrypt(stored)?.takeIf { it.isNotBlank() }
            if (decrypted != null) {
                memory[key] = decrypted
                return decrypted
            }
            AragentLog.w(AragentLog.TAG_REPO, "RouterKeyStore failed to decrypt $key; regenerating")
        }
        val generated = newKey()
        memory[key] = generated
        runCatching { cipher.encrypt(generated) }
            .onSuccess { encrypted ->
                // commit(), not apply(): an async write lost to process
                // death leaves the next start regenerating yet another
                // secret while the router config already holds this one.
                val persisted = preferences.edit().putString(key, encrypted).commit()
                if (persisted) {
                    AragentLog.i(AragentLog.TAG_REPO, "RouterKeyStore persisted $key")
                } else {
                    AragentLog.e(AragentLog.TAG_REPO, "RouterKeyStore commit failed for $key")
                }
            }
            .onFailure { AragentLog.e(AragentLog.TAG_REPO, "RouterKeyStore failed to encrypt $key", it) }
        return generated
    }

    companion object {
        private const val PREFERENCES = "router_keys"
        private const val KEY_API = "api_key"
        private const val KEY_MANAGEMENT = "management_secret"

        fun from(context: Context): RouterKeyStore =
            RouterKeyStore(context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE))

        /** 32 random bytes as lowercase hex (64 chars). */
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
}

/** Small seam so the store can be faked in tests if needed. */
interface KeyCipher {
    fun encrypt(plaintext: String): String
    fun decrypt(stored: String): String?
}

private class AndroidKeyCipher : KeyCipher {
    override fun encrypt(plaintext: String): String {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        val iv = Base64.encodeToString(cipher.iv, Base64.NO_WRAP)
        val encrypted = Base64.encodeToString(
            cipher.doFinal(plaintext.toByteArray(Charsets.UTF_8)),
            Base64.NO_WRAP,
        )
        return "$iv:$encrypted"
    }

    override fun decrypt(stored: String): String? = runCatching {
        val separator = stored.indexOf(':')
        if (separator <= 0) return@runCatching null
        val iv = Base64.decode(stored.substring(0, separator), Base64.NO_WRAP)
        val encrypted = Base64.decode(stored.substring(separator + 1), Base64.NO_WRAP)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key(), javax.crypto.spec.GCMParameterSpec(128, iv))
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

    private companion object {
        const val KEYSTORE = "AndroidKeyStore"
        const val ALIAS = "aragent_router_keys"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
    }
}
