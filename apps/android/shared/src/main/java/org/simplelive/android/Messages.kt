package org.simplelive.android

import android.app.Activity
import android.widget.Toast
import uniffi.simple_live_ffi.LiveException

/** 由宿主（例如 TV 主窗口）提供应用内提示条；未实现时回退到系统 Toast。 */
internal interface NoticeHost {
    fun showNotice(message: String, long: Boolean = false)
}

internal fun Activity.notice(message: String, long: Boolean = false) {
    val host = this as? NoticeHost
    if (host != null) host.showNotice(message, long)
    else Toast.makeText(this, message, if (long) Toast.LENGTH_LONG else Toast.LENGTH_SHORT).show()
}

internal fun Throwable.publicMessage() = when (this) {
    is LiveException.NotFound -> "找不到该直播间"
    is LiveException.Offline -> "主播暂未开播"
    is LiveException.Expired -> "播放地址已失效"
    is LiveException.Forbidden -> "站点限制了访问，请检查登录状态"
    is LiveException.VerificationRequired -> "需要在原站完成验证"
    is LiveException.Network -> "连接失败，请检查网络"
    is LiveException.Timeout -> "连接超时，请稍后重试"
    is LiveException.InvalidInput -> "请检查输入内容"
    is LiveException.RateLimited -> "访问频率受限，请稍后再试"
    is LiveException.Storage -> "本地数据不可用或已变更，请重新加载"
    is LiveException.Unsupported -> "当前没有支持的播放线路"
    is LiveException.Malformed -> "无法识别数据格式"
    else -> "操作未完成，请重试"
}
