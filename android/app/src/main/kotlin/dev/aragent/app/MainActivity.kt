package dev.aragent.app

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.mutableStateOf
import androidx.core.content.ContextCompat
import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.data.workspace.WorkspaceSafRepository
class MainActivity : ComponentActivity() {

    private lateinit var connection: AgentConnection
    private lateinit var factory: AppViewModelFactory

    /** Latest deep-link delivery: raw intent data plus a monotonically rising id. */
    private val pendingDeepLink = mutableStateOf<Pair<String?, Long>?>(null)
    private var deepLinkSequence = 0L

    private val notificationPermission = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { granted ->
        AragentLog.i(AragentLog.TAG_APP, "POST_NOTIFICATIONS granted=$granted")
        startAgent()
        connection.bootstrap()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        AragentLog.i(AragentLog.TAG_APP, "MainActivity.onCreate restored=${savedInstanceState != null}")
        enableEdgeToEdge()
        val app = application as AragentApplication
        connection = app.connection
        factory = AppViewModelFactory(
            repository = app.repository,
            workspaces = WorkspaceSafRepository(applicationContext),
            connection = connection,
            sessionsDir = connection.sessionsDir,
        )
        // A recreated activity restores the Navigation back stack itself, so the
        // original intent must not re-route the freshly composed shell.
        if (savedInstanceState == null) deliverDeepLink(intent?.dataString)
        setContent {
            val request = pendingDeepLink.value
            AragentApp(
                connection = connection,
                factory = factory,
                deepLinkRaw = request?.first,
                deepLinkDelivery = request?.second ?: 0L,
            )
        }
        requestNotificationsOrStart()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        AragentLog.i(AragentLog.TAG_APP, "MainActivity.onNewIntent data=${intent.dataString}")
        deliverDeepLink(intent.dataString)
    }

    private fun deliverDeepLink(data: String?) {
        pendingDeepLink.value = data to ++deepLinkSequence
    }

    override fun onStart() {
        super.onStart()
        AragentLog.i(AragentLog.TAG_APP, "MainActivity.onStart")
        connection.setForegroundActive(true)
        connection.bind()
        connection.bootstrap()
    }

    override fun onResume() {
        super.onResume()
        connection.setForegroundActive(true)
        // Cold bootstrap after process death can exhaust its retries and
        // latch STOPPED (router unreachable until manual restart — user
        // QA). Resume is the natural retry point; bootstrap() is a
        // no-op while a start is already in flight.
        if (connection.phase.value == ConnectionPhase.STOPPED) {
            connection.bootstrap()
        }
    }

    override fun onPause() {
        if (!isChangingConfigurations) connection.setForegroundActive(false)
        super.onPause()
    }

    override fun onStop() {
        AragentLog.i(AragentLog.TAG_APP, "MainActivity.onStop changingConfig=$isChangingConfigurations")
        if (!isChangingConfigurations) connection.setForegroundActive(false)
        super.onStop()
    }

    private fun requestNotificationsOrStart() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            startAgent()
            notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
        } else {
            startAgent()
        }
    }

    private fun startAgent() {
        connection.startService()
        connection.bind()
    }
}
