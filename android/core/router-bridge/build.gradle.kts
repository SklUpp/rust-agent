plugins {
    alias(libs.plugins.android.library)
}

android {
    // Distinct from the Kotlin package (dev.aragent.core.nativebridge),
    // which is shared with the legacy :core:native module.
    namespace = "dev.aragent.core.routerbridge"
    compileSdk = 37
    compileSdkMinor = 1

    defaultConfig {
        minSdk = 26
        consumerProguardFiles("consumer-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    implementation(project(":core:diagnostics"))
    implementation(libs.kotlinx.coroutines.android)

    testImplementation(libs.junit)
}
