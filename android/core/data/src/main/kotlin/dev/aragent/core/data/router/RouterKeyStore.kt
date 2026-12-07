package dev.aragent.core.data.router

import android.content.Context
import android.content.SharedPreferences
import java.security.SecureRandom

/**
 * Per-install loopback credentials. Values live only in app-private
 * SharedPreferences and are never logged or rendered in the router WebView.
 */
class RouterKeyStore(private val preferences: SharedPreferences) {

    val apiKey: String get() = readOrCreate(KEY_API)

    val managementSecret: String get() = readOrCreate(KEY_MANAGEMENT)

    private fun readOrCreate(key: String): String {
        val existing = preferences.getString(key, null)
        if (!existing.isNullOrBlank()) return existing
        val generated = newKey()
        preferences.edit().putString(key, generated).commit()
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
