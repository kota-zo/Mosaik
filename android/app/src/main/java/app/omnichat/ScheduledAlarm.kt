package app.omnichat

import android.app.AlarmManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import kotlinx.coroutines.launch

/**
 * Wakes the phone when the next scheduled message is due, so it goes out on time even in
 * Doze. The engine also checks its queue every 15 s while it runs; this only covers the
 * phone sleeping. An exact alarm needs the "Alarms & reminders" permission on Android 14+;
 * without it the alarm may come a few minutes late.
 */
object ScheduledAlarm {
    fun set(context: Context, atMs: Long) {
        val am = context.getSystemService(AlarmManager::class.java) ?: return
        val pi = PendingIntent.getBroadcast(
            context, 0, Intent(context, ScheduledAlarmReceiver::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        if (atMs <= 0) {
            am.cancel(pi)
            return
        }
        val exact = Build.VERSION.SDK_INT < 31 || am.canScheduleExactAlarms()
        if (exact) am.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, atMs, pi)
        else am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, atMs, pi)
    }
}

class ScheduledAlarmReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val pending = goAsync()
        runCatching { EngineService.start(context) }
        val app = context.applicationContext as OmniApp
        app.scope.launch {
            try {
                val core = app.core()
                core.sendDueNow()
                ScheduledAlarm.set(context, core.nextScheduled())
            } finally {
                pending.finish()
            }
        }
    }
}
