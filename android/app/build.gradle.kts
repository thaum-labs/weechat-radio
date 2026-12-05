plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

// The app version follows the wcr workspace version (root Cargo.toml),
// so the phone and the desktop app always say the same number.
val wcrVersion: String = rootProject.file("../Cargo.toml").readLines()
    .first { it.startsWith("version = ") }
    .substringAfter('"').substringBefore('"')

android {
    namespace = "com.weechatradio.app"
    // Play needs API 36 for new apps and updates (since 31 Aug 2026).
    compileSdk = 36

    defaultConfig {
        applicationId = "com.weechatradio.app"
        minSdk = 26
        targetSdk = 36
        // Bumped by CI from the run number; 1 for local builds.
        versionCode = (System.getenv("ANDROID_VERSION_CODE") ?: "1").toInt()
        // "1.0.25 build 123": the wcr version plus the CI run, so every APK can be told apart.
        versionName = System.getenv("ANDROID_VERSION_CODE")?.let { "$wcrVersion build $it" } ?: wcrVersion
        // Only 64-bit ARM phones for now (the Moto G77 and nearly every phone since 2019).
        ndk { abiFilters += "arm64-v8a" }
        // The wcr version alone, for the update check (AppUpdate.kt).
        buildConfigField("String", "WCR_VERSION", "\"$wcrVersion\"")
    }

    // Two keys. The release key comes from four environment variables (GitHub
    // secrets in CI), which only CI's release step sets: the APK for the
    // website and the .aab for Google Play are signed with it. Every other
    // build is signed with the test key in this folder (android/test-key.jks,
    // public on purpose, password "android"), so test builds from any runner
    // or computer install over each other and the app keeps its data.
    val releaseKey = System.getenv("ANDROID_KEYSTORE_PATH")
    signingConfigs {
        create("test") {
            storeFile = rootProject.file("test-key.jks")
            storePassword = "android"
            keyAlias = "test"
            keyPassword = "android"
        }
        if (releaseKey != null) {
            create("release") {
                storeFile = file(releaseKey)
                storePassword = System.getenv("ANDROID_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("ANDROID_KEY_ALIAS")
                keyPassword = System.getenv("ANDROID_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        // The update check runs only in builds signed with the release key:
        // a release APK would not install over a test-key build.
        debug {
            signingConfig = signingConfigs.getByName("test")
            buildConfigField("boolean", "UPDATE_CHECK", "false")
        }
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName(if (releaseKey != null) "release" else "test")
            buildConfigField("boolean", "UPDATE_CHECK", (releaseKey != null).toString())
        }
    }

    // Kotlin bindings for the wcr core, written by build-native.sh.
    sourceSets["main"].java.srcDir("build/generated/uniffi")
    // The open-source licences list, also written by build-native.sh.
    sourceSets["main"].assets.srcDir("build/generated/licences")

    packaging {
        // modem73 ships as libmodem73.so and is run as a program, so it must
        // be unpacked on install (Android only runs programs from there).
        jniLibs.useLegacyPackaging = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    buildFeatures {
        compose = true
        buildConfig = true
    }

    // Screenshots of every screen on the computer (Robolectric + Roborazzi):
    // ./gradlew testDebugUnitTest writes them to app/build/screens/.
    testOptions.unitTests {
        isIncludeAndroidResources = true
        all { it.systemProperty("roborazzi.test.record", "true") }
    }
}

kotlin { compilerOptions { jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17) } }

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2025.06.00")
    implementation(composeBom)
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-tooling-preview")
    debugImplementation("androidx.compose.ui:ui-tooling")
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.core:core-ktx:1.16.0")
    // UniFFI's Kotlin bindings call the Rust core through JNA.
    implementation("net.java.dev.jna:jna:5.17.0@aar")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.robolectric:robolectric:4.15.1")
    testImplementation("io.github.takahirom.roborazzi:roborazzi:1.46.1")
    testImplementation("io.github.takahirom.roborazzi:roborazzi-compose:1.46.1")
    testImplementation("androidx.compose.ui:ui-test-junit4")
    debugImplementation("androidx.compose.ui:ui-test-manifest")
}
