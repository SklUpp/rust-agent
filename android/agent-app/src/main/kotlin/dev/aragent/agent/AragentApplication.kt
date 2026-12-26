package dev.aragent.agent

import android.app.Application

/**
 * UI-process owner of the single [AgentRuntime].
 *
 * The Application object is also created in the `:server` and `:router`
 * processes, so [runtime] must stay lazy: nothing here may connect,
 * start services, load native code, or read preferences in `onCreate`.
 * Only the UI process ever accesses [runtime], which is also the only
 * process allowed to touch DataStore (see [AgentPreferences]).
 */
class AragentApplication : Application() {
    val runtime: AgentRuntime by lazy(LazyThreadSafetyMode.SYNCHRONIZED) {
        AndroidAgentRuntime(applicationContext, AgentPreferences(applicationContext))
    }
}
