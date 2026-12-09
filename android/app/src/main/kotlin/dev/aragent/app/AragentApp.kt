package dev.aragent.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember

/**
 * App composition root: theme plus shell.
 *
 * [deepLinkRaw] is the activity intent data and [deepLinkDelivery] increments
 * for every `onNewIntent` delivery, so unchanged URIs still re-route while
 * activity recreation never replays a handled link.
 */
@Composable
fun AragentApp(
    connection: AgentConnection,
    factory: AppViewModelFactory,
    deepLinkRaw: String? = null,
    deepLinkDelivery: Long = 0L,
) {
    val themeMode by connection.themeMode.collectAsState()
    val deepLink = remember(deepLinkRaw, deepLinkDelivery) {
        AragentDeepLinks.parse(deepLinkRaw)
    }
    AragentTheme(themeMode = themeMode) {
        AppNavHost(
            connection = connection,
            factory = factory,
            deepLink = deepLink,
            deepLinkDelivery = deepLinkDelivery,
        )
    }
}
