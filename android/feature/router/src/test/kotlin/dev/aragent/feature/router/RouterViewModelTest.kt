package dev.aragent.feature.router

import dev.aragent.core.data.rpc.AgentBackend
import dev.aragent.core.data.rpc.AgentRepository
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class RouterViewModelTest {

    /** Scripted backend: queued status payloads, then running forever. */
    private class FakeBackend(script: List<String> = emptyList()) : AgentBackend {
        override val frames: SharedFlow<String> = MutableSharedFlow()

        private val responses = ArrayDeque(script)

        fun enqueue(response: String) {
            responses.addLast(response)
        }

        override fun sendCommand(commandJson: String): String = """{"ok":true}"""

        override fun getState(): String = """{"ok":true}"""

        override fun getMessages(): String = """{"ok":true}"""

        override fun setForegroundActive(active: Boolean) = Unit

        override fun cancelTurn(): String = """{"ok":true}"""

        override fun startRuntime(configJson: String): String = """{"ok":true}"""

        override fun routerStatus(): String = responses.removeFirstOrNull() ?: RUNNING_PAYLOAD

        override fun startRouter(configJson: String): String = RUNNING_PAYLOAD

        override fun stopRouter(): Int = 0
    }

    @Test
    fun refreshDuringColdStartPollStillReachesRunning() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        Dispatchers.setMain(dispatcher)
        try {
            val backend = FakeBackend(
                listOf(
                    STARTING_PAYLOAD,
                    STARTING_PAYLOAD,
                    STARTING_ERROR_PAYLOAD,
                    STARTING_PAYLOAD,
                    STARTING_ERROR_PAYLOAD,
                ),
            )
            val viewModel = RouterViewModel(AgentRepository(backend, dispatcher))
            // Resume-style refresh while the init poll is still cycling
            // through the transient starting/error payloads: it must not
            // cancel the poll (regression: cold-start panel stayed
            // NOT_READY/stopped forever after process death).
            viewModel.refresh()
            advanceUntilIdle()

            assertEquals("running", viewModel.state.value.status)
            assertEquals("http://127.0.0.1:8199", viewModel.state.value.baseUrl)
            assertNull(viewModel.state.value.error)
        } finally {
            Dispatchers.resetMain()
        }
    }

    @Test
    fun refreshFailureDoesNotClobberRunning() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        Dispatchers.setMain(dispatcher)
        try {
            val backend = FakeBackend()
            val viewModel = RouterViewModel(AgentRepository(backend, dispatcher))
            advanceUntilIdle()
            assertEquals("running", viewModel.state.value.status)

            backend.enqueue(STARTING_ERROR_PAYLOAD)
            viewModel.refresh()
            advanceUntilIdle()

            assertEquals("running", viewModel.state.value.status)
            assertEquals("http://127.0.0.1:8199", viewModel.state.value.baseUrl)
            assertNull(viewModel.state.value.error)
        } finally {
            Dispatchers.resetMain()
        }
    }

    private companion object {
        const val STARTING_PAYLOAD = """{"status":"starting"}"""
        const val STARTING_ERROR_PAYLOAD = """{"status":"error","error":"router is starting"}"""
        const val RUNNING_PAYLOAD = """{"status":"running","baseUrl":"http://127.0.0.1:8199"}"""
    }
}
