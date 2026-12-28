package dev.aragent.agent

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.lifecycleScope
import dev.aragent.core.diagnostics.DiagLog
import dev.aragent.core.ui.AragentTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val viewModel: AgentChatViewModel by lazy {
        val runtime = (application as AragentApplication).runtime
        ViewModelProvider(this, AgentChatViewModel.factory(runtime))[
            AgentChatViewModel::class.java
        ]
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        FrameMetricsMonitor.attach(this)
        restoreVerboseLogs()
        enableEdgeToEdge()
        setContent {
            AragentTheme {
                AgentChatScreen(viewModel)
            }
        }
    }

    /** Restores a persisted verbose-logs deadline across process restarts. */
    private fun restoreVerboseLogs() {
        lifecycleScope.launch(Dispatchers.IO) {
            val preferences = AgentPreferences(applicationContext)
            val until = preferences.verboseUntilEpochMs()
            if (until > System.currentTimeMillis()) {
                DiagLog.setVerboseUntil(until)
            } else if (until != 0L) {
                preferences.setVerboseUntilEpochMs(0L)
            }
        }
    }

    override fun onStart() {
        super.onStart()
        viewModel.setForeground(true)
    }

    override fun onStop() {
        if (!isChangingConfigurations) {
            viewModel.setForeground(false)
        }
        super.onStop()
    }

    override fun onDestroy() {
        FrameMetricsMonitor.detach()
        if (isFinishing) {
            viewModel.disconnect()
        }
        super.onDestroy()
    }
}
