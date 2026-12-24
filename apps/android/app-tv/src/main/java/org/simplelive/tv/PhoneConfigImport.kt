package org.simplelive.tv

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.net.Uri
import android.os.Handler
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.result.ActivityResultLauncher
import androidx.activity.result.contract.ActivityResultContracts
import org.simplelive.android.notice
import java.io.InputStream
import java.util.concurrent.Executors

/** 只读用户通过系统选择器授权的单个文件。无路径扫描、持久 URI 授权或网络导入入口。 */
internal class PhoneConfigImport(
    private val host: Activity,
    data: SharedPreferences,
    private val open: (Uri) -> InputStream = { checkNotNull(host.contentResolver.openInputStream(it)) },
) {
    private val store = PhoneConfigStore(data)
    private var picker: ActivityResultLauncher<Array<String>>? = null
    private var selecting = false
    @Volatile private var generation = 0
    internal var dialog: TvModal? = null
        private set

    private companion object {
        val files = Executors.newSingleThreadExecutor()
        val main = Handler(Looper.getMainLooper())
    }

    fun register(owner: ComponentActivity) {
        check(owner === host && picker == null)
        val local = object : ActivityResultContracts.OpenDocument() {
            override fun createIntent(context: Context, input: Array<String>): Intent =
                super.createIntent(context, input).putExtra(Intent.EXTRA_LOCAL_ONLY, true)
        }
        picker = owner.registerForActivityResult(local) { uri ->
            if (!selecting) return@registerForActivityResult
            selecting = false
            if (uri != null) preview(uri)
        }
    }

    fun choose() {
        val launcher = picker ?: return
        if (selecting) return
        selecting = true
        try {
            launcher.launch(arrayOf("application/json", "text/plain", "application/octet-stream"))
        } catch (_: ActivityNotFoundException) {
            selecting = false
            host.notice("本机没有可用的本地文件选择器")
        } catch (_: SecurityException) {
            selecting = false
            host.notice("系统未允许选择本地文件")
        }
    }

    fun stop() {
        generation++
        val active = dialog
        dialog = null
        active?.dismiss()
    }

    private fun show(next: TvModal) {
        if (host.isFinishing || host.isDestroyed) return
        val old = dialog
        dialog = next
        old?.dismiss()
        next.setOnDismissListener { if (dialog === next) stop() }
        next.show()
    }

    private fun read(uri: Uri?) = uri?.let { open(it).use(PhoneConfig::read) }

    private fun <T> work(title: String, cancellable: Boolean, task: (Int) -> T, done: (T) -> Unit) {
        val token = ++generation
        val busy = TvBusyModal(
            host = host,
            title = title,
            message = "请稍候…",
            cancellable = cancellable,
            onCancelClick = { stop() },
        )
        show(busy)
        files.execute {
            if (token != generation) return@execute
            val result = runCatching { task(token) }
            main.post {
                if (generation != token || dialog?.isShowing != true) return@post
                result.fold(done) {
                    stop()
                    host.notice("无法读取或保存偏好，请检查文件版本、格式、大小和存储空间")
                }
            }
        }
    }

    internal fun preview(uri: Uri?) {
        if (uri != null && uri.scheme != "content") return host.notice("请用系统文件选择器打开本地配置")
        work("正在检查偏好…", true, { store.preview(read(uri)) }) { plan ->
            val title = if (plan.undo) "撤销上次偏好导入" else "旧版手机弹幕偏好预览"
            val stats = listOf(
                TvPreviewModal.StatCard(if (plan.undo) "待恢复" else "待导入", plan.changes.size.toString(), sky),
            )
            lateinit var modal: TvPreviewModal
            modal = TvPreviewModal(
                host = host,
                title = title,
                stats = stats,
                message = plan.summary(),
                positiveText = if (plan.changes.isEmpty()) null else if (plan.undo) "确认恢复" else "确认导入",
                negativeText = if (plan.changes.isEmpty()) "关闭" else "取消",
                onPositive = {
                    if (modal === dialog && dialog?.isShowing == true && !host.isFinishing && !host.isDestroyed) {
                        apply(plan, uri)
                    }
                },
            )
            show(modal)
        }
    }

    private fun apply(plan: PhonePlan, uri: Uri?) {
        work("正在核对并保存…", false, { token ->
            val current = read(uri)
            if (token != generation) PhoneConfigStore.Result.CHANGED else store.commit(plan, current)
        }) { result ->
            stop()
            host.notice(when (result) {
                PhoneConfigStore.Result.WRITTEN ->
                    if (plan.undo) "已恢复 ${plan.changes.size} 项偏好" else "已导入 ${plan.changes.size} 项偏好"
                PhoneConfigStore.Result.NO_CHANGES -> "没有需要更改的偏好"
                PhoneConfigStore.Result.CHANGED -> "文件或电视偏好已变化，请重新预览"
                PhoneConfigStore.Result.FAILED -> "保存失败，请检查存储空间并重新核对偏好"
            })
        }
    }
}
