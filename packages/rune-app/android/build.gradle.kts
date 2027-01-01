// Packages the native Android client as a direct APK or a Google Play App Bundle.
// scripts/rune/bundle-android.mjs passes Rune's Kotlin host from the locked Rune checkout,
// the compiled application library, the staged launcher icon resources and the output directory.
plugins {
    id("com.android.application") version "9.5.3"
}

val runeKotlin = providers.gradleProperty("runeKotlin").get()
val appLibraries = providers.gradleProperty("appLibraries").get()
val appResources = requireNotNull(providers.gradleProperty("appResources").orNull) {
    "appResources must point at the staged res directory with the launcher icon"
}
val playStore = providers.gradleProperty("playStore").orElse("false").get().toBooleanStrict()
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
        applicationId = if (playStore) "org.neuralnomadsai.codenomad" else "ai.neuralnomads.codenomad"
        minSdk = 26
        targetSdk = 36
        versionCode = appVersionCode
        versionName = appVersionName
    }

    sourceSets.getByName("main") {
        kotlin.directories.add(runeKotlin)
        kotlin.directories.add(if (playStore) "src/play/kotlin" else "src/direct/kotlin")
        jniLibs.directories.add(appLibraries)
        res.directories.add(appResources)
        // Page scripts shared with the desktop and iOS hosts.
        assets.directories.add("../../../crates/codenomad-desktop-webview/src/page_js")
    }
    if (!playStore) {
        for (variant in listOf("debug", "release")) {
            sourceSets.getByName(variant).manifest.srcFile("src/direct/AndroidManifest.xml")
        }
    }
}

dependencies {
    implementation("androidx.webkit:webkit:1.12.1")
    implementation("com.google.zxing:core:3.5.3")
}
