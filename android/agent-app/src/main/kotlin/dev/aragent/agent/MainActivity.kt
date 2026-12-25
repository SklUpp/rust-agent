package dev.aragent.agent

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.lifecycle.ViewModelProvider
import dev.aragent.core.ui.AragentTheme

class MainActivity : ComponentActivity() {
    private val viewModel: AgentChatViewModel by lazy {
        ViewModelProvider(this, AgentChatViewModel.factory(applicationContext))[
            AgentChatViewModel::class.java
        ]
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            AragentTheme {
                AgentChatScreen(viewModel)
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
        if (isFinishing) {
            viewModel.disconnect()
        }
        super.onDestroy()
    }
}
