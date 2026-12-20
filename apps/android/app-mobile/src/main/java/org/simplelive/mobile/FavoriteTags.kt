@file:OptIn(ExperimentalFoundationApi::class, ExperimentalMaterial3Api::class)

package org.simplelive.mobile

import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.zIndex
import uniffi.simple_live_ffi.RoomInfo
import java.util.UUID

@Composable
internal fun TagManager(feed: FollowFeed, close: () -> Unit) {
    val tags = feed.tags
    var edit by remember(tags) { mutableStateOf<FollowTag?>(null) }
    var remove by remember(tags) { mutableStateOf<FollowTag?>(null) }
    TagSheet(close) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            Text("标签管理", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
            TextButton(onClick = close) { Text("完成") }
        }
        HorizontalDivider()
        TextButton(onClick = { edit = FollowTag(UUID.randomUUID().toString(), "") }, enabled = !feed.saving,
            modifier = Modifier.padding(horizontal = 8.dp)) {
            Icon(Icons.Outlined.Add, null)
            Text("添加标签")
        }
        Text("长按标签改名，拖动右侧手柄排序。长按关注列表中的主播设置标签。",
            Modifier.padding(horizontal = 16.dp, vertical = 4.dp), style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        key(tags) {
            TagList(tags, feed.saving, { edit = it }, { remove = it }, feed::save)
        }
    }
    remove?.let { target ->
        LibraryConfirm("删除标签", "删除「${target.name}」后，组内主播会保留在全部关注中。", { remove = null }) {
            feed.save(tags - target)
        }
    }
    edit?.let { target ->
        var name by remember(target) { mutableStateOf(target.name) }
        val value = name.trim()
        val adding = target.name.isEmpty()
        val duplicate = value in listOf("全部", "直播中", "未开播") || tags.any { it.id != target.id && it.name == value }
        val invalid = value.toByteArray().size > 512 || value.any(Char::isISOControl)
        val allowed = !feed.saving && !duplicate && !invalid && value.isNotBlank() && value != target.name
        fun save() {
            if (!allowed) return
            feed.save(if (adding) tags + target.copy(name = value) else tags.map {
                if (it.id == target.id) it.copy(name = value) else it
            })
            edit = null
        }
        AlertDialog(onDismissRequest = { edit = null },
            title = { Text(if (adding) "添加标签" else "修改标签") },
            text = {
                OutlinedTextField(name, { name = it.take(512) }, singleLine = true, label = { Text("标签名称") },
                    isError = duplicate || invalid,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                    keyboardActions = KeyboardActions(onDone = { save() }),
                    supportingText = {
                        if (duplicate) Text("已有同名标签")
                        else if (invalid) Text("名称过长或包含控制字符")
                    })
            },
            confirmButton = { TextButton(enabled = allowed, onClick = ::save) { Text("保存") } },
            dismissButton = { TextButton(onClick = { edit = null }) { Text("取消") } })
    }
}

@Composable
private fun TagSheet(close: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    val fold = LocalFold.current
    if (fold == null) {
        ModalBottomSheet(onDismissRequest = close,
            sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true), content = content)
        return
    }
    // 有铰链时，标签编辑留在关注页一侧，拖动轨迹不跨越屏幕分隔线。
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false,
        decorFitsSystemWindows = false)) {
        Box(Modifier.fillMaxSize()) {
            Box(Modifier.matchParentSize().clickable(onClick = close))
            val pane = if (fold.vertical) Modifier.width(fold.start).fillMaxHeight()
                else Modifier.height(fold.start).fillMaxWidth()
            Surface(pane) {
                Column(Modifier.windowInsetsPadding(WindowInsets.safeDrawing), content = content)
            }
        }
    }
}

