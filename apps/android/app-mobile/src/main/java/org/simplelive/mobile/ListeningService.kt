package org.simplelive.mobile

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import org.simplelive.player.Phase

/** 用户开启听直播后才接管通知和系统按键，不新建播放器或媒体读取句柄。 */
class ListeningService : Service() {
    private val app get() = application as MobileApp
    private var bound: RoomSession? = null
    private lateinit var controls: MediaSession
    private lateinit var lock: PowerManager.WakeLock
    private var last: Pair<Phase, String>? = null

    override fun onCreate() {
        super.onCreate()
        if (Build.VERSION.SDK_INT >= 26) {
            getSystemService(NotificationManager::class.java).createNotificationChannel(
                NotificationChannel(CHANNEL, "听直播", NotificationManager.IMPORTANCE_LOW)
            )
        }
        lock = getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "SimpleLive:Listening")
            .apply { setReferenceCounted(false) }
        controls = MediaSession(this, "Simple Live").apply {
            setCallback(object : MediaSession.Callback() {
                override fun onPlay() { bound?.takeIf { it.phase == Phase.PAUSED }?.togglePlayback() }
                override fun onPause() { bound?.takeIf { it.playing || it.phase == Phase.BUFFERING }?.togglePlayback() }
                override fun onStop() { bound?.let { app.exit(it) } }
            })
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val session = app.session
        if (session == null || !session.listening) {
            stopSelf(startId)
            return START_NOT_STICKY
        }
        if (session !== bound) {
            bound?.serviceChanged = null
            bound = session
            session.serviceChanged = ::update
            controls.isActive = true
            last = null
            update()
        }
        when (intent?.action) {
            TOGGLE -> session.togglePlayback()
            STOP -> app.exit(session)
        }
        return START_NOT_STICKY
    }

    private fun command(action: String) = PendingIntent.getService(
        this, 0, Intent(this, ListeningService::class.java).setAction(action),
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
    )

    @Suppress("DEPRECATION")
    private fun update() {
        val current = bound ?: return
        if (current !== app.session || !current.listening) return
        val key = current.phase to current.title
        if (last == key) return
        last = key
        val state = when (current.phase) {
            Phase.PLAYING -> PlaybackState.STATE_PLAYING
            Phase.PAUSED -> PlaybackState.STATE_PAUSED
            Phase.FAILED -> PlaybackState.STATE_ERROR
            Phase.BUFFERING, Phase.RECOVERING, Phase.PREPARING -> PlaybackState.STATE_BUFFERING
            else -> PlaybackState.STATE_STOPPED
        }
        val active = state == PlaybackState.STATE_PLAYING || state == PlaybackState.STATE_BUFFERING
        if (active && !lock.isHeld) lock.acquire()
        if (!active && lock.isHeld) lock.release()
        controls.setPlaybackState(PlaybackState.Builder()
            .setActions(PlaybackState.ACTION_PLAY_PAUSE or PlaybackState.ACTION_PLAY or
                PlaybackState.ACTION_PAUSE or PlaybackState.ACTION_STOP)
            .setState(state, PlaybackState.PLAYBACK_POSITION_UNKNOWN, if (active) 1f else 0f).build())
        controls.setMetadata(MediaMetadata.Builder()
            .putString(MediaMetadata.METADATA_KEY_TITLE, current.title)
            .putString(MediaMetadata.METADATA_KEY_ARTIST, "Simple Live").build())
        val open = PendingIntent.getActivity(this, 1, Intent(this, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        val builder = if (Build.VERSION.SDK_INT >= 26) Notification.Builder(this, CHANNEL) else Notification.Builder(this)
        val icon = if (active) android.R.drawable.ic_media_pause else android.R.drawable.ic_media_play
        val notification = builder.setSmallIcon(R.drawable.ic_listen)
            .setContentTitle(current.title).setContentText(if (active) "正在听直播" else current.status)
            .setContentIntent(open).setOngoing(true).setOnlyAlertOnce(true).setShowWhen(false)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .addAction(icon, if (active) "暂停" else "播放", command(TOGGLE))
            .addAction(android.R.drawable.ic_menu_close_clear_cancel, "停止", command(STOP))
            .setStyle(Notification.MediaStyle().setMediaSession(controls.sessionToken)
                .setShowActionsInCompactView(0, 1)).build()
        startForeground(17, notification)
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        bound?.let { app.exit(it) }
        stopSelf()
    }

    override fun onDestroy() {
        bound?.serviceEnded()
        bound = null
        controls.isActive = false
        controls.release()
        if (lock.isHeld) lock.release()
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    companion object {
        private const val CHANNEL = "listening"
        private const val TOGGLE = "org.simplelive.mobile.TOGGLE"
        private const val STOP = "org.simplelive.mobile.STOP"
    }
}
