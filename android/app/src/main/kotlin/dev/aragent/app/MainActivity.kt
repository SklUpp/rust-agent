package dev.aragent.app

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.ContextCompat
import dev.aragent.core.data.log.AragentLog
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import dev.aragent.core.data.workspace.WorkspaceSafRepository
class MainActivity : ComponentActivity() {

    private lateinit var connection: AgentConnection
    private lateinit var factory: AppViewModelFactory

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
        setContent {
            val themeMode by connection.themeMode.collectAsState()
            AragentTheme(themeMode = themeMode) {
                AppNavHost(connection = connection, factory = factory)
            }
        }
        requestNotificationsOrStart()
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
