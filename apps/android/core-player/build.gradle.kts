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

val profile = providers.gradleProperty("matrixProfile").orNull
val testMedia = layout.buildDirectory.dir("generated/testMedia").get().asFile
val collectTestMedia = tasks.register<Sync>("collectTestMedia") {
    dependsOn(":demoAssets")
    into(testMedia)
    from(rootProject.file("../../target/android/demo"))
    if (profile != null) {
        val base = profile.removeSuffix("-hevc")
        require(base in setOf("720p", "1080p30", "1080p60", "4k"))
        val media = rootProject.file("../../target/android-matrix/$profile")
        val hevc = base != profile
        val required = listOf("SHA256SUMS") + if (hevc) listOf("hevc.flv", "hevc-legacy.flv") else emptyList()
        for (name in required) {
            require(media.resolve(name).isFile) {
                "$name 缺失，请运行 python tools/android-media-matrix.py --profiles $base" +
                    if (hevc) " --hevc" else ""
            }
        }
        from(media)
    }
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
