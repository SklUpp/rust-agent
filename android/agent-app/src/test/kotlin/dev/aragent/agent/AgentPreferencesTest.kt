package dev.aragent.agent

import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.emptyPreferences
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.core.toMutablePreferences
import androidx.datastore.preferences.core.toPreferences
import java.security.SecureRandom
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AgentPreferencesTest {

    private val lastSessionKey = stringPreferencesKey("last_session_id")

    @Test
    fun lastSessionRoundTripsNonBlankId() = runTest {
        val lastSessionStore = FakePreferencesDataStore()
        val preferences = AgentPreferences(lastSessionStore, FakePreferencesDataStore())

        preferences.setLastOpenedSessionId("session-42")

        assertEquals("session-42", preferences.lastOpenedSessionId())
        assertEquals("session-42", lastSessionStore.data.first()[lastSessionKey])
    }

    @Test
    fun blankAndNullClearLastSession() = runTest {
        val lastSessionStore = FakePreferencesDataStore()
        val preferences = AgentPreferences(lastSessionStore, FakePreferencesDataStore())

        preferences.setLastOpenedSessionId("session-42")
        preferences.setLastOpenedSessionId("  ")
        assertNull(preferences.lastOpenedSessionId())
        assertNull(lastSessionStore.data.first()[lastSessionKey])

        preferences.setLastOpenedSessionId("session-42")
        preferences.setLastOpenedSessionId(null)
        assertNull(preferences.lastOpenedSessionId())
        assertNull(lastSessionStore.data.first()[lastSessionKey])
    }

    @Test
    fun blankStoredLastSessionReadsAsNull() = runTest {
        val seeded = emptyPreferences().toMutablePreferences().apply {
            this[lastSessionKey] = " "
        }.toPreferences()
        val preferences = AgentPreferences(
            FakePreferencesDataStore(seeded),
            FakePreferencesDataStore(),
        )

        assertNull(preferences.lastOpenedSessionId())
    }

    @Test
    fun routerKeysStoreKeepsEncryptedBlobVerbatim() = runTest {
        val routerKeysStore = FakePreferencesDataStore()
        val preferences = AgentPreferences(FakePreferencesDataStore(), routerKeysStore)
        val managementKey = stringPreferencesKey("management_secret")

        preferences.routerKeysStore.edit { it[managementKey] = "iv-value:cipher-value" }

        assertEquals("iv-value:cipher-value", routerKeysStore.data.first()[managementKey])
    }

    @Test
    fun newKeyEncodesRandomBytesAsLowercaseHex() {
        val sequential = object : SecureRandom() {
            override fun nextBytes(bytes: ByteArray) {
                bytes.indices.forEach { bytes[it] = it.toByte() }
            }
        }

        assertEquals(
            "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            RouterCredentials.newKey(sequential),
        )
    }

    @Test
    fun openCodeKeyIsEmptyWhenUnsetAndClearsByBlank() = runTest {
        val store = FakePreferencesDataStore()
        val key = stringPreferencesKey("opencode_go_key")
        store.edit { it[key] = "iv-value:cipher-value" }
        val credentials = RouterCredentials(store)

        credentials.setOpenCodeKey("   ")

        assertNull(store.data.first()[key])
        assertEquals("", credentials.openCodeKey())
    }

    @Test
    fun undecryptableStoredApiKeyIsRegeneratedInMemoryOnly() = runTest {
        val store = FakePreferencesDataStore()
        val key = stringPreferencesKey("api_key")
        store.edit { it[key] = "no-separator" }
        val credentials = RouterCredentials(store)

        // No AndroidKeyStore on the JVM: encrypt fails and the generated
        // key (legacy behavior) is served from the memory cache only.
        val generated = credentials.apiKey()

        assertEquals(64, generated.length)
        assertTrue(generated.all { it in '0'..'9' || it in 'a'..'f' })
        assertEquals(generated, credentials.apiKey())
        assertEquals("no-separator", store.data.first()[key])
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
