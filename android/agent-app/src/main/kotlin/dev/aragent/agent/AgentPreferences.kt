package dev.aragent.agent

import android.content.Context
import androidx.datastore.core.DataStore
import androidx.datastore.core.handlers.ReplaceFileCorruptionHandler
import androidx.datastore.preferences.SharedPreferencesMigration
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.emptyPreferences
import androidx.datastore.preferences.core.longPreferencesKey
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import dev.aragent.core.chatui.normalizeCustomThinkingLevel
import dev.aragent.core.diagnostics.DiagLog
import java.io.IOException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.first

/**
 * DataStore-backed agent-app preferences, accessed ONLY from the UI
 * process. DataStore is single-process: the `:server` (`AgentService`)
 * and `:router` (`RouterService`) processes must never construct this
 * type or read these stores. Each store migrates its legacy
 * SharedPreferences file exactly once via [SharedPreferencesMigration].
 */
private val Context.agentLastSessionDataStore: DataStore<Preferences> by preferencesDataStore(
    name = AgentPreferences.PREFS_LAST_SESSION,
    corruptionHandler = ReplaceFileCorruptionHandler { emptyPreferences() },
    produceMigrations = { context ->
        listOf(SharedPreferencesMigration(context, AgentPreferences.PREFS_LAST_SESSION))
    },
)

private val Context.agentRouterKeysDataStore: DataStore<Preferences> by preferencesDataStore(
    name = AgentPreferences.PREFS_ROUTER_KEYS,
    corruptionHandler = ReplaceFileCorruptionHandler { emptyPreferences() },
    produceMigrations = { context ->
        listOf(SharedPreferencesMigration(context, AgentPreferences.PREFS_ROUTER_KEYS))
    },
)

