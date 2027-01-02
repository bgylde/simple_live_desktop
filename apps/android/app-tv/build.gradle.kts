plugins { id("com.android.application") }

val abis = providers.gradleProperty("abis").getOrElse("arm64-v8a,armeabi-v7a,x86,x86_64")

android {
    namespace = "org.simplelive.tv"
    compileSdk = 36
    compileOptions { isCoreLibraryDesugaringEnabled = true }
    defaultConfig {
        applicationId = "com.simple_live.tv"
        minSdk = 23
        targetSdk = 36
        versionCode = providers.gradleProperty("simpleLiveTvVersionCode")
            .orElse(providers.gradleProperty("simpleLiveVersionCode")).get().toInt()
        versionName = rootProject.extra["simpleLiveVersionName"] as String
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        ndk.abiFilters.addAll(abis.split(","))
    }
    buildFeatures { buildConfig = true }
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
    implementation("androidx.recyclerview:recyclerview:1.4.0")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("io.coil-kt:coil:2.7.0")
    implementation("com.squareup.okhttp3:okhttp:4.12.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.2.1")
    androidTestImplementation("androidx.test:runner:1.6.2")
    androidTestImplementation("androidx.media3:media3-exoplayer:1.6.1")
}
