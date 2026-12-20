package org.simplelive.player

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.Build
import android.os.Handler

/** 两个后端共用同一焦点请求。已放弃的请求即使迟到也不能恢复播放。 */
@Suppress("DEPRECATION")
internal class AudioFocus(
    private val context: Context,
    private val handler: Handler,
    private val onChange: (Int) -> Unit,
) {
    private val audio = context.getSystemService(AudioManager::class.java)
    private var active: Listener? = null
    private var request: AudioFocusRequest? = null

    private inner class Listener : BroadcastReceiver(), AudioManager.OnAudioFocusChangeListener {
        override fun onAudioFocusChange(change: Int) {
            handler.post { if (active === this) onChange(change) }
        }

        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action == AudioManager.ACTION_AUDIO_BECOMING_NOISY) {
                onAudioFocusChange(AudioManager.AUDIOFOCUS_LOSS)
            }
        }
    }

    fun acquire(): Boolean {
        if (active != null) return true
        val listener = Listener()
        val result = if (Build.VERSION.SDK_INT >= 26) {
            val focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE)
                        .build()
                )
                .setWillPauseWhenDucked(true)
                .setOnAudioFocusChangeListener(listener, handler)
                .build()
            request = focus
            audio.requestAudioFocus(focus)
        } else {
            audio.requestAudioFocus(listener, AudioManager.STREAM_MUSIC, AudioManager.AUDIOFOCUS_GAIN)
        }
        if (result != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
            request = null
            return false
        }
        active = listener
        val filter = IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY)
        if (Build.VERSION.SDK_INT >= 33) {
            context.registerReceiver(listener, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            context.registerReceiver(listener, filter)
        }
        return true
    }

    fun abandon() {
        val listener = active ?: return
        active = null
        context.unregisterReceiver(listener)
        if (Build.VERSION.SDK_INT >= 26) {
            request?.let { audio.abandonAudioFocusRequest(it) }
            request = null
        } else {
            audio.abandonAudioFocus(listener)
        }
    }
}
