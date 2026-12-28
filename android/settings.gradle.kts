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
// Legacy stack separated from the default build (user decision
// 2026-12-24: separate, do not delete). Enable with
// -PincludeLegacy=true ./gradlew ...
val includeLegacy = providers.gradleProperty("includeLegacy").orNull == "true"
include(":agent-app")
include(":core:ui")
include(":core:chat-ui")
include(":core:router-ui")
include(":core:json")
include(":core:diagnostics")
include(":core:router-bridge")
if (includeLegacy) {
    include(":app")
    include(":core:native")
    include(":core:data")
    include(":feature:chat")
    include(":feature:projects")
    include(":feature:sessions")
    include(":feature:router")
}

// Profiling tooling is opt-in: `-PbaselineProfile=true ./gradlew :benchmark:...`.
if (providers.gradleProperty("baselineProfile").orNull == "true") {
    include(":benchmark")
}
