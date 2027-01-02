plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose") version "2.2.10"
}

android {
    namespace = "org.simplelive.mobile"
    compileSdk = 36

    compileOptions { isCoreLibraryDesugaringEnabled = true }

    defaultConfig {
        applicationId = "com.simple_live.app"
        minSdk = 24
        targetSdk = 36
        versionCode = providers.gradleProperty("simpleLiveMobileVersionCode")
            .orElse(providers.gradleProperty("simpleLiveVersionCode")).get().toInt()
        versionName = rootProject.extra["simpleLiveVersionName"] as String
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        ndk.abiFilters.addAll(providers.gradleProperty("abis")
            .getOrElse("arm64-v8a,armeabi-v7a,x86,x86_64").split(","))
    }

    buildFeatures {
        buildConfig = true
        compose = true
    }
    buildTypes {
        debug { applicationIdSuffix = ".debug" }
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
        }
    }
}

dependencies {
    implementation(project(":core-bridge"))
    implementation(project(":core-player"))
    implementation(project(":core-danmaku"))
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.compose.ui:ui:1.8.3")
    implementation("androidx.compose.foundation:foundation:1.8.3")
    implementation("androidx.compose.material3:material3:1.3.2")
    implementation("androidx.compose.material:material-icons-extended:1.7.8")
    implementation("androidx.window:window:1.4.0")
    implementation("com.google.zxing:core:3.5.3")
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
    implementation("io.coil-kt:coil-compose:2.7.0")
    implementation("com.squareup.okhttp3:okhttp:4.12.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.2.1")
    androidTestImplementation("androidx.test:runner:1.6.2")
}
