package org.simplelive.android

import android.annotation.TargetApi
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
import android.os.Build
import android.os.PowerManager

/** 不开启唤醒锁或轮询。电视没有电池时仍可接收系统省电模式和热状态。 */
internal class AndroidPowerSource(private val app: Context) : PlaybackPowerSource {
    override fun subscribe(changed: (PowerReading) -> Unit): PowerSubscription {
        val manager = app.getSystemService(PowerManager::class.java)
        var current = PowerReading()
        var active = true

        fun publish(next: PowerReading) {
            if (!active || current == next) return
            current = next
            changed(next)
        }

        fun saving() = try {
            manager?.isPowerSaveMode == true
        } catch (_: RuntimeException) {
            current.powerSave
        }

        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                if (!active) return
                when (intent.action) {
                    Intent.ACTION_BATTERY_CHANGED -> publish(current.copy(lowBattery = lowBattery(intent)))
                    PowerManager.ACTION_POWER_SAVE_MODE_CHANGED -> publish(current.copy(powerSave = saving()))
                }
            }
        }
        val filter = IntentFilter(Intent.ACTION_BATTERY_CHANGED).apply {
            addAction(PowerManager.ACTION_POWER_SAVE_MODE_CHANGED)
        }
        var registered = false
        val battery = try {
            val sticky = if (Build.VERSION.SDK_INT >= 33) {
                app.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
            } else {
                app.registerReceiver(receiver, filter)
            }
            registered = true
            sticky
        } catch (_: RuntimeException) {
            null
        }
        current = PowerReading(
            lowBattery = battery?.action == Intent.ACTION_BATTERY_CHANGED && lowBattery(battery),
            powerSave = saving(),
        )
        val unbind = if (Build.VERSION.SDK_INT >= 29 && manager != null) {
            AndroidThermal.listen(app, manager) { publish(current.copy(thermal = it)) }
        } else null

        return PowerSubscription(current) {
            active = false
            unbind?.invoke()
            if (registered) {
                try {
                    app.unregisterReceiver(receiver)
                } catch (_: IllegalArgumentException) {
                    // 系统已移除该接收器。
                }
            }
        }
    }

    private fun lowBattery(intent: Intent): Boolean {
        val status = intent.getIntExtra(BatteryManager.EXTRA_STATUS, BatteryManager.BATTERY_STATUS_UNKNOWN)
        return PowerReading.batteryLow(
            present = intent.getBooleanExtra(BatteryManager.EXTRA_PRESENT, true),
            powered = intent.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) != 0 ||
                status == BatteryManager.BATTERY_STATUS_CHARGING || status == BatteryManager.BATTERY_STATUS_FULL,
            systemLow = Build.VERSION.SDK_INT >= 28 && intent.getBooleanExtra(BatteryManager.EXTRA_BATTERY_LOW, false),
            level = intent.getIntExtra(BatteryManager.EXTRA_LEVEL, -1),
            scale = intent.getIntExtra(BatteryManager.EXTRA_SCALE, -1),
        )
    }
}

/** 旧系统不加载 API 29 的监听器类型。缺少温控服务时只使用电池和省电模式。 */
@TargetApi(29)
private object AndroidThermal {
    fun listen(app: Context, manager: PowerManager, changed: (PowerPressure) -> Unit): (() -> Unit)? {
        fun report(status: Int) {
            val pressure = when (status) {
                in PowerManager.THERMAL_STATUS_NONE..PowerManager.THERMAL_STATUS_LIGHT -> PowerPressure.NONE
                PowerManager.THERMAL_STATUS_MODERATE -> PowerPressure.MODERATE
                in PowerManager.THERMAL_STATUS_SEVERE..PowerManager.THERMAL_STATUS_SHUTDOWN -> PowerPressure.SEVERE
                else -> return
            }
            changed(pressure)
        }
        val listener = PowerManager.OnThermalStatusChangedListener(::report)
        try {
            manager.addThermalStatusListener(app.mainExecutor, listener)
        } catch (_: RuntimeException) {
            return null
        }
        try {
            report(manager.currentThermalStatus)
        } catch (_: RuntimeException) {
            // 读取初值失败，仍接收后续热状态事件。
        }
        return {
            try {
                manager.removeThermalStatusListener(listener)
            } catch (_: RuntimeException) {
                // 设备服务可能已断开，本次订阅的回调已失效。
            }
        }
    }
}
