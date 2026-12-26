package dev.aragent.agent

import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.emptyPreferences
import androidx.datastore.preferences.core.stringPreferencesKey
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class RouterCredentialsTest {

    @Test
    fun loopbackKeysAreGeneratedOnceAndStoredAsPlaintext() = runBlocking {
        val store = RouterCredentialsFakeDataStore()
        val credentials = RouterCredentials(store)

        val apiKey = credentials.apiKey()
        val secret = credentials.managementSecret()

        assertEquals(64, apiKey.length)
        assertFalse(apiKey.contains(':'))
        assertFalse(secret.contains(':'))
        assertTrue(apiKey != secret)
        // Persisted plaintext under the same keys, stable across instances.
        assertEquals(apiKey, store.data.first()[stringPreferencesKey("api_key")])
        assertEquals(secret, store.data.first()[stringPreferencesKey("management_secret")])
        assertEquals(apiKey, RouterCredentials(store).apiKey())
        assertEquals(secret, RouterCredentials(store).managementSecret())
    }

    @Test
    fun existingPlaintextLoopbackKeyIsKept() = runBlocking {
        val store = RouterCredentialsFakeDataStore(
            emptyPreferences().toMutablePreferences().apply {
                this[stringPreferencesKey("api_key")] = "existing-plaintext-key"
            },
        )

        assertEquals("existing-plaintext-key", RouterCredentials(store).apiKey())
    }

    @Test
    fun undecryptableLegacySealedValueIsRegeneratedAsPlaintext() = runBlocking {
        // Legacy installs stored `iv:ciphertext` blobs under the
        // loopback keys. On this JVM the Android Keystore/Base64
        // path cannot decrypt, so the value is regenerated and
        // rewritten as plaintext; on a device the blob decrypts
        // and the same key is migrated to plaintext instead.
        val store = RouterCredentialsFakeDataStore(
            emptyPreferences().toMutablePreferences().apply {
                this[stringPreferencesKey("management_secret")] = "aXY=:Y2lwaGVy"
            },
        )

        val secret = RouterCredentials(store).managementSecret()

        assertFalse(secret.contains(':'))
        assertEquals(secret, store.data.first()[stringPreferencesKey("management_secret")])
        assertEquals(secret, RouterCredentials(store).managementSecret())
    }

    @Test
    fun openCodeKeyDefaultsToEmptyWhenUnset() = runBlocking {
        val credentials = RouterCredentials(RouterCredentialsFakeDataStore())

        assertEquals("", credentials.openCodeKey())
    }
}

/** In-memory [DataStore] fake for pure JVM credential tests. */
private class RouterCredentialsFakeDataStore(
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
