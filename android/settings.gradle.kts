pluginManagement {
    repositories {
        google()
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
rootProject.name = "SWUCheckinAndroid"
if (providers.gradleProperty("uniffiSpike").orNull == "true") {
    include(":uniffi-spike")
} else {
    include(":app")
}
