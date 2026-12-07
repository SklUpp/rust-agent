package dev.aragent.app

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import dev.aragent.core.data.rpc.AgentRepository
import dev.aragent.core.data.workspace.WorkspaceSafRepository
import dev.aragent.feature.chat.ChatViewModel
import dev.aragent.feature.projects.ProjectsViewModel
import dev.aragent.feature.router.RouterViewModel
import dev.aragent.feature.sessions.SessionsViewModel

class AppViewModelFactory(
    private val repository: AgentRepository,
    private val workspaces: WorkspaceSafRepository,
) : ViewModelProvider.Factory {

    @Suppress("UNCHECKED_CAST")
    override fun <T : ViewModel> create(modelClass: Class<T>): T {
        val model: ViewModel = when {
            modelClass.isAssignableFrom(ChatViewModel::class.java) -> ChatViewModel(repository)
            modelClass.isAssignableFrom(ProjectsViewModel::class.java) -> ProjectsViewModel(workspaces)
            modelClass.isAssignableFrom(SessionsViewModel::class.java) -> SessionsViewModel(repository)
            modelClass.isAssignableFrom(RouterViewModel::class.java) -> RouterViewModel(repository)
            else -> error("Unknown ViewModel ${modelClass.name}")
        }
        return model as T
    }
}