/** 拖动期间只调整界面顺序，松手后一次写入，取消不影响原列表。 */
@Composable
private fun TagList(
    tags: List<FollowTag>, saving: Boolean, edit: (FollowTag) -> Unit, remove: (FollowTag) -> Unit,
    save: (List<FollowTag>) -> Unit,
) {
    val list = rememberLazyListState()
    val order = remember { tags.toMutableStateList() }
    var dragged by remember { mutableStateOf<String?>(null) }
    var center by remember { mutableFloatStateOf(0f) }
    fun moveToPointer() {
        val item = dragged ?: return
        val from = order.indexOfFirst { it.id == item }
        val target = list.layoutInfo.visibleItemsInfo.firstOrNull {
            center >= it.offset && center < it.offset + it.size
        } ?: return
        if (from >= 0 && target.index != from) order.add(target.index, order.removeAt(from))
    }
    val edge = with(LocalDensity.current) { 32.dp.toPx() }
    LaunchedEffect(dragged) {
        if (dragged == null) return@LaunchedEffect
        while (dragged != null) {
            withFrameNanos {}
            val delta = when {
                center < edge -> -edge / 5
                center > list.layoutInfo.viewportEndOffset - edge -> edge / 5
                else -> 0f
            }
            if (delta != 0f && list.scrollBy(delta) != 0f) moveToPointer()
        }
    }
    LazyColumn(Modifier.fillMaxWidth().heightIn(max = 520.dp), state = list) {
        itemsIndexed(if (dragged == null) tags else order, key = { _, tag -> tag.id }) { index, item ->
            fun move(delta: Int): Boolean {
                if (saving || dragged != null || index + delta !in tags.indices) return false
                save(tags.toMutableList().apply { add(index + delta, removeAt(index)) })
                return true
            }
            val active = dragged == item.id
            Row(Modifier.fillMaxWidth().zIndex(if (active) 1f else 0f)
                .graphicsLayer {
                    val position = if (active) list.layoutInfo.visibleItemsInfo.find { it.key == item.id } else null
                    translationY = if (position == null) 0f else center - position.offset - position.size / 2f
                }
                .background(if (active) MaterialTheme.colorScheme.secondaryContainer else Color.Transparent)
                .semantics {
                    customActions = buildList {
                        if (index > 0) add(CustomAccessibilityAction("上移") { move(-1) })
                        if (index < tags.lastIndex) add(CustomAccessibilityAction("下移") { move(1) })
                    }
                }, verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = { remove(item) }, enabled = !saving) {
                    Icon(Icons.Outlined.Delete, "删除${item.name}")
                }
                Text(item.name, Modifier.weight(1f).combinedClickable(enabled = !saving,
                    onClick = { edit(item) }, onLongClick = { edit(item) }, onLongClickLabel = "修改标签")
                    .padding(vertical = 16.dp), maxLines = 2, overflow = TextOverflow.Ellipsis)
                Icon(Icons.Outlined.DragHandle, "拖动${item.name}排序", Modifier.size(52.dp)
                    .pointerInput(saving, item.id) {
                        if (saving) return@pointerInput
                        detectVerticalDragGestures(
                            onDragStart = {
                                val row = list.layoutInfo.visibleItemsInfo.firstOrNull { it.key == item.id }
                                    ?: return@detectVerticalDragGestures
                                order.clear()
                                order.addAll(tags)
                                center = row.offset + row.size / 2f
                                dragged = item.id
                            },
                            onDragCancel = { dragged = null },
                            onDragEnd = {
                                if (dragged == item.id && order != tags) save(order.toList())
                                dragged = null
                            },
                        ) { change, distance ->
                            change.consume()
                            center = (center + distance).coerceIn(0f, (list.layoutInfo.viewportEndOffset - 1f).coerceAtLeast(0f))
                            moveToPointer()
                        }
                    }.padding(14.dp))
            }
        }
    }
}

@Composable
internal fun AssignTag(feed: FollowFeed, room: RoomInfo, manage: () -> Unit, close: () -> Unit) {
    val member = room.memberId
    val groups = feed.tags
    val original = groups.indexOfFirst { member in it.members }
    val list = rememberLazyListState(initialFirstVisibleItemIndex = (original - 1).coerceAtLeast(0))
    var selected by remember(groups) { mutableStateOf(groups.getOrNull(original)?.id) }
    AlertDialog(onDismissRequest = close, title = { Text("设置标签") }, text = {
        Column {
            Text(room.name, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
            LazyColumn(Modifier.fillMaxWidth().heightIn(max = 320.dp), state = list) {
                item { TagChoice("全部（不分组）", selected == null) { selected = null } }
                items(groups, key = { it.id }) { group ->
                    TagChoice(group.name, selected == group.id) { selected = group.id }
                }
            }
            TextButton(onClick = manage) { Text("标签管理") }
        }
    }, confirmButton = {
        TextButton(onClick = {
            feed.save(groups.map { group ->
                when {
                    group.id == selected -> group.copy(members = group.members + member)
                    member in group.members -> group.copy(members = group.members - member)
                    else -> group
                }
            })
            close()
        }, enabled = !feed.saving) { Text("保存") }
    }, dismissButton = { TextButton(onClick = close) { Text("取消") } })
}

@Composable
private fun TagChoice(text: String, selected: Boolean, choose: () -> Unit) {
    Row(Modifier.fillMaxWidth().selectable(selected, role = Role.RadioButton, onClick = choose),
        verticalAlignment = Alignment.CenterVertically) {
        RadioButton(selected, onClick = null, modifier = Modifier.padding(12.dp))
        Text(text, maxLines = 2, overflow = TextOverflow.Ellipsis)
    }
}
