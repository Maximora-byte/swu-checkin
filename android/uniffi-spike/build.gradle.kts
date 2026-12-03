plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

val sharedTheme = tasks.register<Sync>("stageSharedTheme") {
    from("../app/src/main/java") { include("**/SwuTheme.kt") }
    into(layout.buildDirectory.dir("generated/shared-theme"))
}

android {
    namespace = "io.github.maximorabyte.swucheckin.spike"
    compileSdk = 36
    defaultConfig {
        applicationId = "io.github.maximorabyte.swucheckin.spike"
        minSdk = 24
        targetSdk = 35
        versionCode = 1
        versionName = "0.1"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }
    packaging.jniLibs.excludes += setOf("lib/armeabi*/**", "lib/x86/**", "lib/mips*/**")
    splits.abi {
        isEnable = true
        reset()
        include("arm64-v8a", "x86_64")
        isUniversalApk = true
    }
    buildFeatures { compose = true }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    sourceSets["main"].apply {
        java.srcDirs("build/generated/uniffi/kotlin", "build/generated/shared-theme")
        jniLibs.srcDirs("build/generated/uniffi/jniLibs")
    }
}
tasks.named("preBuild") { dependsOn(sharedTheme) }

dependencies {
    val bom = platform("androidx.compose:compose-bom:2025.12.01")
    implementation(bom)
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.compose.material3:material3")
    implementation("net.java.dev.jna:jna:5.17.0@aar")
    androidTestImplementation("androidx.test:runner:1.6.2")
    androidTestImplementation("androidx.test.ext:junit:1.2.1")
    androidTestImplementation(bom)
    androidTestImplementation("androidx.compose.ui:ui-test-junit4")
}
