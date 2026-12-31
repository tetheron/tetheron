// SPDX-License-Identifier: GPL-3.0-or-later
import java.util.Properties
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

// Release signing: CI passes TETHER_KEYSTORE_PATH / TETHER_KEYSTORE_PASSWORD /
// TETHER_KEY_ALIAS / TETHER_KEY_PASSWORD; locally the same keys may live in
// android/keystore.properties (gitignored). Without either, release builds are unsigned.
val signingProps = Properties().apply {
    val f = rootProject.file("keystore.properties")
    if (f.isFile) f.inputStream().use { load(it) }
}
fun signingValue(env: String, prop: String): String? =
    System.getenv(env)?.takeIf { it.isNotBlank() } ?: signingProps.getProperty(prop)?.takeIf { it.isNotBlank() }
val releaseKeystore = signingValue("TETHER_KEYSTORE_PATH", "storeFile")

// Languages listed in res/xml/locales_config.xml. Only these are packaged, so a translation
// that is still partial (merged, but not listed) never reaches users half-finished.
val listedLocales: List<String> = Regex("""<locale\s+android:name="([^"]+)"""")
    .findAll(file("src/main/res/xml/locales_config.xml").readText())
    .map { it.groupValues[1] }
    // BCP 47 as in locales_config.xml ("pt-BR") to a resource qualifier ("pt-rBR", "b+sr+Latn").
    .map { tag ->
        val parts = tag.split('-')
        when {
            parts.size == 1 -> tag
            parts.size == 2 && parts[1].length == 2 -> "${parts[0]}-r${parts[1]}"
            else -> "b+" + parts.joinToString("+")
        }
    }
    .toList()

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.kotlin.serialization)
    alias(libs.plugins.wire)
}

android {
    namespace = "org.tether.android"
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }

    defaultConfig {
        applicationId = "org.tether.android"
        minSdk = 34
        targetSdk = 35
        versionCode = 7
        versionName = "0.6.0"
        vectorDrawables.useSupportLibrary = true
    }

    signingConfigs {
        if (releaseKeystore != null) {
            create("release") {
                storeFile = file(releaseKeystore)
                storePassword = signingValue("TETHER_KEYSTORE_PASSWORD", "storePassword")
                keyAlias = signingValue("TETHER_KEY_ALIAS", "keyAlias")
                keyPassword = signingValue("TETHER_KEY_PASSWORD", "keyPassword")
            }
        }
    }

    buildTypes {
        release {
            signingConfigs.findByName("release")?.let { signingConfig = it }
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
        }
        debug {
            applicationIdSuffix = ""
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    androidResources {
        localeFilters += listedLocales
    }

    packaging {
        resources.excludes += setOf(
            "META-INF/AL2.0",
            "META-INF/LGPL2.1",
            "META-INF/*.kotlin_module",
            "META-INF/versions/9/OSGI-INF/MANIFEST.MF",
        )
    }

    lint {
        abortOnError = false
        warningsAsErrors = false
        // A partial translation may be merged: TranslationsTest is the gate for the languages
        // that are offered (locales_config.xml), so missing keys are reported but are not errors.
        informational += "MissingTranslation"
        warning += "ExtraTranslation"
        // Text belongs in res/values/strings.xml. Lint sees XML and View code;
        // HardcodedTextTest covers the Compose and notification code.
        error += setOf("HardcodedText", "SetTextI18n")
    }

    testOptions {
        unitTests.isReturnDefaultValues = true
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(JvmTarget.JVM_17)
        freeCompilerArgs.addAll(
            "-opt-in=kotlinx.coroutines.ExperimentalCoroutinesApi",
            "-opt-in=androidx.compose.material3.ExperimentalMaterial3Api",
        )
    }
}

// Wire generates Kotlin for every .proto under the shared ../../proto tree.
// java_package = "org.tether.proto.v1" is taken from the .proto options.
wire {
    sourcePath {
        srcDir("../../proto")
    }
    kotlin {
        // Plain Kotlin data classes; no Android Parcelable, no gRPC.
        android = false
    }
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.ktx)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.lifecycle.process)
    implementation(libs.androidx.navigation.compose)
    implementation(libs.androidx.datastore.preferences)

    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.ui.graphics)
    implementation(libs.androidx.compose.ui.tooling.preview)
    implementation(libs.androidx.compose.material3)
    implementation(libs.androidx.compose.material.icons.extended)
    debugImplementation(libs.androidx.compose.ui.tooling)

    implementation(libs.androidx.camera.core)
    implementation(libs.androidx.camera.camera2)
    implementation(libs.androidx.camera.lifecycle)
    implementation(libs.androidx.camera.view)
    implementation(libs.zxing.core)

    implementation(libs.kotlinx.coroutines.core)
    implementation(libs.kotlinx.coroutines.android)
    implementation(libs.kotlinx.serialization.json)

    // Framework stubs for the shell helper (org.tether.shell); not packaged.
    compileOnly(project(":hidden-api"))

    testImplementation(libs.junit)
    testImplementation(libs.kotlinx.coroutines.test)
}
