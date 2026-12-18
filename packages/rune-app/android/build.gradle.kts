// The APK of the native Android client. scripts/rune/bundle-android.mjs passes Rune's Kotlin host
// from the locked Rune checkout, the compiled application library, the staged launcher icon
// resources and the output directory.
plugins {
    id("com.android.application") version "9.5.3"
}

val runeKotlin = providers.gradleProperty("runeKotlin").get()
val appLibraries = providers.gradleProperty("appLibraries").get()
val appResources = requireNotNull(providers.gradleProperty("appResources").orNull) {
    "appResources must point at the staged res directory with the launcher icon"
}
val appVersionName = providers.gradleProperty("appVersionName").orElse("0.1.0").get()
val appVersionCode = providers.gradleProperty("appVersionCode")
    .map { raw ->
        val parsed = requireNotNull(raw.toIntOrNull()) {
            "appVersionCode must be an integer in 1..2100000000, got: $raw"
        }
        require(parsed in 1..2_100_000_000) {
            "appVersionCode must be in 1..2100000000, got: $parsed"
        }
        parsed
    }
    .orElse(1)
    .get()

require(appVersionName.isNotBlank()) { "appVersionName must not be blank" }

layout.buildDirectory = file(providers.gradleProperty("output").get())

android {
    namespace = "ai.neuralnomads.codenomad.rune"
    compileSdk = 36

    defaultConfig {
        applicationId = "ai.neuralnomads.codenomad"
        minSdk = 26
        targetSdk = 36
        versionCode = appVersionCode
        versionName = appVersionName
    }

    sourceSets.getByName("main") {
        kotlin.directories.add(runeKotlin)
        jniLibs.directories.add(appLibraries)
        res.directories.add(appResources)
    }
}

dependencies {
    implementation("androidx.webkit:webkit:1.12.1")
    implementation("com.google.zxing:core:3.5.3")
}
