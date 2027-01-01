package dev.aragent.agent

import dev.aragent.core.routerui.RouterUiState
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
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
        var openCodeKeyPresentFailure: Exception? = null
        val customThinkingWrites = mutableListOf<String?>()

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
        override suspend fun openCodeKeyPresent(): Boolean {
            openCodeKeyPresentFailure?.let { throw it }
            return openCodeKeyPresentValue
        }
        override suspend fun setOpenCodeKey(value: String) {
            openCodeKeyPresentValue = value.isNotBlank()
        }
        override suspend fun setCustomThinkingLevel(level: String?) {
            customThinkingWrites += level
        }
    }

    private fun controller(
        scope: TestScope,
        runtime: FakeRuntime,
        state: MutableStateFlow<AgentChatUiState>,
        fetchModelOptions: suspend () -> Result<List<dev.aragent.core.chatui.ChatModelOption>> =
            { Result.success(emptyList()) },
    ) = RouterSessionController(
        runtime = runtime,
        state = state,
        scope = scope,
        fetchModelOptions = fetchModelOptions,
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

    @Test
    fun modelRefreshRetryAppliesFirstNonEmptyAfterFailureAndEmpty() = runTest {
        val runtime = FakeRuntime()
        val state = connectedState()
        var calls = 0
        val option = dev.aragent.core.chatui.ChatModelOption(
            provider = "opencode-go",
            modelId = "m1",
            contextWindow = 128_000L,
        )
        val controller = controller(this, runtime, state) {
            calls++
            when (calls) {
                1 -> Result.failure(IllegalStateException("router down"))
                2 -> Result.success(emptyList())
                else -> Result.success(listOf(option))
            }
        }

        controller.scheduleModelRefreshRetry()
        advanceUntilIdle()

        assertEquals(3, calls)
        assertEquals(listOf("m1"), state.value.models)
        assertEquals("m1", state.value.model)
        assertFalse(state.value.modelsLoading)
    }

    @Test
    fun modelRefreshRetryExhaustionSurfacesNoModelsError() = runTest {
        val runtime = FakeRuntime()
        val state = connectedState()
        var calls = 0
        val controller = controller(this, runtime, state) {
            calls++
            Result.success(emptyList())
        }

        controller.scheduleModelRefreshRetry()
        advanceUntilIdle()

        assertEquals(12, calls)
        assertEquals(emptyList<String>(), state.value.models)
        assertEquals(NO_MODELS_ERROR, state.value.error)
        assertFalse(state.value.modelsLoading)
    }

    @Test
    fun applyModelOptionsRecomputesContextPercentFromWindow() = runTest {
        val runtime = FakeRuntime()
        val state = MutableStateFlow(
            AgentChatUiState(
                connecting = false,
                connected = true,
                contextPercent = null,
                contextUsedTokens = 64_000L,
            ),
        )
        val controller = controller(this, runtime, state)

        controller.applyModelOptions(
            listOf(
                dev.aragent.core.chatui.ChatModelOption(
                    provider = "opencode-go",
                    modelId = "m1",
                    contextWindow = 128_000L,
                ),
            ),
        )

        assertEquals(50, state.value.contextPercent)
    }

    @Test
    fun modelRefreshDelayUsesColdStartCadenceThenCapsBackoff() {
        assertEquals(100L, modelRefreshDelayMs(1))
        assertEquals(250L, modelRefreshDelayMs(2))
        assertEquals(500L, modelRefreshDelayMs(3))
        assertEquals(1_000L, modelRefreshDelayMs(4))
        assertEquals(5_000L, modelRefreshDelayMs(99))
    }

    @Test
    fun primeModelsRetriesUntilModelsLand() = runTest {
        val runtime = FakeRuntime()
        val state = connectedState()
        var calls = 0
        val option = dev.aragent.core.chatui.ChatModelOption(
            provider = "opencode-go",
            modelId = "m1",
            contextWindow = 128_000L,
        )
        val controller = controller(this, runtime, state) {
            calls++
            if (calls < 3) {
                Result.failure(IllegalStateException("router not ready"))
            } else {
                Result.success(listOf(option))
            }
        }

        val result = controller.primeModels()

        assertEquals(listOf(option), result.getOrNull())
        assertEquals(3, calls)
    }

    @Test
    fun providerNavigationDoesNotCancelModelRetry() = runTest {
        val runtime = FakeRuntime()
        val state = connectedState()
        var calls = 0
        val option = dev.aragent.core.chatui.ChatModelOption(
            provider = "opencode-go",
            modelId = "m1",
            contextWindow = 128_000L,
        )
        val controller = controller(this, runtime, state) {
            calls++
            if (calls == 1) Result.success(emptyList()) else Result.success(listOf(option))
        }

        controller.scheduleModelRefreshRetry()
        runCurrent()
        assertEquals(1, calls)
        assertTrue(state.value.modelsLoading)

        // Provider-panel navigation bumps routerGeneration but must
        // not cancel the model retry scheduled by router start.
        controller.openProviders()
        controller.closeProviders()
        advanceUntilIdle()

        assertEquals(2, calls)
        assertEquals(listOf("m1"), state.value.models)
        assertFalse(state.value.modelsLoading)
    }

    @Test
    fun invalidateCancelsModelRetryAndClearsLoading() = runTest {
        val runtime = FakeRuntime()
        val state = connectedState()
        var calls = 0
        val controller = controller(this, runtime, state) {
            calls++
            Result.success(emptyList())
        }

        controller.scheduleModelRefreshRetry()
        runCurrent()
        assertEquals(1, calls)
        assertTrue(state.value.modelsLoading)

        controller.invalidate()
        assertFalse(state.value.modelsLoading)

        advanceUntilIdle()
        assertEquals(1, calls)
        assertFalse(state.value.modelsLoading)
    }

    @Test
    fun modelRefreshRetryExhaustionKeepsPreloadedModels() = runTest {
        val runtime = FakeRuntime()
        val state = connectedState().also {
            it.value = it.value.copy(models = listOf("m1"), model = "m1")
        }
        val controller = controller(this, runtime, state) {
            Result.success(emptyList())
        }

        controller.scheduleModelRefreshRetry()
        advanceUntilIdle()

        assertEquals(listOf("m1"), state.value.models)
        assertEquals("m1", state.value.model)
        assertTrue(state.value.error != NO_MODELS_ERROR)
        assertFalse(state.value.modelsLoading)
    }

    @Test
    fun scheduleModelRefreshRetryDoesNothingWhenDisconnected() = runTest {
        val runtime = FakeRuntime()
        val state = MutableStateFlow(AgentChatUiState(connecting = false, connected = false))
        var calls = 0
        val controller = controller(this, runtime, state) {
            calls++
            Result.success(emptyList())
        }

        controller.scheduleModelRefreshRetry()
        advanceUntilIdle()

        assertEquals(0, calls)
        assertFalse(state.value.modelsLoading)
    }

    @Test
    fun invalidateFencesPostFetchModelResult() = runTest {
        val runtime = FakeRuntime()
        val state = connectedState()
        val gate = kotlinx.coroutines.CompletableDeferred<Result<List<dev.aragent.core.chatui.ChatModelOption>>>()
        val option = dev.aragent.core.chatui.ChatModelOption(
            provider = "opencode-go",
            modelId = "m1",
            contextWindow = 128_000L,
        )
        val controller = controller(this, runtime, state) { gate.await() }

        controller.scheduleModelRefreshRetry()
        runCurrent()
        assertTrue(state.value.modelsLoading)

        controller.invalidate()
        gate.complete(Result.success(listOf(option)))
        advanceUntilIdle()

        assertEquals(emptyList<String>(), state.value.models)
        assertFalse(state.value.modelsLoading)
    }

    @Test
    fun invalidateCancelsManualModelRefreshAndFencesResult() = runTest {
        val runtime = FakeRuntime()
        val state = connectedState()
        val gate = kotlinx.coroutines.CompletableDeferred<Result<List<dev.aragent.core.chatui.ChatModelOption>>>()
        val option = dev.aragent.core.chatui.ChatModelOption(
            provider = "opencode-go",
            modelId = "m1",
            contextWindow = 128_000L,
        )
        val controller = controller(this, runtime, state) { gate.await() }

        controller.refreshModels()
        runCurrent()
        assertTrue(state.value.modelsLoading)

        controller.invalidate()
        assertFalse(state.value.modelsLoading)
        gate.complete(Result.success(listOf(option)))
        advanceUntilIdle()

        assertEquals(emptyList<String>(), state.value.models)
        assertFalse(state.value.modelsLoading)
    }

    @Test
    fun openProvidersSurvivesOpenCodeKeyPresenceFailure() = runTest {
        val runtime = FakeRuntime().apply {
            openCodeKeyPresentFailure = java.io.IOException("prefs unavailable")
        }
        val state = connectedState()
        val controller = controller(this, runtime, state)

        controller.openProviders()
        advanceUntilIdle()

        assertEquals(AppDestination.Providers, state.value.destination)
        assertFalse(state.value.router.openCodeKeyPresent)
    }

    @Test
    fun applyModelOptionsPersistsResolvedCustomThinkingOnce() = runTest {
        val runtime = FakeRuntime()
        val state = connectedState().also {
            it.value = it.value.copy(
                model = "m1",
                thinkingLevel = "custom-x",
                customThinkingLevel = "custom-x",
            )
        }
        val controller = controller(this, runtime, state)
        val option = dev.aragent.core.chatui.ChatModelOption(
            provider = "opencode-go",
            modelId = "m1",
            thinkingLevels = listOf("low", "high"),
            contextWindow = 128_000L,
        )

        controller.applyModelOptions(listOf(option))
        advanceUntilIdle()

        assertEquals(listOf("high"), runtime.customThinkingWrites)
        assertEquals("high", state.value.customThinkingLevel)
        assertEquals("high", state.value.thinkingLevel)
    }

    @Test
    fun manualRefreshOwnsLoadingWhileRetrySchedulingIsIgnored() = runTest {
        val runtime = FakeRuntime()
        val state = connectedState()
        val manualGate = kotlinx.coroutines.CompletableDeferred<Result<List<dev.aragent.core.chatui.ChatModelOption>>>()
        val controller = controller(this, runtime, state) { manualGate.await() }

        controller.refreshModels()
        runCurrent()
        assertTrue(state.value.modelsLoading)

        // Retry scheduling is ignored while the manual fetch is active
        // and provider navigation must not clear its loading flag.
        controller.scheduleModelRefreshRetry()
        controller.closeProviders()
        assertTrue(state.value.modelsLoading)

        manualGate.complete(Result.success(emptyList()))
        advanceUntilIdle()
        assertFalse(state.value.modelsLoading)
    }
}
