package org.simplelive.tv

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.widget.Toast
import androidx.core.app.PendingIntentCompat
import androidx.core.content.IntentCompat
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.withResumed
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.simplelive.android.notice

/** Android 6 的安装器不识别 content URI，通过系统会话传递已验证的 APK。 */
internal fun MainActivity.installLegacyUpdate(apk: File) {
    val installer = packageManager.packageInstaller
    val busy = TvBusyModal(this, "正在准备安装…")
    val job = lifecycleScope.launch {
        var sessionId: Int? = null
        try {
            withContext(Dispatchers.IO) {
                val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
                params.setAppPackageName(packageName)
                val id = installer.createSession(params)
                sessionId = id
                installer.openSession(id).use { session ->
                    session.openWrite("base.apk", 0, apk.length()).use { output ->
                        apk.inputStream().use { it.copyTo(output) }
                        session.fsync(output)
                    }
                }
            }
            lifecycle.withResumed {
                if (isFinishing || dialogs.visibleDialog !== busy) return@withResumed
                val id = checkNotNull(sessionId)
                val callback = Intent(this@installLegacyUpdate, LegacyInstallReceiver::class.java)
                val result = checkNotNull(PendingIntentCompat.getBroadcast(this@installLegacyUpdate, id, callback, 0, true))
                installer.openSession(id).use { it.commit(result.intentSender) }
                sessionId = null
            }
        } catch (_: Exception) {
            if (busy.isShowing) notice("无法准备安装，请检查存储空间和系统安装权限")
        } finally {
            sessionId?.let { runCatching { installer.abandonSession(it) } }
            busy.dismiss()
        }
    }
    dialogs.show(busy) { job.cancel() }
}

class LegacyInstallReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_SUCCESS, PackageInstaller.STATUS_FAILURE_ABORTED -> return
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                val confirm = IntentCompat.getParcelableExtra(intent, Intent.EXTRA_INTENT, Intent::class.java)
                if (confirm != null && runCatching {
                    context.startActivity(confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                }.isSuccess) return
            }
        }
        Toast.makeText(context, "安装失败，请检查系统安装权限或从发布页手动更新", Toast.LENGTH_LONG).show()
    }
}
