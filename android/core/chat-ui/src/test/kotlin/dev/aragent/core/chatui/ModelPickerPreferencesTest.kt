package dev.aragent.core.chatui

import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.emptyPreferences
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Test

class ModelPickerPreferencesTest {

    @Test
    fun loadDefaultsToEmptyWhenUnset() = runBlocking {
        val preferences = ModelPickerPreferences(FakePreferencesDataStore())

        assertEquals(emptySet<String>() to emptyList<String>(), preferences.load())
    }

    @Test
    fun favoritesAndRecentsRoundTripThroughStoreKeys() = runBlocking {
        val store = FakePreferencesDataStore()
        val preferences = ModelPickerPreferences(store)

        preferences.saveFavorites(setOf("model-a", "model-b"))
        preferences.saveRecents(listOf("model-b", "model-a"))

        assertEquals(
            setOf("model-a", "model-b") to listOf("model-b", "model-a"),
            preferences.load(),
        )
        assertEquals(
            setOf("model-a", "model-b"),
            store.data.first()[MODEL_PICKER_KEY_FAVORITES],
        )
        assertEquals(
            "model-b\nmodel-a",
            store.data.first()[MODEL_PICKER_KEY_RECENTS],
        )
    }
}

/** In-memory [DataStore] fake for pure JVM preference tests. */
private class FakePreferencesDataStore(
    initial: Preferences = emptyPreferences(),
) : DataStore<Preferences> {
    private val state = MutableStateFlow(initial)

    override val data: Flow<Preferences> = state

    override suspend fun updateData(
        transform: suspend (t: Preferences) -> Preferences,
    ): Preferences {
        val updated = transform(state.value)
        state.value = updated
        return updated
    }
}
