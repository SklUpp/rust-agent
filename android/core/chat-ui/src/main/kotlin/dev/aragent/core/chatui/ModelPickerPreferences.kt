package dev.aragent.core.chatui

import android.content.Context
import androidx.datastore.core.DataStore
import androidx.datastore.core.handlers.ReplaceFileCorruptionHandler
import androidx.datastore.preferences.SharedPreferencesMigration
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.emptyPreferences
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.core.stringSetPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import kotlinx.coroutines.flow.first

internal val MODEL_PICKER_KEY_FAVORITES = stringSetPreferencesKey("favorites")
internal val MODEL_PICKER_KEY_RECENTS = stringPreferencesKey("recents")

/**
 * DataStore-backed model-picker preferences, accessed ONLY from the UI
 * process. DataStore is single-process: service processes must never
 * read this store. Migrates the legacy `model_picker` SharedPreferences
 * file exactly once via [SharedPreferencesMigration].
 */
private val Context.modelPickerDataStore: DataStore<Preferences> by preferencesDataStore(
    name = MODEL_PICKER_PREFS,
    corruptionHandler = ReplaceFileCorruptionHandler { emptyPreferences() },
    produceMigrations = { context ->
        listOf(SharedPreferencesMigration(context, MODEL_PICKER_PREFS))
    },
)

internal class ModelPickerPreferences(
    private val dataStore: DataStore<Preferences>,
) {
    constructor(context: Context) : this(context.applicationContext.modelPickerDataStore)

    suspend fun load(): Pair<Set<String>, List<String>> {
        val preferences = dataStore.data.first()
        return preferences[MODEL_PICKER_KEY_FAVORITES].orEmpty() to
            decodeModelIds(preferences[MODEL_PICKER_KEY_RECENTS])
    }

    suspend fun saveFavorites(favorites: Set<String>) {
        dataStore.edit { it[MODEL_PICKER_KEY_FAVORITES] = favorites }
    }

    suspend fun saveRecents(recents: List<String>) {
        dataStore.edit { it[MODEL_PICKER_KEY_RECENTS] = encodeModelIds(recents) }
    }
}
