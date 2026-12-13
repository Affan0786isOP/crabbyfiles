plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "com.crabbyfiles.app"
    compileSdk = 34

    defaultConfig {
        applicationId = "com.crabbyfiles.app"
        // 26 = NSD TXT attributes + ChaCha20-Poly1305 Cipher are
        // comfortably available; X25519 via KeyAgreement needs a
        // newer platform or the planned Kotlin port (docs/ANDROID.md).
        minSdk = 26
        targetSdk = 34
        versionCode = 1
        versionName = "0.1.0-skeleton"
    }

    buildTypes {
        release {
            isMinifyEnabled = false
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions {
        jvmTarget = "17"
    }
}

// Deliberately no third-party dependencies: framework Activity,
// NsdManager for discovery, SAF for file picking, JCA for crypto.
// Mirrors the desktop product's no-dependencies-above-the-OS rule.
dependencies {
}
