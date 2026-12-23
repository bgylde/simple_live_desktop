package org.simplelive.danmaku

import uniffi.simple_live_ffi.LiveException

internal enum class ChatIssue(val label: String) {
    RECONNECTING("弹幕重连中"),
    INTERRUPTED("弹幕连接中断"),
    DENIED("站点限制了弹幕访问"),
    UNSUPPORTED("当前直播间不支持弹幕"),
    UNAVAILABLE("弹幕暂不可用"),
}

/** 不转发网络异常、房间信息或原始响应。主动取消不显示故障。 */
internal fun LiveException.chatIssue(): ChatIssue? = when (this) {
    is LiveException.Cancelled -> null
    is LiveException.Network, is LiveException.Timeout -> ChatIssue.INTERRUPTED
    is LiveException.Forbidden, is LiveException.VerificationRequired, is LiveException.RateLimited ->
        ChatIssue.DENIED
    is LiveException.Unsupported -> ChatIssue.UNSUPPORTED
    else -> ChatIssue.UNAVAILABLE
}

/** 只在主线程更新。同一票据下，暂停、缓冲、重排都不能隐式重置协议层的重试预算。 */
internal class ChatStatus {
    var issue: ChatIssue? = null
        private set
    val canSubscribe get() = issue == null || issue == ChatIssue.RECONNECTING

    fun update(value: ChatIssue?) {
        if (canSubscribe) issue = value
    }

    fun pause() {
        if (canSubscribe) issue = null
    }

    fun enable() {
        if (issue == ChatIssue.INTERRUPTED) issue = null
    }
}
