package org.simplelive.tv

import java.math.BigDecimal

/** 只接受电视菜单可直接表示的档位。开关在计划内使用 0/1，持久化仍沿用 Boolean。 */
internal enum class PhoneOption(
    val source: String,
    val key: String,
    val title: String,
    val default: Int,
    val choices: List<Int>,
    val suffix: String,
) {
    ENABLED("DanmuEnable", "enabled", "显示弹幕", 1, listOf(0, 1), ""),
    SIZE("DanmuSize", "size", "弹幕字号", 20, listOf(14, 16, 18, 20, 22, 26, 30), " dp"),
    AREA("DanmuArea", "area", "显示区域", 50, listOf(25, 50, 75, 100), "%"),
    OPACITY("DanmuOpacity", "opacity", "不透明度", 85, listOf(30, 50, 70, 85, 100), "%");

    /** 来源为合法数字但电视没有对应档位时返回 null。不能靠四舍五入选中邻近档位。 */
    fun mapNumber(raw: String): Int? {
        require(this != ENABLED && raw.length in 1..48)
        val number = BigDecimal(raw)
        require(number.scale() in -32..32)
        val scaled = if (this == SIZE) number else number.movePointRight(2)
        val range = if (this == SIZE) 8..48 else 10..100
        require(scaled >= range.first.toBigDecimal() && scaled <= range.last.toBigDecimal())
        return choices.firstOrNull { scaled.compareTo(it.toBigDecimal()) == 0 }
    }

    fun show(value: Int?): String {
        val actual = value ?: default
        val label = if (this != ENABLED) "$actual$suffix" else if (actual == 1) "开" else "关"
        return if (value == null) "$label（默认）" else label
    }
}

internal data class PhoneChange(val field: PhoneOption, val before: Int?, val after: Int) {
    fun describe(undo: Boolean): String {
        val old = field.show(before)
        val next = field.show(after)
        return field.title + if (undo) "　$next → $old" else "　$old → $next"
    }
}

internal fun phoneChanges(
    current: Map<PhoneOption, Int>, imported: Map<PhoneOption, Int>,
): List<PhoneChange> = PhoneOption.entries.mapNotNull { field ->
    val next = imported[field] ?: return@mapNotNull null
    val old = current[field]
    if ((old ?: field.default) == next) null else PhoneChange(field, old, next)
}

/** 导入后被用户重设或删除的项仍归用户，不能在撤销时用旧快照覆盖。 */
internal fun reversiblePhoneChanges(
    current: Map<PhoneOption, Int>, previous: List<PhoneChange>,
): List<PhoneChange> = previous.filter { current[it.field] == it.after }
