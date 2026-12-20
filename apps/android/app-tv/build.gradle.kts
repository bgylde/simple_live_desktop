import java.security.MessageDigest

plugins { id("com.android.application") }

val abis = providers.gradleProperty("abis").getOrElse("arm64-v8a,armeabi-v7a,x86,x86_64")
val upgradeCheck = providers.gradleProperty("legacyUpgradeCheck").orNull == "true"
val hevcDemo = providers.gradleProperty("tvHevcDemo").orNull == "true"

android {
    namespace = "org.simplelive.tv"
    compileSdk = 36
    compileOptions { isCoreLibraryDesugaringEnabled = true }
    defaultConfig {
        // 只有隔离的旧版覆盖迁移测试需要使用 Flutter TV 的安装标识。
        applicationId = if (upgradeCheck) "com.xycz.simple_live_tv" else "com.simple_live.tv"
        minSdk = 23
        targetSdk = 36
        versionCode = if (upgradeCheck) 10606 else providers.gradleProperty("simpleLiveVersionCode").get().toInt()
        versionName = if (upgradeCheck) "1.6.6-migration-test" else providers.gradleProperty("simpleLiveVersionName").get()
        buildConfigField("boolean", "HEVC_SAMPLES", "false")
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        ndk.abiFilters.addAll(abis.split(","))
    }
    buildFeatures { buildConfig = true }
    if (upgradeCheck) {
        // 只与 target 下隔离构建的 Flutter 调试基线共用测试签名。
        signingConfigs.getByName("debug").storeFile =
            rootProject.file("../../target/flutter-baseline/android/debug.keystore").also { require(it.isFile) }
    }
    buildTypes {
        debug {
            if (!upgradeCheck) applicationIdSuffix = ".debug"
            if (hevcDemo) buildConfigField("boolean", "HEVC_SAMPLES", "true")
        }
    }
}

androidComponents.beforeVariants(androidComponents.selector().withBuildType("release")) {
    if (upgradeCheck) it.enable = false
}

if (hevcDemo) {
    val sample = rootProject.file("../../target/android-matrix/720p-hevc")
    val assets = layout.buildDirectory.dir("generated/hevc-debug")
    val collect = tasks.register<Sync>("collectHevcDemo") {
        from(sample) {
            include("hevc.flv", "hevc-legacy.flv")
            rename { "demo-$it" }
        }
        into(assets)
    }
    val checkSamples = tasks.register("checkHevcDemo") {
        doLast {
            val sums = sample.resolve("SHA256SUMS")
            require(sums.isFile) { "请先运行 python tools/android-media-matrix.py --profiles 720p --hevc" }
            val lines = sums.readLines()
            for (name in listOf("hevc.flv", "hevc-legacy.flv")) {
                val path = sample.resolve(name)
                require(path.isFile && path.length() in 1..16L * 1024 * 1024) {
                    "$name 缺失或大小异常，请运行 python tools/android-media-matrix.py --profiles 720p --hevc"
                }
                val hash = MessageDigest.getInstance("SHA-256").digest(path.readBytes())
                require(hash.joinToString("") { "%02x".format(it) } + "  $name" in lines) {
                    "$name 校验失败，请运行 python tools/android-media-matrix.py --profiles 720p --hevc"
                }
            }
        }
    }
    collect.configure { dependsOn(checkSamples) }
    androidComponents.onVariants(androidComponents.selector().withBuildType("debug")) {
        it.sources.assets!!.addStaticSourceDirectory(assets.get().asFile.path)
    }
    tasks.matching { it.name == "preDebugBuild" }.configureEach { dependsOn(collect) }
}

// 相邻测试频道需要能从解码后的画面区分。仅打进仪器包，不影响通用包或基准素材。
val switchAssets = rootProject.file("../../target/android/tv-switch-fixtures")
val generateSwitchAssets = tasks.register<Exec>("generateSwitchAssets") {
    val script = rootProject.file("../../tools/android-switch-fixtures.py")
    workingDir(rootProject.file("../.."))
    commandLine(providers.gradleProperty("python").getOrElse("python"), script)
    inputs.file(script)
    outputs.dir(switchAssets)
}
androidComponents.onVariants { variant ->
    variant.androidTest?.sources?.assets?.addStaticSourceDirectory(switchAssets.path)
}
tasks.matching { it.name == "preDebugAndroidTestBuild" }.configureEach { dependsOn(generateSwitchAssets) }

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
