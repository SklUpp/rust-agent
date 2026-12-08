package dev.aragent.app

import android.app.Application
import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.data.rpc.AgentRepository

/** Process owner of the service connection and repository singleton. */
class AragentApplication : Application() {

    lateinit var connection: AgentConnection
        private set

    lateinit var repository: AgentRepository
        private set

    override fun onCreate() {
        super.onCreate()
        AragentLog.installUncaughtExceptionHandler()
        AragentLog.i(AragentLog.TAG_APP, "AragentApplication.onCreate")
        connection = AgentConnection(this)
        repository = AgentRepository(connection)
    }
}
