package dev.aragent.agent

import dev.aragent.core.routerui.RouterUiState
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class RouterSessionControllerTest {

    private class FakeRuntime : AgentRuntime {
        override val disconnected: StateFlow<Boolean> = MutableStateFlow(false)

        var openCodeKeyPresentValue = false
        var startCalls = 0
            private set

        override suspend fun connect(): Result<Unit> = Result.success(Unit)
        override suspend fun request(raw: String): String = ""
        override suspend fun drainEvents(): EventBatch = EventBatch(emptyList(), hasMore = false)
        override suspend fun setForeground(active: Boolean) = Unit
        override suspend fun close() = Unit
        override suspend fun routerStatus(): Result<String> =
            Result.success("""{"status":"stopped"}""")
        override suspend fun startRouter(): Result<String> {
            startCalls++
            return Result.success("""{"status":"stopped"}""")
        }
        override suspend fun stopRouter(): Result<Int> = Result.success(0)
        override suspend fun managementSecret(): String = "management-secret"
        override suspend fun openCodeKeyPresent(): Boolean = openCodeKeyPresentValue
        override suspend fun setOpenCodeKey(value: String) {
            openCodeKeyPresentValue = value.isNotBlank()
        }
    }

    private fun controller(
        scope: TestScope,
        runtime: FakeRuntime,
        state: MutableStateFlow<AgentChatUiState>,
    ) = RouterSessionController(
        runtime = runtime,
        state = state,
        scope = scope,
        fetchModelOptions = { Result.success(emptyList()) },
    )

    private fun connectedState(
        destination: AppDestination = AppDestination.Chat,
        router: RouterUiState = RouterUiState(expectedPort = AGENT_ROUTER_PORT),
    ) = MutableStateFlow(
        AgentChatUiState(
            connecting = false,
            connected = true,
            destination = destination,
            router = router,
        ),
    )

    @Test
    fun openProvidersTransitionsAndRefreshesOpenCodeKeyPresent() = runTest {
        val runtime = FakeRuntime().apply { openCodeKeyPresentValue = true }
        val state = connectedState()
        val controller = controller(this, runtime, state)

        controller.openProviders()
        advanceUntilIdle()

        assertEquals(AppDestination.Providers, state.value.destination)
        assertTrue(state.value.router.openCodeKeyPresent)
    }

    @Test
    fun primedOpenCodeKeyPresentShowsSynchronouslyOnOpen() = runTest {
        val runtime = FakeRuntime().apply { openCodeKeyPresentValue = true }
        val state = connectedState()
        val controller = controller(this, runtime, state)

        controller.primeSecretCaches()
        controller.openProviders()

        assertEquals(AppDestination.Providers, state.value.destination)
        assertTrue(state.value.router.openCodeKeyPresent)
    }

    @Test
    fun openProvidersRejectedWhenDisconnectedOrBusy() = runTest {
        val runtime = FakeRuntime()
        val disconnected = MutableStateFlow(
            AgentChatUiState(connecting = false, connected = false),
        )
        val disconnectedController = controller(this, runtime, disconnected)
        disconnectedController.openProviders()
        assertEquals(AppDestination.Chat, disconnected.value.destination)

        val busyState = connectedState().also {
            it.value = it.value.copy(running = true)
        }
        val busyController = controller(this, runtime, busyState)
        busyController.openProviders()
        assertEquals(AppDestination.Chat, busyState.value.destination)
    }

    @Test
    fun closeProvidersOnlyLeavesProviders() = runTest {
        val runtime = FakeRuntime()
        val providers = connectedState(destination = AppDestination.Providers)
        controller(this, runtime, providers).closeProviders()
        assertEquals(AppDestination.Chat, providers.value.destination)

        val sessions = connectedState(destination = AppDestination.Sessions)
        controller(this, runtime, sessions).closeProviders()
        assertEquals(AppDestination.Sessions, sessions.value.destination)
    }

    @Test
    fun saveOpenCodeKeyPersistsAndRestartsRunningRouter() = runTest {
        val runtime = FakeRuntime()
        val state = connectedState(
            destination = AppDestination.Providers,
            router = RouterUiState(expectedPort = AGENT_ROUTER_PORT, status = "running"),
        )
        val controller = controller(this, runtime, state)

        controller.saveOpenCodeKey("opencode-key")
        advanceUntilIdle()

        assertTrue(runtime.openCodeKeyPresentValue)
        assertTrue(state.value.router.openCodeKeyPresent)
        assertEquals(1, runtime.startCalls)
    }

    @Test
    fun clearOpenCodeKeyPersistsAndClearsPresentState() = runTest {
        val runtime = FakeRuntime().apply { openCodeKeyPresentValue = true }
        val state = connectedState(
            destination = AppDestination.Providers,
            router = RouterUiState(
                expectedPort = AGENT_ROUTER_PORT,
                openCodeKeyPresent = true,
            ),
        )
        val controller = controller(this, runtime, state)

        controller.clearOpenCodeKey()
        advanceUntilIdle()

        assertFalse(runtime.openCodeKeyPresentValue)
        assertFalse(state.value.router.openCodeKeyPresent)
        assertEquals(0, runtime.startCalls)
    }

    @Test
    fun staleSaveOpenCodeKeyDoesNotRestartOrUpdateClosedPanel() = runTest {
        val runtime = FakeRuntime()
        val state = connectedState(
            destination = AppDestination.Providers,
            router = RouterUiState(expectedPort = AGENT_ROUTER_PORT, status = "running"),
        )
        val controller = controller(this, runtime, state)

        controller.saveOpenCodeKey("opencode-key")
        controller.closeProviders()
        advanceUntilIdle()

        assertTrue(runtime.openCodeKeyPresentValue)
        assertEquals(AppDestination.Chat, state.value.destination)
        assertFalse(state.value.router.openCodeKeyPresent)
        assertEquals(0, runtime.startCalls)
    }
}
