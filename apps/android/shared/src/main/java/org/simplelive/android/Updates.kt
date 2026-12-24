package org.simplelive.android

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executors
import uniffi.simple_live_ffi.AppUpdateStatus
import uniffi.simple_live_ffi.TvUpdateApk
import uniffi.simple_live_ffi.checkAppUpdate
import uniffi.simple_live_ffi.checkTvUpdate
import uniffi.simple_live_ffi.uniffiEnsureInitialized

internal data class UpdatePrompt(
    val version: String,
    val versionCode: Long,
    val notes: String,
    val page: String,
    val apk: TvUpdateApk? = null,
)

internal data class UpdateUiState(
    val checking: Boolean = false,
    val status: String? = null,
    val prompt: UpdatePrompt? = null,
    val manualPage: String? = null,
    val autoCheck: Boolean = true,
)

internal fun UpdatePrompt.dialogMessage(currentVersion: String): String = buildString {
    append("当前版本 $currentVersion")
    if (apk != null) {
        append("　·　安装包 %.1f MB".format(apk.size.toDouble() / (1024 * 1024)))
        append("\n下载完成后将打开系统安装界面。")
    }
    if (notes.isNotBlank()) {
        append("\n\n")
        append(notes)
    }
    if (apk == null) append("\n\n前往 GitHub 发布页下载安装包。")
}

internal fun openReleasePage(context: Context, url: String): Boolean {
    if (!url.startsWith("https://github.com/")) return false
    val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).apply {
        if (context !is Activity) addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
    return try {
        context.startActivity(intent)
        true
    } catch (_: ActivityNotFoundException) {
        false
    } catch (_: SecurityException) {
        false
    }
}

/** 手机与 TV 共用的更新检查状态机，不包含 Compose 依赖。 */
internal class AppUpdates(
    context: Context,
    private val tv: Boolean,
    private val versionCode: Long,
) {
    private val prefs = context.applicationContext.getSharedPreferences("updates", Context.MODE_PRIVATE)
    private val main = Handler(Looper.getMainLooper())
    private val executor = Executors.newSingleThreadExecutor()
    private val listeners = CopyOnWriteArrayList<(UpdateUiState) -> Unit>()
    private var startedAuto = false
    private val delayed = Runnable { check(manual = false) }

    var state = UpdateUiState(autoCheck = prefs.getBoolean("auto_update_check", true))
        private set

    fun addListener(listener: (UpdateUiState) -> Unit) {
        listeners.add(listener)
        listener(state)
    }

    fun removeListener(listener: (UpdateUiState) -> Unit) {
        listeners.remove(listener)
    }

    fun setAutoCheck(enabled: Boolean) {
        prefs.edit().putBoolean("auto_update_check", enabled).apply()
        publish(state.copy(autoCheck = enabled))
    }

    fun scheduleAutoCheck() {
        if (startedAuto || !state.autoCheck || state.checking) return
        startedAuto = true
        main.postDelayed(delayed, 2_000L)
    }

    fun check(manual: Boolean, onDone: ((UpdateUiState) -> Unit)? = null) {
        if (state.checking || (!manual && !state.autoCheck)) {
            if (manual) onDone?.invoke(state)
            return
        }
        main.removeCallbacks(delayed)
        startedAuto = true
        publish(state.copy(checking = true, prompt = null, manualPage = null, status = "正在检查新版本…"))
        val abis = Build.SUPPORTED_ABIS.toList()
        executor.execute {
            val (result, apk) = runCatching {
                uniffiEnsureInitialized()
                if (tv) {
                    val check = checkTvUpdate(versionCode.toULong(), abis)
                    check.status to check.apk
                } else {
                    checkAppUpdate(false, versionCode.toULong(), abis) to null
                }
            }.getOrElse { null to null }
            main.post {
                val next = if (!manual && !state.autoCheck) {
                    UpdateUiState(autoCheck = false)
                } else {
                    when (result) {
                        is AppUpdateStatus.UpToDate -> UpdateUiState(
                            status = if (manual) "当前已是最新版本" else null,
                            autoCheck = state.autoCheck,
                        )
                        is AppUpdateStatus.Available -> UpdateUiState(
                            status = "发现新版本 ${result.version}",
                            prompt = UpdatePrompt(
                                version = result.version,
                                versionCode = result.versionCode.toLong(),
                                notes = result.notes,
                                page = result.page,
                                apk = apk,
                            ),
                            autoCheck = state.autoCheck,
                        )
                        is AppUpdateStatus.Manual -> UpdateUiState(
                            status = "无法确认更新，请到发布页手动核对",
                            manualPage = result.page,
                            autoCheck = state.autoCheck,
                        )
                        is AppUpdateStatus.Unavailable, null -> UpdateUiState(
                            status = if (manual) "检查失败，请稍后重试" else null,
                            autoCheck = state.autoCheck,
                        )
                    }
                }
                publish(next)
                onDone?.invoke(next)
            }
        }
    }

    fun consumePrompt(): UpdatePrompt? {
        val current = state.prompt ?: return null
        publish(state.copy(prompt = null))
        return current
    }

    fun cancel() {
        main.removeCallbacks(delayed)
        listeners.clear()
    }

    private fun publish(next: UpdateUiState) {
        state = next
        listeners.forEach { it(next) }
    }
}
