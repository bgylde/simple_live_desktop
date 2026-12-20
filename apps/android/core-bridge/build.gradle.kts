plugins { id("com.android.library") }

val repo = rootProject.file("../..")
val abis = providers.gradleProperty("abis").getOrElse("arm64-v8a,armeabi-v7a,x86,x86_64")
require(abis.split(",").all { it in setOf("arm64-v8a", "armeabi-v7a", "x86", "x86_64") })
val python = providers.gradleProperty("python").getOrElse("python")
val packRelocations = providers.gradleProperty("packRustRelocations").orNull == "true"
val generated = layout.buildDirectory.dir("generated/rust").get().asFile

android {
    namespace = "org.simplelive.bridge"
    compileSdk = 36
    compileOptions { isCoreLibraryDesugaringEnabled = true }
    ndkVersion = "28.2.13676358"
    defaultConfig {
        minSdk = 23
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }
}

val generateBindings = tasks.register<Exec>("generateBindings") {
    workingDir(repo)
    commandLine(python, "tools/android-native.py", "--language", "kotlin", "--out", generated)
}
tasks.matching { it.name == "preBuild" }.configureEach { dependsOn(generateBindings) }

val ndk = androidComponents.sdkComponents.ndkDirectory
androidComponents.onVariants { component ->
    val variant = component.name
    val suffix = variant.replaceFirstChar { it.uppercase() }
    val profile = if (providers.gradleProperty("optimizedRust").orNull == "true") "release" else variant
    val outputProfile = if (packRelocations) "$profile-packed" else profile
    val destination = generated.resolve("$variant/$outputProfile/$abis")
    val assembleRust = tasks.register<Exec>("assembleRust$suffix") {
        workingDir(repo)
        doFirst {
            commandLine(python, "tools/android-native.py", "--ndk", ndk.get().asFile,
                "--profile", profile, "--abis", abis, "--out", destination)
            if (packRelocations) args("--pack-relocations")
        }
    }
    component.sources.kotlin!!.addStaticSourceDirectory(generated.resolve("kotlin").path)
    component.sources.assets!!.addStaticSourceDirectory(generated.resolve("assets").path)
    component.sources.jniLibs!!.addStaticSourceDirectory(destination.resolve("jni").path)
    tasks.matching { it.name == "pre${suffix}Build" }.configureEach { dependsOn(assembleRust) }
}

dependencies {
    api("net.java.dev.jna:jna:5.17.0@aar")
    implementation("androidx.annotation:annotation:1.9.1")
    androidTestImplementation("androidx.test.ext:junit:1.2.1")
    androidTestImplementation("androidx.test:runner:1.6.2")
}
