package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Test

class AppDestinationRestoreTest {

    @Test
    fun destinationKeysRoundTrip() {
        for (destination in listOf(
            AppDestination.Chat,
            AppDestination.Sessions,
            AppDestination.Providers,
            AppDestination.Diagnostics,
        )) {
            assertEquals(destination, appDestinationForKey(appDestinationKey(destination)))
        }
    }

    @Test
    fun keysAreStableAndDistinct() {
        assertEquals("chat", appDestinationKey(AppDestination.Chat))
        assertEquals("sessions", appDestinationKey(AppDestination.Sessions))
        assertEquals("providers", appDestinationKey(AppDestination.Providers))
        assertEquals("diagnostics", appDestinationKey(AppDestination.Diagnostics))
    }

    @Test
    fun missingOrUnknownKeyDefaultsToChat() {
        assertEquals(AppDestination.Chat, appDestinationForKey(null))
        assertEquals(AppDestination.Chat, appDestinationForKey(""))
        assertEquals(AppDestination.Chat, appDestinationForKey("chat"))
        assertEquals(AppDestination.Chat, appDestinationForKey("bogus"))
    }
}
