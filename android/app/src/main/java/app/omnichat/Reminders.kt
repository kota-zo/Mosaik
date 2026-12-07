package app.omnichat

import android.app.AlarmManager
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import androidx.core.app.NotificationCompat
import org.json.JSONArray
import kotlinx.coroutines.launch

/**
 * "Remind me about this message": a notification at the chosen time that opens the chat.
 * Kept on this phone only (shared preferences), re-armed after a reboot.
 */
object Reminders {
    data class Reminder(val id: Long, val roomId: String, val roomName: String, val text: String, val at: Long)

    private const val PREFS = "reminders"
    private const val KEY = "list"
    private const val CHANNEL = "reminders"

    // Kept by the engine, which refuses them without Plus (a modified app can't unlock them).
    private suspend fun core() = OmniApp.instance.core()

    private fun parse(raw: String): List<Reminder> {
        val arr = runCatching { JSONArray(raw) }.getOrDefault(JSONArray())
        return (0 until arr.length()).mapNotNull { i ->
            val o = arr.optJSONObject(i) ?: return@mapNotNull null
            Reminder(o.optLong("id"), o.optString("room"), o.optString("name"), o.optString("text"), o.optLong("at"))
        }.sortedBy { it.at }
    }

    suspend fun list(context: Context): List<Reminder> {
        migrate(context)
        return parse(core().reminders())
    }

    /** Reminders of older versions, kept in the app's preferences: handed to the engine once. */
    private suspend fun migrate(context: Context) {
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val raw = prefs.getString(KEY, null) ?: return
        parse(raw).forEach { runCatching { core().reminderAdd(it.roomId, it.roomName, it.text, it.at) } }
        prefs.edit().remove(KEY).apply()
    }

    suspend fun add(context: Context, roomId: String, roomName: String, text: String, at: Long) {
        val id = core().reminderAdd(roomId, roomName, text.take(300), at)
        arm(context, Reminder(id, roomId, roomName, text, at))
    }

    suspend fun remove(context: Context, id: Long) {
        list(context).firstOrNull { it.id == id }?.let { cancel(context, it) }
        core().reminderRemove(id)
    }

    /** After a reboot: alarms are gone, set them again (past ones fire at once). */
    suspend fun rearm(context: Context) = list(context).forEach { arm(context, it) }

    private fun pending(context: Context, r: Reminder) = PendingIntent.getBroadcast(
        context, r.id.toInt(),
        Intent(context, ReminderReceiver::class.java).putExtra("id", r.id),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    private fun arm(context: Context, r: Reminder) {
        val am = context.getSystemService(AlarmManager::class.java) ?: return
        val at = maxOf(r.at, System.currentTimeMillis() + 1_000)
        val exact = Build.VERSION.SDK_INT < 31 || am.canScheduleExactAlarms()
        if (exact) am.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pending(context, r))
        else am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pending(context, r))
    }

    private fun cancel(context: Context, r: Reminder) {
        context.getSystemService(AlarmManager::class.java)?.cancel(pending(context, r))
    }

    suspend fun fire(context: Context, id: Long) {
        val r = core().reminderTake(id).takeIf { it.isNotEmpty() }?.let { parse("[$it]").firstOrNull() } ?: return
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        if (nm.getNotificationChannel(CHANNEL) == null) {
            nm.createNotificationChannel(NotificationChannel(CHANNEL, tr("Reminders"), NotificationManager.IMPORTANCE_HIGH))
        }
        val open = PendingIntent.getActivity(
            context, r.id.toInt(),
            Intent(context, MainActivity::class.java).putExtra(MainActivity.EXTRA_ROOM, r.roomId)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        // A locked chat's reminder says nothing of it; any other shows its text only once the
        // phone is unlocked (a neutral line on the lock screen).
        val locked = Shield.isLocked(context, r.roomId)
        val title = if (locked) tr("Reminder") else tr("Reminder · %1\$s", r.roomName)
        val text = if (locked) tr("You asked to be reminded of a message.") else r.text
        val public = NotificationCompat.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_chat)
            .setContentTitle(tr("Reminder"))
            .setContentText(tr("You asked to be reminded of a message."))
            .build()
        val n = NotificationCompat.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_chat)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(public)
            .setContentIntent(open)
            .setAutoCancel(true)
            .setCategory(NotificationCompat.CATEGORY_REMINDER)
            .build()
        runCatching { nm.notify("reminder", r.id.toInt(), n) }
    }
}

class ReminderReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val pending = goAsync()
        OmniApp.instance.scope.launch {
            try {
                runCatching { Reminders.fire(context, intent.getLongExtra("id", 0)) }
            } finally {
                pending.finish()
            }
        }
    }
}
