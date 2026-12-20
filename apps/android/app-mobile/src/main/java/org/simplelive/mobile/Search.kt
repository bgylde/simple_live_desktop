package org.simplelive.mobile

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleStartEffect
import org.simplelive.android.publicMessage
import org.simplelive.bridge.RequestSlot
import uniffi.simple_live_ffi.RoomInfo

/** 输入只驻留在当前搜索页。先识别分享文案，不能把含查询参数的链接发给搜索服务。 */
internal class SearchState(site: String, initialAnchors: Boolean = false) {
    private val request = RequestSlot()
    var text by mutableStateOf("")
    var anchors by mutableStateOf(initialAnchors)
    var results by mutableStateOf(SiteShelf(initial = site))
    var submitted by mutableStateOf(false)
    var busy by mutableStateOf(false)

    fun cancel() {
        request.cancel()
        busy = false
    }

    fun submit(app: MobileApp, direct: Boolean) {
        val input = text.trim()
        val current = results.selected ?: return
        if (input.isBlank()) return
        busy = true
        request.run({ it.resolveShare(input) }, {
            busy = false
            app.notice(it.publicMessage())
        }) { room ->
            busy = false
            if (app.session != null) return@run
            when {
                room != null -> app.open(room)
                direct && validRoomId(input) -> app.open(RoomInfo(current, input, "", "", "", "", 0, false))
                direct -> app.notice("请输入房间号或直播间链接")
                input.length > 128 -> app.notice("关键词不能超过 128 个字符")
                else -> {
                    results = SiteShelf(initial = current, query = input, anchors = anchors)
                    submitted = true
                }
            }
        }
    }
}

@Composable
internal fun SearchScreen(app: MobileApp, state: SearchState, back: (() -> Unit)?) {
    val focus = remember { FocusRequester() }
    val focusManager = LocalFocusManager.current
    var menu by remember { mutableStateOf(false) }
    LifecycleStartEffect(state) { onStopOrDispose { state.cancel() } }
    fun submit(direct: Boolean = false) {
        focusManager.clearFocus()
        state.submit(app, direct)
    }
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 6.dp, vertical = 5.dp),
            verticalAlignment = Alignment.CenterVertically) {
            OutlinedTextField(
                state.text, onValueChange = {
                    if (it.length <= 8192) {
                        state.cancel()
                        state.text = it
                        if (it.isBlank()) state.submitted = false
                    }
                },
                Modifier.weight(1f).focusRequester(focus), singleLine = true, shape = CircleShape,
                textStyle = MaterialTheme.typography.bodyLarge,
                placeholder = { Text("搜点什么吧", maxLines = 1) },
                leadingIcon = {
                    Box {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            if (back != null) IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "返回") }
                            else Spacer(Modifier.width(14.dp))
                            Row(Modifier.clickable { menu = true }.heightIn(min = 48.dp),
                                verticalAlignment = Alignment.CenterVertically) {
                                Text(if (state.anchors) "主播" else "房间", style = MaterialTheme.typography.labelLarge)
                                Icon(Icons.Default.ArrowDropDown, "搜索类型")
                            }
                        }
                        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                            listOf("房间", "主播").forEachIndexed { index, label ->
                                DropdownMenuItem(text = { Text(label) }, onClick = {
                                    menu = false
                                    state.anchors = index == 1
                                    if (state.text.isNotBlank()) submit()
                                })
                            }
                        }
                    }
                },
                trailingIcon = {
                    IconButton(onClick = { submit() }, enabled = state.text.isNotBlank() && !state.busy) {
                        Icon(Icons.Default.Search, "搜索")
                    }
                },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { submit() }),
            )
        }
        if (state.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        val input = state.text.trim()
        if (!state.anchors && (validRoomId(input) || input.contains("://"))) {
            TextButton(onClick = { submit(true) }, enabled = !state.busy,
                modifier = Modifier.align(Alignment.End).padding(horizontal = 10.dp)) {
                Text("按房间号或链接进入")
            }
        }
        DirectoryPager(app, state.results, null, { _, _ -> }, showResults = state.submitted) {
            Column(Modifier.fillMaxWidth().weight(1f).verticalScroll(rememberScrollState()).padding(24.dp),
                horizontalAlignment = Alignment.CenterHorizontally) {
                Icon(Icons.Default.Search, null, Modifier.size(40.dp), tint = MaterialTheme.colorScheme.primary)
                Spacer(Modifier.height(10.dp))
                Text("选择平台，搜索直播间或主播", style = MaterialTheme.typography.titleMedium)
                Spacer(Modifier.height(5.dp))
                Text("也可以粘贴直播间分享链接", style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
    LaunchedEffect(state) {
        if (back != null && state.text.isEmpty()) focus.requestFocus()
    }
}