internal class AgentPreferences(
    // internal (not private) so the migration extensions below in
    // this file can reach the store; no other module sees it.
    internal val lastSessionStore: DataStore<Preferences>,
    /** Encrypted router credential blobs only; see [RouterCredentials]. */
    val routerKeysStore: DataStore<Preferences>,
) {
    constructor(context: Context) : this(
        context.applicationContext.agentLastSessionDataStore,
        context.applicationContext.agentRouterKeysDataStore,
    )

    suspend fun lastOpenedSessionId(): String? =
        try {
            lastSessionStore.data.first()[KEY_LAST_SESSION]?.takeIf { it.isNotBlank() }
        } catch (error: CancellationException) {
            throw error
        } catch (error: IOException) {
            DiagLog.w(
                "preferences",
                "last_session_read_failed",
                "last session read failed",
                mapOf("err" to error.javaClass.simpleName, "msg" to error.message.orEmpty()),
                error,
            )
            null
        }

    suspend fun setLastOpenedSessionId(id: String?) {
        try {
            lastSessionStore.edit { preferences ->
                if (id.isNullOrBlank()) {
                    preferences.remove(KEY_LAST_SESSION)
                } else {
                    preferences[KEY_LAST_SESSION] = id
                }
            }
        } catch (error: CancellationException) {
            throw error
        } catch (error: IOException) {
            DiagLog.w(
                "preferences",
                "last_session_persist_failed",
                "last session persist failed",
                mapOf("err" to error.javaClass.simpleName, "msg" to error.message.orEmpty()),
                error,
            )
        }
    }

    suspend fun verboseUntilEpochMs(): Long =
        try {
            lastSessionStore.data.first()[KEY_VERBOSE_UNTIL] ?: 0L
        } catch (error: CancellationException) {
            throw error
        } catch (error: IOException) {
            DiagLog.w(
                "preferences",
                "verbose_until_read_failed",
                "verbose log deadline read failed",
                mapOf("err" to error.javaClass.simpleName, "msg" to error.message.orEmpty()),
                error,
            )
            0L
        }

    suspend fun setVerboseUntilEpochMs(epochMs: Long) {
        try {
            lastSessionStore.edit { preferences ->
                if (epochMs <= 0L) {
                    preferences.remove(KEY_VERBOSE_UNTIL)
                } else {
                    preferences[KEY_VERBOSE_UNTIL] = epochMs
                }
            }
        } catch (error: CancellationException) {
            throw error
        } catch (error: IOException) {
            DiagLog.w(
                "preferences",
                "verbose_until_persist_failed",
                "verbose log deadline persist failed",
                mapOf("err" to error.javaClass.simpleName, "msg" to error.message.orEmpty()),
                error,
            )
        }
    }

    /** Persisted appearance theme mode: only `dark` (AMOLED) and
     *  `light` exist (owner); legacy values normalize to `dark`. */
    suspend fun themeMode(): String =
        try {
            val stored = lastSessionStore.data.first()[KEY_THEME_MODE]
            if (stored == "light") "light" else "dark"
        } catch (error: CancellationException) {
            throw error
        } catch (error: IOException) {
            DiagLog.w(
                "preferences",
                "theme_mode_read_failed",
                "theme mode read failed",
                mapOf("err" to error.javaClass.simpleName, "msg" to error.message.orEmpty()),
                error,
            )
            "dark"
        }

    suspend fun setThemeMode(mode: String) {
        try {
            lastSessionStore.edit { preferences ->
                preferences[KEY_THEME_MODE] = if (mode == "light") "light" else "dark"
            }
        } catch (error: CancellationException) {
            throw error
        } catch (error: IOException) {
            DiagLog.w(
                "preferences",
                "theme_mode_persist_failed",
                "theme mode persist failed",
                mapOf("err" to error.javaClass.simpleName, "msg" to error.message.orEmpty()),
                error,
            )
        }
    }

    /** Persisted permission mode wire name; unknown values read
     *  back as the `yolo` default. */
    suspend fun permissionMode(): String =
        try {
            val stored = lastSessionStore.data.first()[KEY_PERMISSION_MODE]
            if (stored in PERMISSION_MODES) stored.orEmpty() else "yolo"
        } catch (error: CancellationException) {
            throw error
        } catch (error: IOException) {
            DiagLog.w(
                "preferences",
                "permission_mode_read_failed",
                "permission mode read failed",
                mapOf("err" to error.javaClass.simpleName, "msg" to error.message.orEmpty()),
                error,
            )
            "yolo"
        }

    suspend fun setPermissionMode(mode: String) {
        try {
            lastSessionStore.edit { preferences ->
                preferences[KEY_PERMISSION_MODE] = if (mode in PERMISSION_MODES) mode else "yolo"
            }
        } catch (error: CancellationException) {
            throw error
        } catch (error: IOException) {
            DiagLog.w(
                "preferences",
                "permission_mode_persist_failed",
                "permission mode persist failed",
                mapOf("err" to error.javaClass.simpleName, "msg" to error.message.orEmpty()),
                error,
            )
        }
    }

    /** Persisted free-form thinking level (forwarded verbatim to
     *  the router as `reasoning_effort`); null when unset. */
    suspend fun customThinkingLevel(): String? =
        try {
            normalizeCustomThinkingLevel(
                lastSessionStore.data.first()[KEY_CUSTOM_THINKING],
            )
        } catch (error: CancellationException) {
            throw error
        } catch (error: IOException) {
            DiagLog.w(
                "preferences",
                "custom_thinking_read_failed",
                "custom thinking level read failed",
                mapOf("err" to error.javaClass.simpleName, "msg" to error.message.orEmpty()),
                error,
            )
            null
        }

    suspend fun setCustomThinkingLevel(level: String?) {
        try {
            lastSessionStore.edit { preferences ->
                val normalized = normalizeCustomThinkingLevel(level)
                if (normalized.isNullOrEmpty()) {
                    preferences.remove(KEY_CUSTOM_THINKING)
                } else {
                    preferences[KEY_CUSTOM_THINKING] = normalized
                }
            }
        } catch (error: CancellationException) {
            throw error
        } catch (error: IOException) {
            DiagLog.w(
                "preferences",
                "custom_thinking_persist_failed",
                "custom thinking level persist failed",
                mapOf("err" to error.javaClass.simpleName, "msg" to error.message.orEmpty()),
                error,
            )
        }
    }

    companion object {
        internal const val PREFS_LAST_SESSION = "agent_last_session"
        internal const val PREFS_ROUTER_KEYS = "agent_router_keys"

        private val KEY_LAST_SESSION = stringPreferencesKey("last_session_id")
        private val KEY_VERBOSE_UNTIL = longPreferencesKey("verbose_until_epoch_ms")
        private val KEY_THEME_MODE = stringPreferencesKey("theme_mode")
        // internal: the migration extensions in this file read it.
        internal val KEY_PERMISSION_MODE = stringPreferencesKey("permission_mode")
        private val KEY_CUSTOM_THINKING = stringPreferencesKey("custom_thinking_level")

        /** Permission-mode wire names shared with the engine. */
        internal val PERMISSION_MODES: Set<String> =
            setOf("yolo", "accept", "prompt", "readonly")
    }
}

/** Raw stored permission-mode value (null when never persisted
 *  by the legacy prefs flow). Used by the one-time migration
 *  into `config.toml`; after it succeeds the key is cleared
 *  and `config.toml` is the source of truth. Extensions (not
 *  members) so the prefs class keeps its established API size;
 *  the migration is a host concern, not prefs behavior. */
internal suspend fun AgentPreferences.permissionModeStored(): String? =
    try {
        lastSessionStore.data.first()[AgentPreferences.KEY_PERMISSION_MODE]
    } catch (error: CancellationException) {
        throw error
    } catch (error: IOException) {
        DiagLog.w(
            "preferences",
            "permission_mode_read_failed",
            "permission mode read failed",
            mapOf("err" to error.javaClass.simpleName, "msg" to error.message.orEmpty()),
            error,
        )
        null
    }

/** Clears the legacy permission-mode key after a successful
 *  migration into `config.toml`. */
internal suspend fun AgentPreferences.clearPermissionMode() {
    try {
        lastSessionStore.edit { preferences ->
            preferences.remove(AgentPreferences.KEY_PERMISSION_MODE)
        }
    } catch (error: CancellationException) {
        throw error
    } catch (error: IOException) {
        DiagLog.w(
            "preferences",
            "permission_mode_persist_failed",
            "permission mode clear failed",
            mapOf("err" to error.javaClass.simpleName, "msg" to error.message.orEmpty()),
            error,
        )
    }
}
