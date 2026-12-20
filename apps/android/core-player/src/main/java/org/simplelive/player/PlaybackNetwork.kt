package org.simplelive.player

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.ConnectivityManager
import android.net.Network
import android.os.Build

/** 只在一次网络故障的退避或无网等待期间订阅。事件只是提示，实际重试前重新查询默认网络。 */
internal interface PlaybackNetwork {
    fun available(): Boolean
    fun observe(changed: () -> Unit): AutoCloseable?
}

internal class AndroidPlaybackNetwork(private val context: Context) : PlaybackNetwork {
    private val manager by lazy { context.getSystemService(ConnectivityManager::class.java) }

    override fun available(): Boolean = try {
        // 系统未提供状态时沿用原来的有限退避，不能把未知当作永久断网。
        manager?.let { it.activeNetwork != null } ?: true
    } catch (_: RuntimeException) {
        true
    }

    @Suppress("DEPRECATION")
    override fun observe(changed: () -> Unit): AutoCloseable? {
        return try {
            val service = manager ?: return null
            val unregister: () -> Unit
            if (Build.VERSION.SDK_INT >= 24) {
                val callback = object : ConnectivityManager.NetworkCallback() {
                    override fun onAvailable(network: Network) = changed()
                    override fun onLost(network: Network) = changed()
                }
                service.registerDefaultNetworkCallback(callback)
                unregister = { service.unregisterNetworkCallback(callback) }
            } else {
                // 按能力监听可能在默认路由切换前就收到 onAvailable，且之后不再通知。
                // Android 6 仅在退避期间动态监听默认连接变化，状态仍由 available() 复查。
                val receiver = object : BroadcastReceiver() {
                    override fun onReceive(context: Context, intent: Intent) = changed()
                }
                context.registerReceiver(receiver, IntentFilter(ConnectivityManager.CONNECTIVITY_ACTION))
                unregister = { context.unregisterReceiver(receiver) }
            }
            AutoCloseable {
                try {
                    unregister()
                } catch (_: RuntimeException) {
                    // 控制器在解除注册前已经撤销了监听身份。
                }
            }
        } catch (_: RuntimeException) {
            null
        }
    }
}

/** 单次自动恢复的剩余时间，使用与 Handler 一致的单调时钟，等待过程不重新申请重试预算。 */
internal class RetryDelay(private var remainingMs: Long) {
    private var sinceMs: Long? = null

    /** null 表示暂停计时，0 表示网络可用且退避结束。重复事件只扣除实际经过的时间。 */
    fun update(nowMs: Long, running: Boolean): Long? {
        sinceMs?.let { remainingMs = (remainingMs - (nowMs - it).coerceAtLeast(0)).coerceAtLeast(0) }
        sinceMs = if (running) nowMs else null
        return if (running) remainingMs else null
    }
}
