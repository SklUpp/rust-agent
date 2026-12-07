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
import androidx.lifecycle.lifecycleScope
import dev.aragent.core.data.rpc.AgentRepository
import dev.aragent.core.data.workspace.WorkspaceSafRepository

class MainActivity : ComponentActivity() {

    private lateinit var connection: AgentConnection
    private lateinit var factory: AppViewModelFactory

    private val notificationPermission = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { startAgent() }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        connection = AgentConnection(applicationContext)
        factory = AppViewModelFactory(
            repository = AgentRepository(connection),
            workspaces = WorkspaceSafRepository(applicationContext),
        )
        setContent {
            AragentTheme {
                AppNavHost(connection = connection, factory = factory)
            }
        }
        requestNotificationsOrStart()
    }

    override fun onStart() {
        super.onStart()
        connection.setForegroundActive(true)
        connection.bind()
        connection.bootstrap(lifecycleScope)
    }

    override fun onStop() {
        connection.setForegroundActive(false)
        super.onStop()
    }

    override fun onDestroy() {
        connection.close()
        super.onDestroy()
    }

    private fun requestNotificationsOrStart() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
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
