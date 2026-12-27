plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

// The key lives outside the repository: -Pbreeze.keystore=<file> with its
// password in the file named like it plus ".password".
val keystore = providers.gradleProperty("breeze.keystore").orNull?.let(::file)

android {
    namespace = "io.github.xsobhi.breezerdp"
    compileSdk = 35
    defaultConfig {
        applicationId = "io.github.xsobhi.breezerdp"
        minSdk = 26
        targetSdk = 35
        versionCode = 6
        versionName = "0.3.1"
        ndk { abiFilters += "arm64-v8a" }
    }
    signingConfigs {
        if (keystore != null) create("release") {
            storeFile = keystore
            storePassword = file("$keystore.password").readText().trim()
            keyAlias = "breezerdp"
            keyPassword = storePassword
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.findByName("release")
        }
    }
    buildFeatures { compose = true }
    // The Rust library is stripped by cargo; there is no NDK strip tool for this machine.
    packaging { jniLibs { keepDebugSymbols += "**/*.so"; useLegacyPackaging = true } }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    testOptions {
        unitTests.isIncludeAndroidResources = true
        // -Pbreeze.shots=<folder> draws the screens there (needs an x86_64 JVM, see ScreensTest).
        unitTests.all { test ->
            // Robolectric reads file descriptor numbers.
            test.jvmArgs("--add-opens", "java.base/java.io=ALL-UNNAMED")
            providers.gradleProperty("breeze.shots").orNull?.let {
                test.systemProperty("breeze.shots", it)
                test.systemProperty("robolectric.graphicsMode", "NATIVE")
                providers.gradleProperty("breeze.testJvm").orNull?.let { jvm ->
                    test.executable = jvm
                    // Under qemu only the simple compiler and collector hold up.
                    test.maxHeapSize = "2g"
                    test.jvmArgs("-XX:TieredStopAtLevel=1", "-XX:+UseSerialGC")
                }
                test.outputs.upToDateWhen { false }
            }
        }
    }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2024.09.03"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.9.2")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.robolectric:robolectric:4.14.1")
    testImplementation(platform("androidx.compose:compose-bom:2024.09.03"))
    testImplementation("androidx.compose.ui:ui-test-junit4")
}
