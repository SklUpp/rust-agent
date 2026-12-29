pluginManagement {
    repositories {
        google {
            content {
                includeGroupByRegex("com\\.android.*")
                includeGroupByRegex("com\\.google.*")
                includeGroupByRegex("androidx.*")
            }
        }
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "aragent-android"
include(":agent-app")
include(":core:ui")
include(":core:chat-ui")
include(":core:router-ui")
include(":core:json")
include(":core:diagnostics")
include(":core:router-bridge")

// Profiling tooling is opt-in: `-PbaselineProfile=true ./gradlew :benchmark:...`.
if (providers.gradleProperty("baselineProfile").orNull == "true") {
    include(":benchmark")
}
