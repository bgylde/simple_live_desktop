package org.simplelive.mobile

import android.content.Context
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.zIndex
import org.simplelive.android.Exchange
import org.simplelive.android.WebDav
import kotlin.math.roundToInt

private enum class Panel {
    ABOUT, ACCOUNT, SYNC, STYLE, ORDER, PLAYBACK, MESSAGES, FOLLOW, TIMER, OTHER, LICENSES,
}

@Composable
internal fun MineScreen(
    app: MobileApp, history: () -> Unit, parse: () -> Unit,
    exchange: Exchange, dav: WebDav, modifier: Modifier = Modifier,
) {
    // 切换横竖屏、分屏或折叠状态仅改变列表是否并排显示，详情留在同一个组合位置。
    var panel by rememberSaveable { mutableStateOf<Panel?>(null) }
    var disclaimer by rememberSaveable { mutableStateOf(false) }
    val links = LocalUriHandler.current
    fun back() {
        panel = when (panel) {
            Panel.LICENSES -> Panel.ABOUT
            else -> null
        }
    }
    fun project() {
        runCatching { links.openUri("https://github.com/xiaoyaocz/simple_live_desktop") }
            .onFailure { app.notice("没有可打开项目主页的浏览器") }
    }
    BackHandler(panel != null) { back() }
    val menuScroll = rememberScrollState()
    BoxWithConstraints(modifier.fillMaxSize()) {
        val wide = maxWidth >= 840.dp
        Row(Modifier.fillMaxSize()) {
            if (wide || panel == null) {
                Column(
                    (if (wide) Modifier.width(324.dp) else Modifier.weight(1f))
                        .verticalScroll(menuScroll).padding(horizontal = 8.dp, vertical = 12.dp),
                ) {
                    @Composable fun link(icon: ImageVector, title: String, target: Panel) {
                        MenuLink(icon, title, active = wide && target == panel) { panel = target }
                    }
                    ListItem(
                        headlineContent = { Text("Simple Live", style = MaterialTheme.typography.titleLarge) },
                        supportingContent = { Text("简简单单看直播") },
                        leadingContent = { Image(painterResource(R.drawable.logo), null, Modifier.size(56.dp)) },
                        trailingContent = { Icon(Icons.Outlined.ChevronRight, null) },
                        modifier = Modifier.clip(MaterialTheme.shapes.medium).clickable { panel = Panel.ABOUT }
                    )
                    DividerLine()
                    MenuLink(Icons.Outlined.History, "观看记录", action = history)
                    DividerLine()
                    link(Icons.Outlined.AccountCircle, "账号管理", Panel.ACCOUNT)
                    link(Icons.Outlined.Devices, "数据同步", Panel.SYNC)
                    MenuLink(Icons.Outlined.Link, "链接解析", action = parse)
                    DividerLine()
                    link(Icons.Outlined.DarkMode, "外观设置", Panel.STYLE)
                    link(Icons.Outlined.Home, "主页设置", Panel.ORDER)
                    link(Icons.Outlined.PlayCircle, "直播设置", Panel.PLAYBACK)
                    link(Icons.Outlined.Subtitles, "弹幕设置", Panel.MESSAGES)
                    link(Icons.Outlined.FavoriteBorder, "关注设置", Panel.FOLLOW)
                    link(Icons.Outlined.Timer, "定时关闭", Panel.TIMER)
                    link(Icons.Outlined.Apps, "其他设置", Panel.OTHER)
                    DividerLine()
                    MenuLink(Icons.Outlined.Info, "免责声明") { disclaimer = true }
                    MenuLink(Icons.Outlined.Code, "开源主页", action = ::project)
                }
                if (wide) VerticalDivider()
            }
            if (wide || panel != null) {
                Box(Modifier.weight(1f).fillMaxHeight(), contentAlignment = Alignment.TopCenter) {
                    Box(Modifier.widthIn(max = 760.dp).fillMaxSize()) {
                        key(panel) {
                            when (panel) {
                                Panel.ACCOUNT -> Accounts(app, ::back)
                                Panel.SYNC -> SyncPage(app, exchange, dav, ::back)
                                Panel.STYLE -> AppearanceSettings(app, ::back)
                                Panel.ORDER -> OrderSettings(app, ::back)
                                Panel.PLAYBACK -> PlaybackSettings(app, ::back)
                                Panel.MESSAGES -> MessagePreferences(app, ::back)
                                Panel.FOLLOW -> FollowSettings(app, ::back)
                                Panel.TIMER -> AutoExitSettings(app, ::back)
                                Panel.OTHER -> OtherSettings(app, ::back)
                                Panel.LICENSES -> Licenses(app, ::back)
                                Panel.ABOUT, null -> {
                                    var updateState by remember { mutableStateOf(app.updates.state) }
                                    DisposableEffect(app.updates) {
                                        val listener: (org.simplelive.android.UpdateUiState) -> Unit = { updateState = it }
                                        app.updates.addListener(listener)
                                        onDispose { app.updates.removeListener(listener) }
                                    }
                                    SettingsPage("关于", if (panel == null) null else ::back) {
                                        Column(Modifier.fillMaxWidth().padding(vertical = 28.dp),
                                            horizontalAlignment = Alignment.CenterHorizontally) {
                                            Image(painterResource(R.drawable.logo), null, Modifier.size(88.dp))
                                            Spacer(Modifier.height(12.dp))
                                            Text("Simple Live", style = MaterialTheme.typography.headlineSmall)
                                            Text("版本 ${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})",
                                                color = MaterialTheme.colorScheme.onSurfaceVariant)
                                        }
                                        OptionGroup("版本更新") {
                                            MenuLink(
                                                Icons.Outlined.SystemUpdate,
                                                "检查更新",
                                                updateState.status ?: "点击检查最新正式版",
                                                enabled = !updateState.checking,
                                            ) { app.updates.check(manual = true) }
                                            updateState.manualPage?.let { page ->
                                                MenuLink(Icons.Outlined.OpenInNew, "打开发布页", "手动核对安装包") {
                                                    if (!org.simplelive.android.openReleasePage(app, page)) {
                                                        app.notice("没有可打开项目主页的浏览器")
                                                    }
                                                }
                                            }
                                            ListItem(
                                                headlineContent = { Text("启动时自动检查更新") },
                                                supportingContent = { Text("仅检查 Android 手机和平板正式版") },
                                                trailingContent = {
                                                    Switch(updateState.autoCheck, onCheckedChange = null)
                                                },
                                                modifier = Modifier.clip(MaterialTheme.shapes.medium)
                                                    .toggleable(updateState.autoCheck, role = Role.Switch) {
                                                        app.updates.setAutoCheck(it)
                                                    },
                                            )
                                        }
                                        OptionGroup("开源信息") {
                                            MenuLink(Icons.Outlined.Description, "开源许可", "GPL-3.0-only 和第三方声明") {
                                                panel = Panel.LICENSES
                                            }
                                            MenuLink(Icons.Outlined.Code, "开源主页", action = ::project)
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if (disclaimer) Statement { disclaimer = false }
}

@Composable
internal fun FirstRunStatement(app: MobileApp) {
    val prefs = remember(app) { app.getSharedPreferences("introduction", Context.MODE_PRIVATE) }
    var show by remember(prefs) { mutableStateOf(!prefs.getBoolean("read", false)) }
    if (show) Statement {
        show = false
        prefs.edit().putBoolean("read", true).apply()
    }
}

@Composable
private fun Statement(close: () -> Unit) {
    AlertDialog(
        onDismissRequest = close,
        title = { Text("免责声明") },
        text = {
            Text("Simple Live 是开源直播客户端，内容和服务由各直播平台提供。请遵守所在地区的法律及平台使用规则。" +
                "\n\n直播画质、线路、弹幕和账号功能会受平台与网络情况影响。关注、观看记录和设置保存在本机，请在卸载前备份。" +
                "\n\n仅与可信设备同步，妥善保管导出文件。作者倡议将本项目用于非商业用途，软件许可为 GPL-3.0-only。",
                Modifier.verticalScroll(rememberScrollState()))
        },
        confirmButton = { TextButton(onClick = close) { Text("我知道了") } },
    )
}

@Composable
private fun DividerLine() {
    HorizontalDivider(Modifier.padding(horizontal = 12.dp, vertical = 4.dp),
        color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = .55f))
}

@Composable
internal fun MenuLink(
    icon: ImageVector, title: String, summary: String? = null, active: Boolean = false,
    enabled: Boolean = true, action: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    ListItem(
        headlineContent = { Text(title) },
        supportingContent = summary?.let { { Text(it) } },
        leadingContent = { Icon(icon, null) },
        trailingContent = { Icon(Icons.Outlined.ChevronRight, null) },
        colors = ListItemDefaults.colors(
            containerColor = if (active) colors.secondaryContainer else Color.Transparent,
            headlineColor = if (active) colors.onSecondaryContainer else colors.onSurface,
        ),
        modifier = Modifier.alpha(if (enabled) 1f else .38f).clip(MaterialTheme.shapes.medium)
            .clickable(enabled = enabled, onClick = action),
    )
}

@Composable
internal fun SettingsPage(
    title: String, back: (() -> Unit)?,
    belowTitle: @Composable () -> Unit = {},
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(Modifier.fillMaxSize()) {
        if (back != null) DetailHeader(title, back)
        else Text(title, Modifier.padding(16.dp), style = MaterialTheme.typography.titleLarge)
        belowTitle()
        Column(Modifier.fillMaxWidth().weight(1f).verticalScroll(rememberScrollState())
            .padding(start = 12.dp, end = 12.dp, bottom = 24.dp), content = content)
    }
}

@Composable
internal fun PreferenceSwitch(title: String, checked: Boolean, update: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().toggleable(checked, role = Role.Switch, onValueChange = update)
        .heightIn(min = 56.dp).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(title, Modifier.weight(1f))
        Switch(checked, onCheckedChange = null)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun AppearanceSettings(app: MobileApp, back: () -> Unit) {
    val current = LocalAppearance.current
    SettingsPage("外观设置", back) {
        OptionGroup("显示主题") {
            listOf("跟随系统", "浅色模式", "深色模式").forEachIndexed { index, title ->
                val checked = index == current.mode
                Row(Modifier.fillMaxWidth().selectable(checked, role = Role.RadioButton) {
                    current.copy(mode = index).save(app)
                }.heightIn(min = 52.dp).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                    RadioButton(checked, onClick = null)
                    Text(title, Modifier.padding(start = 16.dp))
                }
            }
        }
        OptionGroup("主题颜色") {
            if (Build.VERSION.SDK_INT >= 31) {
                PreferenceSwitch("动态取色", current.dynamic) { current.copy(dynamic = it).save(app) }
            }
            if (!current.dynamic || Build.VERSION.SDK_INT < 31) {
                FlowRow(Modifier.padding(10.dp)) {
                    swatches.forEach { (seed, label) ->
                        val selected = seed == current.seed
                        val color = Color(seed)
                        Box(Modifier.size(48.dp).clip(MaterialTheme.shapes.medium)
                            .semantics { contentDescription = label }
                            .selectable(selected, role = Role.RadioButton) { current.copy(seed = seed).save(app) }
                            .padding(5.dp).background(color, MaterialTheme.shapes.small), Alignment.Center) {
                            if (selected) Icon(Icons.Outlined.Check, null,
                                tint = if (color.luminance() > .35f) Color.Black else Color.White)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun OrderSettings(app: MobileApp, back: () -> Unit) {
    val style = LocalAppearance.current
    SettingsPage("主页设置", back) {
        Text("长按拖动或点箭头调整顺序。下次启动时默认打开首项。", Modifier.padding(12.dp),
            style = MaterialTheme.typography.bodyMedium)
        OptionGroup("主页排序") {
            OrderRows(style.homeOrder) { style.copy(homeOrder = it).save(app) }
        }
        OptionGroup("平台排序") {
            OrderRows(style.siteOrder) { style.copy(siteOrder = it).save(app) }
        }
        TextButton(onClick = { style.copy(homeOrder = pageLabels.keys.toList(), siteOrder = defaultSites).save(app) }) {
            Text("恢复默认顺序")
        }
    }
}

@Composable
private fun OrderRows(order: List<String>, save: (List<String>) -> Unit) {
    order.forEachIndexed { index, id ->
        key(id) {
            val label = pageLabels[id] ?: platforms.getValue(id).first
            var height by remember { mutableIntStateOf(1) }
            var drag by remember { mutableFloatStateOf(0f) }
            fun move(target: Int) {
                if (target == index) return
                val next = order.toMutableList()
                next.add(target, next.removeAt(index))
                save(next)
            }
            Row(Modifier.fillMaxWidth().onSizeChanged { height = it.height.coerceAtLeast(1) }
                .zIndex(if (drag == 0f) 0f else 1f)
                .offset { IntOffset(0, drag.roundToInt()) }
                .background(if (drag == 0f) Color.Transparent else MaterialTheme.colorScheme.secondaryContainer)
                .pointerInput(order) {
                    detectDragGesturesAfterLongPress(
                        onDragCancel = { drag = 0f },
                        onDragEnd = {
                            move((index + (drag / height).roundToInt()).coerceIn(order.indices))
                            drag = 0f
                        },
                        onDrag = { change, delta ->
                            change.consume()
                            drag = (drag + delta.y).coerceIn(-index * height.toFloat(), (order.lastIndex - index) * height.toFloat())
                        },
                    )
                }.heightIn(min = 52.dp).padding(start = 16.dp, end = 4.dp),
                verticalAlignment = Alignment.CenterVertically) {
                val logo = platforms[id]?.second
                if (logo != null) Image(painterResource(logo), null, Modifier.size(24.dp))
                else Icon(navigationIcons.getValue(id), null)
                Text(label, Modifier.weight(1f).padding(start = 12.dp))
                Icon(Icons.Outlined.DragHandle, "长按拖动排序")
                IconButton(enabled = index > 0, onClick = { move(index - 1) }) { Icon(Icons.Outlined.KeyboardArrowUp, "上移$label") }
                IconButton(enabled = index < order.lastIndex, onClick = { move(index + 1) }) {
                    Icon(Icons.Outlined.KeyboardArrowDown, "下移$label")
                }
            }
        }
    }
}
