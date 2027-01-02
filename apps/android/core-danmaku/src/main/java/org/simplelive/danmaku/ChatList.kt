package org.simplelive.danmaku

import uniffi.simple_live_ffi.ChatDetail
import uniffi.simple_live_ffi.ChatUpdate

/** 与屏幕弹幕的配置独立。正则在保存前用 validPatterns 校验。 */
data class ChatOptions(
    val messages: Boolean = true,
    val superChats: Boolean = true,
    val blocked: List<String> = emptyList(),
    val regex: List<String> = emptyList(),
)

/** 直播间内的站点消息标识可缺失。B 站 price 为元，其他站点保留原始单位文本。 */
class SuperChat internal constructor(
    val messageId: String?,
    val price: Int?,
    val startTime: Long,
    val endTime: Long?,
    val bottomColor: Int,
    val priceLabel: String? = price?.let { "¥$it" },
    val placeholder: Boolean = false,
)

/** sequence 在当前进程内递增，receivedAtMs 为设备单调时间。默认字符串表示不含原文。 */
class ChatLine internal constructor(
    val sequence: Long,
    val receivedAtMs: Long,
    val user: String,
    val text: String,
    val color: Int,
    val superChat: SuperChat?,
    val emotes: List<ChatEmote> = emptyList(),
)

/** 两种消息单独限量，普通聊天突发时保留仍有效的置顶留言。 */
fun List<ChatLine>.appendChat(batch: List<ChatLine>, unixSeconds: Long): List<ChatLine> {
    // 语音转写在原行更新，保留展开详情的 key 和首次收到的时间。
    val combined = ArrayList<ChatLine>(size + batch.size)
    combined.addAll(this)
    for (line in batch) {
        val sc = line.superChat
        val index = if (sc != null && sc.price == null && sc.messageId != null) {
            combined.indexOfFirst { it.superChat?.messageId == sc.messageId }
        } else -1
        if (index < 0) {
            combined.add(line)
        } else if (sc != null && !sc.placeholder) {
            val old = combined[index]
            combined[index] = ChatLine(old.sequence, old.receivedAtMs, line.user, line.text, line.color, sc)
        }
    }
    val kept = ArrayList<ChatLine>(200)
    val seen = HashSet<String>()
    var regular = 0
    var paid = 0
    for (index in combined.indices.reversed()) {
        val line = combined[index]
        val sc = line.superChat
        if (sc == null) {
            if (regular >= 180) continue
            regular++
        } else {
            if ((sc.endTime != null && sc.endTime <= unixSeconds) || paid >= 20) continue
            if (!sc.messageId.isNullOrBlank() && !seen.add(sc.messageId)) continue
            paid++
        }
        kept.add(line)
    }
    kept.reverse()
    return kept
}

/** 批次投递时再检查付费留言截止时间，过期项不挤占 UI 历史。 */
internal fun ChatUpdate.lines(arrivedMs: Long, unixSeconds: Long, emotes: Map<Int, List<ChatEmote>> = emptyMap(), sequence: () -> Long): List<ChatLine> =
    rows.mapNotNull { row ->
        when (row) {
            is ChatDetail.Message -> batch.items.getOrNull(row.index)?.let { item ->
                ChatLine(sequence(), arrivedMs, row.user, item.text, item.color, null, emotes[row.index].orEmpty())
            }
            is ChatDetail.Pinned -> if (row.endTime?.let { it <= unixSeconds } == true) null else
                ChatLine(sequence(), arrivedMs, row.user, row.text, row.color,
                    SuperChat(row.messageId, null, row.displayFrom, row.endTime, row.bottomColor,
                        row.priceLabel, row.placeholder))
            is ChatDetail.SuperChat -> if (row.endTime <= unixSeconds) null else
                ChatLine(sequence(), arrivedMs, row.user, row.text, row.color,
                    SuperChat(row.messageId, row.price, row.startTime, row.endTime, row.bottomColor))
        }
    }
