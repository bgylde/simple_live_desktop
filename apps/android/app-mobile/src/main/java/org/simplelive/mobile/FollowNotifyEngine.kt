package org.simplelive.mobile

import android.content.SharedPreferences

/** 仅在明确从 offline -> live 跃迁时返回通知列表，首次基线同步不触发批量提醒。 */
internal object FollowNotifyEngine {
    const val PREFS_NAME = "follow_notify_state"
    private const val KEY_INITIALIZED = "initialized"
    private const val KEY_PREFIX = "room:"

    data class StatusItem(
        val key: String,
        val site: String,
        val roomId: String,
        val name: String,
        val title: String,
        val live: Boolean,
    )

    fun computeTransitions(
        previous: Map<String, Boolean>,
        initialized: Boolean,
        current: List<StatusItem>,
    ): List<StatusItem> {
        if (!initialized) return emptyList()
        return current.filter { item ->
            item.live && previous[item.key] == false
        }
    }

    fun evaluateAndPersist(prefs: SharedPreferences, current: List<StatusItem>): List<StatusItem> {
        val initialized = prefs.getBoolean(KEY_INITIALIZED, false)
        val previous = mutableMapOf<String, Boolean>()
        prefs.all.forEach { (k, v) ->
            if (k.startsWith(KEY_PREFIX) && v is Boolean) {
                previous[k.removePrefix(KEY_PREFIX)] = v
            }
        }
        val notify = computeTransitions(previous, initialized, current)
        val editor = prefs.edit().putBoolean(KEY_INITIALIZED, true)
        current.forEach { item ->
            editor.putBoolean(KEY_PREFIX + item.key, item.live)
        }
        editor.apply()
        return notify
    }

    fun reset(prefs: SharedPreferences) {
        prefs.edit().clear().apply()
    }
}
