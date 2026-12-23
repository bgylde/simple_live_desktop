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

/** 直播间内的站点消息标识可缺失。金额为元，开始与截止时间为 Unix 秒。 */
class SuperChat internal constructor(
    val messageId: String?,
    val price: Int,
    val startTime: Long,
    val endTime: Long,
    val bottomColor: Int,
)

/** sequence 在当前进程内递增，receivedAtMs 为设备单调时间。默认字符串表示不含原文。 */
class ChatLine internal constructor(
    val sequence: Long,
    val receivedAtMs: Long,
    val user: String,
    val text: String,
    val color: Int,
    val superChat: SuperChat?,
)

/** 两种消息单独限量，普通聊天突发时保留仍有效的置顶留言。 */
fun List<ChatLine>.appendChat(batch: List<ChatLine>, unixSeconds: Long): List<ChatLine> {
    val kept = ArrayList<ChatLine>(200)
    val seen = HashSet<String>()
    var regular = 0
    var paid = 0
    for (rows in listOf(batch, this)) {
        for (index in rows.indices.reversed()) {
            val line = rows[index]
            val sc = line.superChat
            if (sc == null) {
                if (regular >= 180) continue
                regular++
            } else {
                if (sc.endTime <= unixSeconds || paid >= 20) continue
                if (!sc.messageId.isNullOrBlank() && !seen.add(sc.messageId)) continue
                paid++
            }
            kept.add(line)
        }
    }
    kept.reverse()
    return kept
}

/** 批次投递时再检查付费留言截止时间，过期项不挤占 UI 历史。 */
internal fun ChatUpdate.lines(arrivedMs: Long, unixSeconds: Long, sequence: () -> Long): List<ChatLine> =
    rows.mapNotNull { row ->
        when (row) {
            is ChatDetail.Message -> batch.items.getOrNull(row.index)?.let { item ->
                ChatLine(sequence(), arrivedMs, row.user, item.text, item.color, null)
            }
            is ChatDetail.SuperChat -> if (row.endTime <= unixSeconds) null else
                ChatLine(sequence(), arrivedMs, row.user, row.text, row.color,
                    SuperChat(row.messageId, row.price, row.startTime, row.endTime, row.bottomColor))
        }
    }
