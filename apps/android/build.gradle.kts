import com.android.build.api.variant.ApplicationAndroidComponentsExtension
import org.gradle.api.artifacts.component.ModuleComponentIdentifier

plugins {
    id("com.android.application") version "9.3.1" apply false
    id("com.android.library") version "9.3.1" apply false
}

// 单架构体积抽测与日常四架构包分目录，不覆盖已验签的 APK 和许可清单。
val outputRoot = if (providers.gradleProperty("legacyUpgradeCheck").orNull == "true") {
    val allowed = setOf(":app-tv:assembleDebug", ":app-tv:assembleDebugAndroidTest")
    require(gradle.startParameter.taskNames.isNotEmpty() && gradle.startParameter.taskNames.all { it in allowed }) {
        "旧版覆盖验证只允许单独组装 TV 调试包"
    }
    "legacy-upgrade"
} else if (providers.gradleProperty("separateAbiOutput").orNull == "true") {
    val abi = providers.gradleProperty("abis").orNull
    require(abi in setOf("arm64-v8a", "armeabi-v7a", "x86", "x86_64")) {
        "单架构输出请用 -Pabis 指定一个 ABI"
    }
    "abi/$abi"
} else "build"

allprojects {
    layout.buildDirectory.set(rootProject.file("../../target/android/$outputRoot/$name"))
}

val demoAssets = tasks.register<Exec>("demoAssets") {
    workingDir(rootProject.file("../.."))
    commandLine(providers.gradleProperty("python").getOrElse("python"), "tools/android-fixtures.py")
    inputs.file(rootProject.file("../../tools/android-fixtures.py"))
    outputs.dir(rootProject.file("../../target/android/demo"))
}

// 签名凭据只从本地忽略目录读取。没有配置时，保留干净检出的未签名构建。
val signingDir = rootProject.file("signing")
val releaseSigning by lazy {
    val file = signingDir.resolve("release.properties")
    require(file.isFile) { "本地正式签名缺少 signing/release.properties" }
    java.util.Properties().apply { file.reader(Charsets.UTF_8).use { load(it) } }
}

// JNA 5.17 的 Structure 使用 Map.computeIfAbsent，API 23 上应用和独立测试 APK 都需要回移实现。
val desugarJdk = "com.android.tools:desugar_jdk_libs:2.1.5"
subprojects {
    pluginManager.withPlugin("com.android.library") {
        dependencies.add("coreLibraryDesugaring", desugarJdk)
    }
    pluginManager.withPlugin("com.android.application") {
        // 回移类由 L8 单独写入 DEX，不会出现在普通运行时依赖列表中。
        dependencies.add("coreLibraryDesugaring", desugarJdk)
        val desugar = configurations.detachedConfiguration(dependencies.create(desugarJdk)).apply {
            isTransitive = false
        }
        val androidComponents = extensions.getByType<ApplicationAndroidComponentsExtension>()
        if (signingDir.isDirectory && providers.gradleProperty("legacyUpgradeCheck").orNull != "true") {
            val module = project.name
            androidComponents.finalizeDsl { android ->
                fun required(key: String) = requireNotNull(releaseSigning.getProperty(key)?.takeIf { it.isNotBlank() }) {
                    "本地正式签名缺少配置项 $key"
                }
                val signing = android.signingConfigs.create("release") {
                    storeFile = signingDir.resolve(required("$module.storeFile"))
                    keyAlias = required("$module.keyAlias")
                    storePassword = releaseSigning.getProperty("$module.storePassword") ?: required("storePassword")
                    keyPassword = releaseSigning.getProperty("$module.keyPassword") ?: storePassword
                }
                android.buildTypes.getByName("release").signingConfig = signing
            }
        }
        val abis = providers.gradleProperty("abis").getOrElse("arm64-v8a,armeabi-v7a,x86,x86_64")
        // 许可收集使用 cargo metadata --offline，干净环境先获取锁定的目标依赖。
        val prepareNotices = tasks.register<Exec>("prepareNoticeDependencies") {
            val targets = mapOf("arm64-v8a" to "aarch64-linux-android", "armeabi-v7a" to "armv7-linux-androideabi",
                "x86" to "i686-linux-android", "x86_64" to "x86_64-linux-android")
            workingDir(rootProject.file("../.."))
            commandLine("cargo", "fetch", "--locked")
            abis.split(",").forEach { args("--target", targets.getValue(it)) }
            if (gradle.startParameter.isOffline) args("--offline")
        }

        androidComponents.onVariants { variant ->
            variant.sources.res!!.addStaticSourceDirectory(rootProject.file("shared/src/main/res").path)
            variant.sources.kotlin!!.addStaticSourceDirectory(rootProject.file("shared/src/main/java").path)
            val name = variant.name
            val suffix = name.replaceFirstChar { it.uppercase() }
            val report = layout.buildDirectory.file("generated/$name.tsv").get().asFile
            val runtime = configurations.getByName("${name}RuntimeClasspath").incoming.artifactView {
                componentFilter { it is ModuleComponentIdentifier }
            }
            val collect = tasks.register("collect${suffix}Artifacts") {
                inputs.files(runtime.files)
                inputs.files(desugar)
                outputs.file(report)
                doLast {
                    report.parentFile.mkdirs()
                    val artifacts = runtime.artifacts.artifacts + desugar.incoming.artifacts.artifacts
                    report.writeText(artifacts.map { artifact ->
                        val module = artifact.id.componentIdentifier as ModuleComponentIdentifier
                        listOf(module.group, module.module, module.version, artifact.file.absolutePath).joinToString("\t")
                    }.distinct().sorted().joinToString("\n", postfix = "\n"))
                }
            }
            val repo = rootProject.file("../..")
            val dest = layout.buildDirectory.dir("generated/notices/$name").get().asFile
            val notices = tasks.register<Exec>("generate${suffix}Notices") {
                dependsOn(collect, prepareNotices)
                workingDir(repo)
                inputs.files(report, runtime.files)
                inputs.property("abiList", abis)
                inputs.files(fileTree(repo) {
                    include("tools/package/notices/**", "tools/package/notices.py", "tools/android-native.py",
                        "tools/android-notices.py", "LICENSE", "THIRD_PARTY_NOTICES.md", "Cargo.lock", "Cargo.toml",
                        "crates/*/Cargo.toml")
                })
                outputs.dir(dest)
                commandLine(providers.gradleProperty("python").getOrElse("python"), "-X", "utf8",
                    "tools/android-notices.py", "--artifacts", report, "--abis", abis, "--out", dest)
            }
            variant.sources.assets!!.addStaticSourceDirectory(dest.path)
            tasks.matching { it.name == "pre${suffix}Build" }.configureEach { dependsOn(notices) }
        }

        androidComponents.onVariants(androidComponents.selector().withBuildType("debug")) { variant ->
            variant.sources.assets!!.addStaticSourceDirectory(rootProject.file("../../target/android/demo").path)
        }
        tasks.matching { it.name == "preDebugBuild" }.configureEach { dependsOn(demoAssets) }
    }
}
