package dev.aragent.agent;

interface IAgentService {
    String initRuntime(String sessionsDir, String workspaceDir, String routerUrl, String apiKey);
    String request(String raw);
    String drainEvents();
    void setForeground(boolean active);
    void shutdown();
}
