package org.simplelive.danmaku

import uniffi.simple_live_ffi.ChatBatch
import uniffi.simple_live_ffi.ChatDetail
import uniffi.simple_live_ffi.ChatItem
import uniffi.simple_live_ffi.ChatUpdate
import uniffi.simple_live_ffi.OverlayConfig
import uniffi.simple_live_ffi.createOverlayLayout

/** 手机本地样本每秒 5 条。第 0、75、150… 条普通消息各附一条有效期 10 秒的置顶演示。 */
internal val replayRows: ReplayRows? = ReplayRows { config, items, seed, first, now ->
    val paidIndex = if (config.superChats) items.indices.firstOrNull { (first + it) % 75 == 0L } else null
    if (!config.messages && paidIndex == null) return@ReplayRows null
    val paid = if (paidIndex == null) null else ChatDetail.SuperChat(
        "demo-$seed-${first + paidIndex}", "模拟观众", "本地演示 · 这条置顶留言将在 10 秒后消失",
        30, now, now + 10, 0xff45b9e7.toInt(), 0xff3371c6.toInt(),
    )
    // 不重复实现正则或屏蔽词语义。有独立规则时，用一次性 Rust 句柄只取过滤通过的索引。
    val accepted = if (config.blocked.isEmpty() && config.patterns.isEmpty()) null else {
        val input = if (paid == null) items else items + ChatItem(paid.text, paid.color, "top")
        val filter = OverlayConfig(320f, 180f, 16, 100, config.blocked, config.patterns)
        createOverlayLayout(filter)?.use { it.prepare(1, 0, input)?.toSet() } ?: return@ReplayRows null
    }
    val rows = buildList<ChatDetail> {
        for (index in items.indices) {
            if (config.messages && (accepted == null || index in accepted)) {
                add(ChatDetail.Message(index, "观众 ${(first + index) % 12 + 1}"))
            }
            if (index == paidIndex && paid != null && (accepted == null || items.size in accepted)) add(paid)
        }
    }
    if (rows.isEmpty()) null else ChatUpdate(ChatBatch(items, 0), false, config.revision, rows)
}
