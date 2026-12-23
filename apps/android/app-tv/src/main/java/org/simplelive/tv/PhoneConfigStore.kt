package org.simplelive.tv

import android.content.SharedPreferences
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

internal data class TvOptions(val saved: Map<PhoneOption, Int>, val backup: List<PhoneChange>)

internal class PhonePlan(val before: TvOptions, val source: PhoneConfig?) {
    val undo = source == null
    val changes = if (source == null) reversiblePhoneChanges(before.saved, before.backup)
        else phoneChanges(before.saved, source.values)

    fun summary() = buildString {
        for (change in changes) appendLine(change.describe(undo))
        if (source != null) {
            appendLine("将更新 ${changes.size} 项，已相同 ${source.values.size - changes.size} 项。")
            if (source.incompatible.isNotEmpty()) {
                appendLine(source.incompatible.joinToString("、") { it.title } + "没有对应档位，保留电视原值。")
            }
            appendLine("跳过其他偏好 ${source.skipped} 项，不导入屏蔽词和账号数据。")
            if (changes.isNotEmpty()) append("保留原文件。仅可撤销最近一次偏好导入。")
        } else if (before.backup.isEmpty()) {
            append("没有可撤销的导入。")
        } else {
            append("将恢复 ${changes.size} 项，保留导入后改动的 ${before.backup.size - changes.size} 项。")
        }
    }.trim()
}

/** 复用 TV 偏好所有者。撤销记录只含四个字段中实际更改的项，-1 表示原来未保存。 */
internal class PhoneConfigStore(private val data: SharedPreferences) {
    enum class Result { WRITTEN, NO_CHANGES, CHANGED, FAILED }

    companion object {
        private val lock = ReentrantLock()

        /** 编辑菜单不能在主线程等待磁盘写入。 */
        fun tryEdit(action: () -> Unit): Boolean {
            if (!lock.tryLock()) return false
            try {
                action()
                return true
            } finally {
                lock.unlock()
            }
        }
    }

    private val PhoneOption.oldKey get() = "phoneUndo.v1.$key.old"
    private val PhoneOption.newKey get() = "phoneUndo.v1.$key.new"

    private fun snapshot(): TvOptions {
        val saved = mutableMapOf<PhoneOption, Int>()
        val backup = mutableListOf<PhoneChange>()
        for (field in PhoneOption.entries) {
            if (data.contains(field.key)) {
                val value = if (field == PhoneOption.ENABLED) {
                    if (data.getBoolean(field.key, true)) 1 else 0
                } else data.getInt(field.key, field.default)
                require(value in field.choices)
                saved[field] = value
            }
            if (data.contains(field.newKey)) {
                val old = data.getInt(field.oldKey, -2)
                val new = data.getInt(field.newKey, -2)
                require((old == -1 || old in field.choices) && new in field.choices)
                backup.add(PhoneChange(field, old.takeUnless { it == -1 }, new))
            }
        }
        return TvOptions(saved, backup)
    }

    fun preview(source: PhoneConfig?) = lock.withLock { PhonePlan(snapshot(), source) }

    /** 该方法只允许在工作线程调用。读回来源并检查预览基线后再提交。 */
    fun commit(plan: PhonePlan, current: PhoneConfig?): Result = lock.withLock {
        if (plan.changes.isEmpty()) return Result.NO_CHANGES
        if (snapshot() != plan.before ||
            (plan.source == null && current != null) ||
            (plan.source != null && (current == null || !plan.source.matches(current)))) return Result.CHANGED

        val changed = plan.changes.associate { it.field to if (plan.undo) it.before else it.after }
        val backup = if (plan.undo) emptyList() else plan.changes
        if (write(changed, backup)) return Result.WRITTEN

        // SharedPreferences.commit 即使返回失败也可能已发布内存值。恢复旧值及上次可撤销记录。
        write(changed.keys.associateWith { plan.before.saved[it] }, plan.before.backup)
        Result.FAILED
    }

    private fun write(values: Map<PhoneOption, Int?>, backup: List<PhoneChange>): Boolean {
        val edit = data.edit()
        for (field in PhoneOption.entries) edit.remove(field.oldKey).remove(field.newKey)
        for (change in backup) {
            edit.putInt(change.field.oldKey, change.before ?: -1)
            edit.putInt(change.field.newKey, change.after)
        }
        for ((field, value) in values) {
            when {
                value == null -> edit.remove(field.key)
                field == PhoneOption.ENABLED -> edit.putBoolean(field.key, value == 1)
                else -> edit.putInt(field.key, value)
            }
        }
        return edit.commit()
    }
}
