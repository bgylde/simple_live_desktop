plugins { id("com.android.library") }

android {
    namespace = "org.simplelive.player"
    compileSdk = 36
    compileOptions { isCoreLibraryDesugaringEnabled = true }
    defaultConfig {
        minSdk = 23
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }
}

val testMedia = layout.buildDirectory.dir("generated/testMedia").get().asFile
val collectTestMedia = tasks.register<Sync>("collectTestMedia") {
    dependsOn(":demoAssets")
    into(testMedia)
    from(rootProject.file("../../target/android/demo"))
}

androidComponents.onVariants { variant ->
    variant.androidTest?.sources?.assets?.addStaticSourceDirectory(testMedia.path)
}

tasks.matching { it.name == "preDebugAndroidTestBuild" }.configureEach {
    dependsOn(collectTestMedia)
}

dependencies {
    implementation(project(":core-bridge"))
    implementation("androidx.media3:media3-exoplayer:1.6.1")
    implementation("androidx.media3:media3-exoplayer-hls:1.6.1")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.2.1")
    androidTestImplementation("androidx.test:runner:1.6.2")
}
