package org.simplelive.mobile

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.SiteRequest
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

internal const val EXTRA_OPEN_SITE = "org.simplelive.extra.OPEN_SITE"
internal const val EXTRA_OPEN_ROOM_ID = "org.simplelive.extra.OPEN_ROOM_ID"
private const val NOTIFY_CHANNEL_ID = "live_start"
private const val JOB_ID = 4102

internal object FollowNotifyScheduler {
    fun sync(context: Context, enabled: Boolean, intervalMinutes: Int) {
        val scheduler = context.getSystemService(JobScheduler::class.java) ?: return
        if (!enabled) {
            scheduler.cancel(JOB_ID)
            FollowNotifyEngine.reset(context.getSharedPreferences(FollowNotifyEngine.PREFS_NAME, Context.MODE_PRIVATE))
            return
        }
        val minutes = intervalMinutes.coerceAtLeast(15)
        val component = ComponentName(context, FollowNotifyService::class.java)
        val info = JobInfo.Builder(JOB_ID, component)
            .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
            .setPeriodic(minutes * 60_000L)
            .setPersisted(false)
            .build()
        scheduler.schedule(info)
    }
}

class FollowNotifyService : JobService() {
    private val cancelled = AtomicBoolean(false)
    private val executor = Executors.newSingleThreadExecutor()

    override fun onStartJob(params: JobParameters?): Boolean {
        cancelled.set(false)
        val app = application as? MobileApp ?: return false
        val followPrefs = app.followPreferences
        if (!followPrefs.getBoolean("liveNotifyEnabled", false)) return false

        executor.execute {
            try {
                runCheck(app)
            } finally {
                if (params != null) jobFinished(params, false)
            }
        }
        return true
    }

    override fun onStopJob(params: JobParameters?): Boolean {
        cancelled.set(true)
        return true
    }

    override fun onDestroy() {
        cancelled.set(true)
        executor.shutdownNow()
        super.onDestroy()
    }

    private fun runCheck(app: MobileApp) {
        val rooms = runCatching {
            var loaded: List<uniffi.simple_live_ffi.RoomInfo> = emptyList()
            val latch = java.util.concurrent.CountDownLatch(1)
            app.library.run(
                work = { db ->
                    val all = mutableListOf<uniffi.simple_live_ffi.RoomInfo>()
                    var page = 1
                    while (all.size < 200) {
                        val result = db.rooms(false, page++)
                        if (result.rooms.isEmpty()) break
                        all.addAll(result.rooms)
                        if (!result.hasMore) break
                    }
                    all
                },
                failed = { latch.countDown() },
            ) {
                loaded = it
                latch.countDown()
            }
            latch.await(10, java.util.concurrent.TimeUnit.SECONDS)
            loaded
        }.getOrDefault(emptyList())
        if (rooms.isEmpty() || cancelled.get()) return

        val req = SiteRequest()
        val results = mutableListOf<FollowNotifyEngine.StatusItem>()
        try {
            for (room in rooms) {
                if (cancelled.get()) return
                if (room.site !in platforms) continue
                try {
                    val live = req.liveStatus(room.site, room.id)
                    results.add(
                        FollowNotifyEngine.StatusItem(
                            key = "${room.site}/${room.id}",
                            site = room.site,
                            roomId = room.id,
                            name = room.name,
                            title = room.title,
                            live = live,
                        )
                    )
                } catch (_: LiveException.RateLimited) {
                    return
                } catch (_: Throwable) {
                    // 单个房间查询失败不覆盖状态，避免误报。
                }
            }
        } finally {
            req.close()
        }
        if (results.isEmpty() || cancelled.get()) return

        val statePrefs = getSharedPreferences(FollowNotifyEngine.PREFS_NAME, Context.MODE_PRIVATE)
        val started = FollowNotifyEngine.evaluateAndPersist(statePrefs, results)
        if (started.isEmpty()) return
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            return
        }
        val manager = getSystemService(NotificationManager::class.java) ?: return
        if (Build.VERSION.SDK_INT >= 26) {
            manager.createNotificationChannel(
                NotificationChannel(NOTIFY_CHANNEL_ID, "开播提醒", NotificationManager.IMPORTANCE_DEFAULT)
                    .apply { description = "关注的主播开始直播时提醒" }
            )
        }
        started.take(5).forEach { item ->
            val intent = Intent(this, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
                putExtra(EXTRA_OPEN_SITE, item.site)
                putExtra(EXTRA_OPEN_ROOM_ID, item.roomId)
            }
            val pi = PendingIntent.getActivity(
                this,
                item.key.hashCode(),
                intent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            val notification = NotificationCompat.Builder(this, NOTIFY_CHANNEL_ID)
                .setSmallIcon(R.drawable.logo)
                .setContentTitle("${item.name} 开播了")
                .setContentText(item.title.ifBlank { "点击进入直播间观看" })
                .setAutoCancel(true)
                .setContentIntent(pi)
                .build()
            manager.notify(item.key.hashCode(), notification)
        }
    }
}
