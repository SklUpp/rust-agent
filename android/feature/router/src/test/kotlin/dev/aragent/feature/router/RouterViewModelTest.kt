package dev.aragent.feature.router

import dev.aragent.core.data.rpc.AgentBackend
import dev.aragent.core.data.rpc.AgentRepository
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.Assert.assertEquals
import org.junit.Test

class RouterViewModelTest {

    /** Scripted backend: transient starting/error payloads, then running. */
    private class FakeBackend : AgentBackend {
        override val frames: SharedFlow<String> = MutableSharedFlow()

        private var statusCalls = 0

        override fun sendCommand(commandJson: String): String = """{"ok":true}"""

        override fun getState(): String = """{"ok":true}"""

        override fun getMessages(): String = """{"ok":true}"""

        override fun setForegroundActive(active: Boolean) = Unit

        override fun cancelTurn(): String = """{"ok":true}"""

        override fun startRuntime(configJson: String): String = """{"ok":true}"""

        override fun routerStatus(): String {
            statusCalls++
            return when (statusCalls) {
                1, 2 -> """{"status":"starting"}"""
                3 -> """{"status":"error","error":"router is starting"}"""
                4 -> """{"status":"starting"}"""
                5 -> """{"status":"error","error":"router is starting"}"""
                else -> """{"status":"running","baseUrl":"http://127.0.0.1:8199"}"""
            }
        }

        override fun startRouter(configJson: String): String =
            """{"status":"running","baseUrl":"http://127.0.0.1:8199"}"""

        override fun stopRouter(): Int = 0
    }

    @Test
    fun refreshDuringColdStartPollStillReachesRunning() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        Dispatchers.setMain(dispatcher)
        try {
            val viewModel = RouterViewModel(AgentRepository(FakeBackend(), dispatcher))
            // Resume-style refresh while the init poll is still cycling
            // through the transient starting/error payloads: it must not
            // cancel the poll (regression: cold-start panel stayed
            // NOT_READY/stopped forever after process death).
            viewModel.refresh()
            advanceUntilIdle()

            assertEquals("running", viewModel.state.value.status)
            assertEquals("http://127.0.0.1:8199", viewModel.state.value.baseUrl)
        } finally {
            Dispatchers.resetMain()
        }
    }
}
