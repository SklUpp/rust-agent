package dev.aragent.agent;

interface IAgentService {
    String initRuntime(String sessionsDir, String workspaceDir, String routerUrl, String apiKey);
    String request(String raw);
    String drainEvents();
    void setForeground(boolean active);
    // oneway: must never block the UI-thread bridge on the :server binder.
    oneway void setVerboseUntil(long untilEpochMs);
    void shutdown();
}
