import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "io.github.eltonlaice.recebi"
    compileSdk = 36

    defaultConfig {
        applicationId = "io.github.eltonlaice.recebi"
        minSdk = 26 // Android 8: covers the cheap Tecno/Itel/Infinix phones in use
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
    }

    // Release signing: create android/keystore.properties (never commit it) with
    // storeFile, storePassword, keyAlias, keyPassword. Without it, assembleRelease builds an unsigned APK.
    val keystore = rootProject.file("keystore.properties").takeIf { it.exists() }
        ?.let { f -> Properties().apply { f.inputStream().use(::load) } }
    signingConfigs {
        if (keystore != null) create("release") {
            storeFile = rootProject.file(keystore.getProperty("storeFile"))
            storePassword = keystore.getProperty("storePassword")
            keyAlias = keystore.getProperty("keyAlias")
            keyPassword = keystore.getProperty("keyPassword")
        }
    }
    buildTypes {
        release { signingConfig = signingConfigs.findByName("release") }
    }

    buildFeatures { compose = true }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

kotlin { jvmToolchain(17) }

dependencies {
    implementation(platform("androidx.compose:compose-bom:2025.09.00"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.11.0")
    implementation("androidx.work:work-runtime-ktx:2.10.4")

    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20250517") // real org.json for JVM tests (Android's is a stub there)
}
