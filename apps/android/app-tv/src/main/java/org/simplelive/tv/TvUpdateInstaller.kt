package org.simplelive.tv

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import androidx.core.net.toUri
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.withResumed
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import okhttp3.Call
import org.simplelive.android.UpdatePrompt
import org.simplelive.android.dialogMessage
import org.simplelive.android.notice
import org.simplelive.android.openReleasePage
import uniffi.simple_live_ffi.TvUpdateApk

internal fun Context.installIntent(versionCode: Long): Intent {
    val uri = FileProvider.getUriForFile(this, "$packageName.updates", updateFile(versionCode))
    return Intent(Intent.ACTION_VIEW)
        .setDataAndType(uri, "application/vnd.android.package-archive")
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
}

internal class TvUpdateInstaller(
    private val host: MainActivity,
    private val newCall: (TvUpdateApk) -> Call = TvUpdateApk::newDownload,
) {
    // 仅在用户已请求安装并离开应用授权时保存，返回后只处理一次。
    var pendingVersion = 0L

    fun show(prompt: UpdatePrompt, failure: String? = null) {
        val apk = prompt.apk
        host.dialogs.show(
            TvUpdateModal(
                host = host,
                title = "发现 Simple Live 新版本 ${prompt.version}",
                message = failure ?: prompt.dialogMessage(BuildConfig.VERSION_NAME),
                pageUrl = prompt.page,
                positiveText = when {
                    apk == null -> "打开发布页"
                    failure != null -> "重新下载"
                    else -> "下载并安装"
                },
                onDownload = apk?.let { { download(prompt, it) } },
            ) {
                if (!openReleasePage(host, prompt.page)) host.notice("此设备没有可打开链接的浏览器")
            }
        )
    }

    private fun download(prompt: UpdatePrompt, apk: TvUpdateApk) {
        val busy = TvBusyModal(host, "正在下载 ${prompt.version}…", "下载完成后将校验安装包，按返回键取消。")
        val call = newCall(apk)
        val job = host.lifecycleScope.launch {
            val failure = withContext(Dispatchers.IO) {
                try {
                    host.downloadTvApk(call, apk, prompt.versionCode) { percent ->
                        host.runOnUiThread {
                            if (busy.isShowing) busy.titleView?.text =
                                if (percent == 100) "正在校验安装包…" else "正在下载 ${prompt.version}　$percent%"
                        }
                    }
                    null
                } catch (_: IllegalArgumentException) {
                    "安装包校验失败。文件不完整或与当前 TV 版不匹配，请重新下载或打开发布页手动更新。"
                } catch (_: Exception) {
                    "下载失败，请检查网络连接和剩余存储空间，或打开发布页手动下载。"
                }
            }
            host.lifecycle.withResumed {
                if (host.isFinishing || host.dialogs.visibleDialog !== busy) return@withResumed
                busy.dismiss()
                if (failure != null) show(prompt, failure) else install(prompt.versionCode)
            }
        }
        host.dialogs.show(busy) {
            job.cancel()
            call.cancel()
        }
    }

    fun resumeInstall() {
        val code = pendingVersion
        pendingVersion = 0L
        if (code > BuildConfig.VERSION_CODE) install(code)
    }

    @Suppress("DEPRECATION")
    private fun canInstall(): Boolean = if (Build.VERSION.SDK_INT >= 26) {
        host.packageManager.canRequestPackageInstalls()
    } else {
        Settings.Secure.getInt(host.contentResolver, Settings.Secure.INSTALL_NON_MARKET_APPS, 1) != 0
    }

    private fun install(code: Long) {
        if (!host.updateFile(code).isFile) {
            host.notice("安装包已被清理，请重新下载")
            return
        }
        if (!canInstall()) {
            host.dialogs.confirm(
                title = "允许安装应用",
                message = if (Build.VERSION.SDK_INT >= 26) {
                    "请在系统的“安装未知应用”设置中允许 Simple Live 安装应用，返回后将继续安装。"
                } else {
                    "请在系统安全设置中允许“未知来源”，返回后将继续安装。此设置对所有应用生效，建议更新后关闭。"
                },
                positiveText = "去设置",
                negativeText = "稍后",
                onPositive = {
                    val opened = openInstallSettings() || launch(Intent(Settings.ACTION_SECURITY_SETTINGS)) ||
                        launch(Intent(Settings.ACTION_SETTINGS))
                    if (opened) pendingVersion = code else host.notice("无法打开授权页面，请在系统设置中手动允许安装")
                },
            )
        } else if (Build.VERSION.SDK_INT < 24) {
            host.installLegacyUpdate(host.updateFile(code))
        } else if (!launch(host.installIntent(code))) {
            host.notice("无法打开系统安装器，请检查设备的安装限制")
        }
    }

    private fun openInstallSettings(): Boolean {
        if (Build.VERSION.SDK_INT < 26) return false
        val source = Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES
        return launch(Intent(source, "package:${host.packageName}".toUri())) || launch(Intent(source))
    }

    private fun launch(intent: Intent): Boolean = try {
        host.startActivity(intent)
        true
    } catch (_: ActivityNotFoundException) {
        false
    } catch (_: SecurityException) {
        false
    }
}
