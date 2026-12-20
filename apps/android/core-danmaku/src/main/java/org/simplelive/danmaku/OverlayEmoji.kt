package org.simplelive.danmaku

private fun pictograph(code: Int) = code in 0x1F000..0x1FAFF || code in 0x2600..0x27BF ||
    code in 0x2300..0x23FF || code in 0x2B00..0x2BFF

private fun label(code: Int) = when (code) {
    0x1F304, 0x1F305 -> "[日出]"
    0x1F306, 0x1F307 -> "[日落]"
    0x2600 -> "[太阳]"
    0x1F319 -> "[月亮]"
    0x2764, 0x1F49B, 0x1F49C, 0x1F499, 0x1F49A -> "[爱心]"
    0x1F44D -> "[赞]"
    else -> "[表情]"
}

/** 仅生成弹幕和房间信息的显示文字，原文用于存储和过滤。老系统按整组探测表情字形。 */
fun overlayEmoji(text: String, hasGlyph: (String) -> Boolean): String {
    var result: StringBuilder? = null
    var copied = 0
    var end = 0
    while (end < text.length) {
        val start = end
        val base = text.codePointAt(start)
        end += Character.charCount(base)
        if (!pictograph(base) && (end == text.length || text[end] != '\uFE0F' && text[end] != '\u20E3')) continue

        // 两个区域指示符组成一面旗帜。肤色、变体、键帽、标签旗帜和 ZWJ 序列一起替换。
        if (base in 0x1F1E6..0x1F1FF && end < text.length && text.codePointAt(end) in 0x1F1E6..0x1F1FF) {
            end += 2
        }
        while (end < text.length) {
            val code = text.codePointAt(end)
            when {
                code == 0xFE0E || code == 0xFE0F || code == 0x20E3 ||
                    code in 0x1F3FB..0x1F3FF || code in 0xE0020..0xE007F -> end += Character.charCount(code)
                code == 0x200D && end + 1 < text.length && pictograph(text.codePointAt(end + 1)) ->
                    end += 1 + Character.charCount(text.codePointAt(end + 1))
                else -> break
            }
        }
        if (hasGlyph(text.substring(start, end))) continue
        val out = result ?: StringBuilder(text.length).also { result = it }
        out.append(text, copied, start).append(label(base))
        copied = end
    }
    return result?.append(text, copied, text.length)?.toString() ?: text
}
