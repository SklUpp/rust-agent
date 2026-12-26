package dev.aragent.agent

import android.content.Context
import android.util.Log
import androidx.datastore.core.DataStore
import androidx.datastore.core.handlers.ReplaceFileCorruptionHandler
import androidx.datastore.preferences.SharedPreferencesMigration
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.emptyPreferences
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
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
    private val lastSessionStore: DataStore<Preferences>,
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
            Log.w(TAG, "last session read failed")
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
            Log.w(TAG, "last session persist failed")
        }
    }

    companion object {
        internal const val PREFS_LAST_SESSION = "agent_last_session"
        internal const val PREFS_ROUTER_KEYS = "agent_router_keys"
        private const val TAG = "AgentPreferences"

        private val KEY_LAST_SESSION = stringPreferencesKey("last_session_id")
    }
}
