package org.simplelive.mobile

import android.content.Intent
import android.graphics.Rect
import android.os.Bundle
import android.os.SystemClock
import android.view.Choreographer
import android.view.InputDevice
import android.view.MotionEvent
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityNodeInfo.ACTION_CLICK
import android.view.accessibility.AccessibilityNodeInfo.ACTION_LONG_CLICK
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.*
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** 只访问目标应用当前活动窗口，不输出页面树、控件值和输入内容。 */
internal class MobileUi(private val existingHost: ComponentActivity? = null) {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val context = inst.targetContext
    private var host: ComponentActivity? = null

    fun show(content: @Composable () -> Unit): ComponentActivity {
        check(host == null)
        val activity = existingHost ?: run {
            val intent = Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            inst.startActivitySync(intent) as ComponentActivity
        }
        host = activity
        inst.runOnMainSync {
            activity.setContent {
                MaterialTheme {
                    Surface(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing)) {
                        content()
                    }
                }
            }
        }
        inst.waitForIdleSync()
        return activity
    }

    fun close() {
        val activity = host ?: return
        host = null
        if (activity === existingHost) return
        inst.runOnMainSync { activity.finish() }
        waitUntil("空白宿主未释放") { activity.isDestroyed }
    }

    fun activeWindowPackage(): String? = inst.uiAutomation.rootInActiveWindow?.packageName?.toString()

    fun waitUntil(reason: String, condition: () -> Boolean) {
        val end = SystemClock.uptimeMillis() + 10_000L
        do {
            if (condition()) return
            SystemClock.sleep(80)
        } while (SystemClock.uptimeMillis() < end)
        throw AssertionError(reason)
    }

    private fun find(match: (AccessibilityNodeInfo) -> Boolean): AccessibilityNodeInfo? {
        val root = inst.uiAutomation.rootInActiveWindow ?: return null
        if (root.packageName != context.packageName) return null
        val queue = ArrayDeque<AccessibilityNodeInfo>()
        queue.add(root)
        while (queue.isNotEmpty()) {
            val node = queue.removeFirst()
            if (node.className == "android.webkit.WebView") continue
            if (node.isVisibleToUser && match(node)) return node
            repeat(node.childCount) { node.getChild(it)?.let(queue::addLast) }
        }
        return null
    }

    private fun target(label: String) = find {
        it.text?.toString() == label || it.contentDescription?.toString() == label
    }

    private fun targetContaining(label: String) = find {
        it.text?.toString()?.contains(label) == true || it.contentDescription?.toString()?.contains(label) == true
    }

    fun has(label: String) = target(label) != null

    fun hasContaining(label: String) = targetContaining(label) != null

    /** Compose 文字节点自身可能可用，但其父按钮已禁用。 */
    fun enabled(label: String): Boolean {
        var node: AccessibilityNodeInfo? = waitFor(label)
        while (node != null) {
            if (!node.isEnabled) return false
            node = node.parent
        }
        return true
    }

    fun waitFor(label: String): AccessibilityNodeInfo {
        var found: AccessibilityNodeInfo? = null
        waitUntil("未找到目标控件") {
            found = target(label)
            found != null
        }
        return checkNotNull(found)
    }

    fun waitForContaining(label: String): AccessibilityNodeInfo {
        var found: AccessibilityNodeInfo? = null
        waitUntil("未找到包含目标文字的控件") {
            found = targetContaining(label)
            found != null
        }
        return checkNotNull(found)
    }

    fun scrollTo(label: String) {
        if (has(label)) return
        val action = AccessibilityNodeInfo.ACTION_SCROLL_FORWARD
        waitUntil("找不到可向下滚动的列表") {
            has(label) || find { node -> node.isScrollable && node.actionList.any { it.id == action } }
                ?.performAction(action) == true
        }
        waitFor(label)
    }

    fun waitGone(label: String) = waitUntil("控件仍然可见") { !has(label) }

    private fun activate(label: String, action: Int, waitForIdle: Boolean = true) {
        waitUntil("目标控件不能执行指定操作") {
            var node = target(label)
            while (node != null) {
                val current = node
                if (!current.isEnabled) return@waitUntil false
                if (current.actionList.any { it.id == action }) return@waitUntil current.performAction(action)
                node = current.parent
            }
            false
        }
        if (waitForIdle) inst.waitForIdleSync()
    }

    fun tap(label: String, waitForIdle: Boolean = true) = activate(label, ACTION_CLICK, waitForIdle)

    fun longPress(label: String) = activate(label, ACTION_LONG_CLICK)

    fun waitGoneContaining(label: String) = waitUntil("包含目标文字的控件仍然可见") { targetContaining(label) == null }

    fun input(value: String) {
        val args = Bundle().apply {
            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, value)
        }
        waitUntil("未能在输入框填写合成内容") {
            find { it.isEditable && it.isEnabled }?.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args) == true
        }
        // ACTION_SET_TEXT 返回时可能尚未重组，单独等待主线程空闲无法保证下一帧已到达。
        val frame = CountDownLatch(1)
        inst.runOnMainSync { Choreographer.getInstance().postFrameCallback { frame.countDown() } }
        check(frame.await(3, TimeUnit.SECONDS)) { "输入后没有收到绘制帧" }
        inst.waitForIdleSync()
    }

    fun bounds(label: String) = Rect().also { waitFor(label).getBoundsInScreen(it) }

    /** 坐标从本应用当前可见控件的屏幕边界取得，供横滑删除、拖动排序等真实手势使用。 */
    fun drag(x: Int, y: Int, toX: Int, toY: Int) {
        val root = checkNotNull(inst.uiAutomation.rootInActiveWindow)
        check(root.packageName == context.packageName)
        val start = SystemClock.uptimeMillis()
        fun send(action: Int, progress: Float) {
            val event = MotionEvent.obtain(start, SystemClock.uptimeMillis(), action,
                x + (toX - x) * progress, y + (toY - y) * progress, 0)
            try {
                event.source = InputDevice.SOURCE_TOUCHSCREEN
                check(inst.uiAutomation.injectInputEvent(event, true))
            } finally {
                event.recycle()
            }
        }
        send(MotionEvent.ACTION_DOWN, 0f)
        repeat(15) {
            SystemClock.sleep(22)
            send(MotionEvent.ACTION_MOVE, (it + 1) / 15f)
        }
        send(MotionEvent.ACTION_UP, 1f)
        inst.waitForIdleSync()
    }
}
