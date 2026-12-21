package dev.aragent.mini

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.lifecycle.ViewModelProvider
import dev.aragent.core.ui.AragentTheme

class MainActivity : ComponentActivity() {
    private val viewModel: MiniChatViewModel by lazy {
        ViewModelProvider(this, MiniChatViewModel.factory(applicationContext))[
            MiniChatViewModel::class.java
        ]
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent {
            AragentTheme {
                MiniChatScreen(viewModel)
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
