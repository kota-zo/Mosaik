package app.omnichat

import android.app.PendingIntent
import android.app.Service
import android.app.role.RoleManager
import android.content.BroadcastReceiver
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.IBinder
import android.provider.Telephony
import android.telephony.SmsManager
import android.telephony.TelephonyManager
import android.util.Log
import androidx.core.content.FileProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import java.io.File

/**
 * Mosaik as the phone's SMS app (an option, in Settings). Android then hands new SMS and MMS to
 * Mosaik alone: it stores them in the phone's SMS storage (where every SMS app reads them),
 * notifies them, writes its sent ones there, and marks conversations read.
 *
 * Without it, none of this runs: the phone's own SMS app does it, and Mosaik only reads.
 */
object SmsDefault {
    /** Asks Android to make Mosaik the SMS app (its own dialog). */
    fun requestIntent(context: Context): Intent? {
        val roles = context.getSystemService(RoleManager::class.java) ?: return null
        if (!roles.isRoleAvailable(RoleManager.ROLE_SMS)) return null
        return roles.createRequestRoleIntent(RoleManager.ROLE_SMS)
    }

    /** Where to give the role back: Android's default apps screen. */
    fun defaultAppsIntent() = Intent(android.provider.Settings.ACTION_MANAGE_DEFAULT_APPS_SETTINGS)

    /** The phone's conversation for these numbers (made by Android if new). */
    fun threadOf(context: Context, numbers: Collection<String>): Long =
        Telephony.Threads.getOrCreateThreadId(context, numbers.toSet())

    /** Our own number, when Android tells it (to leave it out of a group's numbers). */
    fun ownNumber(context: Context): String = runCatching {
        @Suppress("DEPRECATION", "MissingPermission")
        context.getSystemService(TelephonyManager::class.java)?.line1Number.orEmpty()
    }.getOrDefault("")

    /** Two ways of writing a number (+41 79…, 079…) are the same number. */
    fun sameNumber(a: String, b: String): Boolean {
        val x = a.filter(Char::isDigit).takeLast(9)
        val y = b.filter(Char::isDigit).takeLast(9)
        return x.length >= 6 && x == y
    }

    /** A conversation read in Mosaik: read in the phone's storage too (only as the SMS app). */
    fun markRead(context: Context, thread: String) {
        if (!SmsBridge.isDefaultApp(context)) return
        val values = ContentValues().apply { put("read", 1); put("seen", 1) }
        runCatching {
            context.contentResolver.update(Telephony.Sms.CONTENT_URI, values, "thread_id = ? AND read = 0", arrayOf(thread))
            context.contentResolver.update(Telephony.Mms.CONTENT_URI, values, "thread_id = ? AND read = 0", arrayOf(thread))
        }.onFailure { Log.w(OmniApp.TAG, "SMS read: ${it.message}") }
    }

    /** A sent SMS written down before it goes (as the SMS app; Android does it for the others). */
    fun storeOutgoing(context: Context, address: String, text: String): Uri? = runCatching {
        context.contentResolver.insert(Telephony.Sms.CONTENT_URI, ContentValues().apply {
            put(Telephony.Sms.ADDRESS, address)
            put(Telephony.Sms.BODY, text)
            put(Telephony.Sms.DATE, System.currentTimeMillis())
            put(Telephony.Sms.READ, 1)
            put(Telephony.Sms.SEEN, 1)
            put(Telephony.Sms.TYPE, Telephony.Sms.MESSAGE_TYPE_OUTBOX)
            put(Telephony.Sms.THREAD_ID, threadOf(context, listOf(address)))
        })
    }.getOrNull()

    fun setOutgoingType(context: Context, row: Uri, type: Int) {
        runCatching { context.contentResolver.update(row, ContentValues().apply { put(Telephony.Sms.TYPE, type) }, null, null) }
    }

    // ---- MMS ----

    private fun mmsDir(context: Context) = File(context.cacheDir, "mms").apply { mkdirs() }

    private fun shareUri(context: Context, file: File): Uri =
        FileProvider.getUriForFile(context, "${context.packageName}.files", file)

    /** A notice of a new MMS: Mosaik downloads it at once, as SMS apps do. */
    fun download(context: Context, notice: MmsPdu.Message) {
        if (notice.contentLocation.isEmpty()) return
        val file = File(mmsDir(context), "in-${System.nanoTime()}.pdu")
        val uri = shareUri(context, file)
        val done = PendingIntent.getBroadcast(
            context, file.name.hashCode(),
            Intent(context, MmsDownloaded::class.java).putExtra("file", file.absolutePath).putExtra("tid", notice.transactionId)
                .putExtra("location", notice.contentLocation).putExtra("from", notice.from),
            PendingIntent.FLAG_ONE_SHOT or PendingIntent.FLAG_IMMUTABLE,
        )
        context.getSystemService(SmsManager::class.java).downloadMultimediaMessage(context, notice.contentLocation, uri, null, done)
    }

    /** A downloaded MMS stored in the phone's storage (message, its people, its parts). */
    fun storeIncoming(context: Context, m: MmsPdu.Message, location: String): Long? {
        val me = ownNumber(context)
        val others = (listOf(m.from) + m.to + m.cc).filter { it.isNotBlank() && !(me.isNotEmpty() && sameNumber(it, me)) }.distinctBy { it.filter(Char::isDigit).takeLast(9) }
        if (others.isEmpty()) return null
        val cr = context.contentResolver
        val uri = cr.insert(Telephony.Mms.Inbox.CONTENT_URI, ContentValues().apply {
            put(Telephony.Mms.THREAD_ID, threadOf(context, others))
            put(Telephony.Mms.DATE, if (m.dateSeconds > 0) m.dateSeconds else System.currentTimeMillis() / 1000)
            put(Telephony.Mms.DATE_SENT, m.dateSeconds)
            put(Telephony.Mms.MESSAGE_BOX, Telephony.Mms.MESSAGE_BOX_INBOX)
            put(Telephony.Mms.READ, 0)
            put(Telephony.Mms.SEEN, 0)
            put(Telephony.Mms.MESSAGE_TYPE, MmsPdu.TYPE_RETRIEVE_CONF)
            put(Telephony.Mms.MMS_VERSION, 0x12)
            put(Telephony.Mms.CONTENT_TYPE, m.contentType)
            put(Telephony.Mms.MESSAGE_ID, m.messageId)
            put(Telephony.Mms.TRANSACTION_ID, m.transactionId)
            put(Telephony.Mms.CONTENT_LOCATION, location)
            if (m.subject.isNotEmpty()) { put(Telephony.Mms.SUBJECT, m.subject); put(Telephony.Mms.SUBJECT_CHARSET, 106) }
        }) ?: return null
        val id = uri.lastPathSegment?.toLongOrNull() ?: return null
        fun addr(a: String, type: Int) = cr.insert(Uri.parse("content://mms/$id/addr"), ContentValues().apply {
            put(Telephony.Mms.Addr.ADDRESS, a); put(Telephony.Mms.Addr.TYPE, type); put(Telephony.Mms.Addr.CHARSET, 106); put(Telephony.Mms.Addr.MSG_ID, id)
        })
        if (m.from.isNotBlank()) addr(m.from, 137)
        m.to.forEach { addr(it, 151) }
        m.cc.forEach { addr(it, 130) }
        for (p in m.parts) {
            val text = p.text
            val partUri = cr.insert(Uri.parse("content://mms/$id/part"), ContentValues().apply {
                put(Telephony.Mms.Part.MSG_ID, id)
                put(Telephony.Mms.Part.CONTENT_TYPE, p.contentType)
                if (p.contentId.isNotEmpty()) put(Telephony.Mms.Part.CONTENT_ID, "<${p.contentId}>")
                if (p.location.isNotEmpty()) put(Telephony.Mms.Part.CONTENT_LOCATION, p.location)
                if (p.name.isNotEmpty()) { put(Telephony.Mms.Part.NAME, p.name); put(Telephony.Mms.Part.FILENAME, p.name) }
                if (text != null) { put(Telephony.Mms.Part.CHARSET, 106); put(Telephony.Mms.Part.TEXT, text) }
            }) ?: continue
            if (text == null) runCatching { cr.openOutputStream(partUri)?.use { it.write(p.data) } }
        }
        return id
    }

    /** Sends an MMS (built by [MmsPdu]); its answer comes to [MmsSent]. */
    fun sendMms(context: Context, pdu: ByteArray, eventId: String, row: Uri?) {
        val file = File(mmsDir(context), "out-${System.nanoTime()}.pdu").apply { writeBytes(pdu) }
        val uri = shareUri(context, file)
        val done = PendingIntent.getBroadcast(
            context, file.name.hashCode(),
            Intent(context, MmsSent::class.java).putExtra("file", file.absolutePath).putExtra("event", eventId).putExtra("row", row?.toString()),
            PendingIntent.FLAG_ONE_SHOT or PendingIntent.FLAG_IMMUTABLE,
        )
        context.getSystemService(SmsManager::class.java).sendMultimediaMessage(context, uri, null, null, done)
    }

    /** A group text written down before it goes (as the SMS app), as a text-only MMS. */
    fun storeOutgoingMms(context: Context, to: List<String>, text: String, transactionId: String): Uri? = runCatching {
        val cr = context.contentResolver
        val uri = cr.insert(Telephony.Mms.Outbox.CONTENT_URI, ContentValues().apply {
            put(Telephony.Mms.THREAD_ID, threadOf(context, to))
            put(Telephony.Mms.DATE, System.currentTimeMillis() / 1000)
            put(Telephony.Mms.MESSAGE_BOX, Telephony.Mms.MESSAGE_BOX_OUTBOX)
            put(Telephony.Mms.READ, 1)
            put(Telephony.Mms.SEEN, 1)
            put(Telephony.Mms.MESSAGE_TYPE, MmsPdu.TYPE_SEND_REQ)
            put(Telephony.Mms.MMS_VERSION, 0x12)
            put(Telephony.Mms.CONTENT_TYPE, "application/vnd.wap.multipart.related")
            put(Telephony.Mms.TRANSACTION_ID, transactionId)
        }) ?: return@runCatching null
        val id = uri.lastPathSegment ?: return@runCatching null
        cr.insert(Uri.parse("content://mms/$id/addr"), ContentValues().apply { put("address", "insert-address-token"); put("type", 137); put("charset", 106); put("msg_id", id) })
        to.forEach { cr.insert(Uri.parse("content://mms/$id/addr"), ContentValues().apply { put("address", it); put("type", 151); put("charset", 106); put("msg_id", id) }) }
        cr.insert(Uri.parse("content://mms/$id/part"), ContentValues().apply {
            put("mid", id); put("ct", "text/plain"); put("chset", 106); put("cid", "<text_0>"); put("cl", "text_0.txt"); put("text", text)
        })
        uri
    }.getOrNull()
}

/** A new SMS, handed to Mosaik alone when it is the SMS app: stored, then read in like the others. */
class SmsDeliver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Telephony.Sms.Intents.SMS_DELIVER_ACTION) return
        val parts = Telephony.Sms.Intents.getMessagesFromIntent(intent) ?: return
        val pending = goAsync()
        OmniApp.instance.scope.launch(Dispatchers.IO) {
            try {
                // One SMS can come in several parts: joined by sender.
                parts.filterNotNull().groupBy { it.displayOriginatingAddress.orEmpty() }.forEach { (from, list) ->
                    val body = list.joinToString("") { it.displayMessageBody.orEmpty() }
                    runCatching {
                        context.contentResolver.insert(Telephony.Sms.Inbox.CONTENT_URI, ContentValues().apply {
                            put(Telephony.Sms.ADDRESS, from)
                            put(Telephony.Sms.BODY, body)
                            put(Telephony.Sms.DATE, System.currentTimeMillis())
                            put(Telephony.Sms.DATE_SENT, list.first().timestampMillis)
                            put(Telephony.Sms.READ, 0)
                            put(Telephony.Sms.SEEN, 0)
                            put(Telephony.Sms.TYPE, Telephony.Sms.MESSAGE_TYPE_INBOX)
                            put(Telephony.Sms.THREAD_ID, SmsDefault.threadOf(context, listOf(from)))
                            intent.getIntExtra("subscription", -1).takeIf { it >= 0 }?.let { put(Telephony.Sms.SUBSCRIPTION_ID, it) }
                        })
                    }.onFailure { Log.w(OmniApp.TAG, "SMS store: ${it.message}") }
                }
                SmsBridge.refresh(context)
            } finally {
                pending.finish()
            }
        }
    }
}

/** A notice of a new MMS (WAP push), handed to Mosaik alone when it is the SMS app. */
class MmsDeliver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Telephony.Sms.Intents.WAP_PUSH_DELIVER_ACTION) return
        val data = intent.getByteArrayExtra("data") ?: return
        runCatching {
            val notice = MmsPdu.parse(data)
            if (notice.type == MmsPdu.TYPE_NOTIFICATION_IND) SmsDefault.download(context, notice)
        }.onFailure { Log.w(OmniApp.TAG, "MMS notice: ${it.message}") }
    }
}

/** An MMS downloaded: stored, answered "received", read in. */
class MmsDownloaded : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val ok = resultCode == android.app.Activity.RESULT_OK
        val file = File(intent.getStringExtra("file") ?: return)
        val pending = goAsync()
        OmniApp.instance.scope.launch(Dispatchers.IO) {
            try {
                if (!ok || !file.exists()) {
                    Log.w(OmniApp.TAG, "MMS download failed ($ok)")
                    return@launch
                }
                val m = MmsPdu.parse(file.readBytes())
                SmsDefault.storeIncoming(context, m, intent.getStringExtra("location").orEmpty())
                val tid = m.transactionId.ifEmpty { intent.getStringExtra("tid").orEmpty() }
                if (tid.isNotEmpty()) runCatching { SmsDefault.sendMms(context, MmsPdu.acknowledge(tid), "", null) }
                SmsBridge.refresh(context)
            } catch (e: Exception) {
                Log.w(OmniApp.TAG, "MMS store: ${e.message}")
            } finally {
                file.delete()
                pending.finish()
            }
        }
    }
}

/** The answer to an MMS sent (a group text, or the "received" answer). */
class MmsSent : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val ok = resultCode == android.app.Activity.RESULT_OK
        intent.getStringExtra("file")?.let { File(it).delete() }
        val event = intent.getStringExtra("event").orEmpty()
        val row = intent.getStringExtra("row")?.let(Uri::parse)
        if (row != null) runCatching {
            context.contentResolver.update(row, ContentValues().apply {
                put(Telephony.Mms.MESSAGE_BOX, if (ok) Telephony.Mms.MESSAGE_BOX_SENT else Telephony.Mms.MESSAGE_BOX_FAILED)
            }, null, null)
        }
        if (event.isEmpty()) return
        val engine = SmsBridge.engine() ?: return
        if (ok) engine.smsSent(event, row?.lastPathSegment?.let { "mms:$it" } ?: "sent:$event", "")
        else engine.smsSent(event, "", tr("The MMS couldn't be sent (mobile data must be on)."))
    }
}

/** "Reply with a message" from the phone's call screen, which Android asks of the SMS app. */
class SmsRespondService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val number = intent?.data?.schemeSpecificPart?.substringBefore('?').orEmpty()
        val text = intent?.getStringExtra(Intent.EXTRA_TEXT).orEmpty()
        if (number.isNotBlank() && text.isNotBlank()) runCatching {
            val row = if (SmsBridge.isDefaultApp(this)) SmsDefault.storeOutgoing(this, number, text) else null
            val sms = getSystemService(SmsManager::class.java)
            sms.sendMultipartTextMessage(number, null, sms.divideMessage(text), null, null)
            row?.let { SmsDefault.setOutgoingType(this, it, Telephony.Sms.MESSAGE_TYPE_SENT) }
        }.onFailure { Log.w(OmniApp.TAG, "Quick reply: ${it.message}") }
        stopSelf(startId)
        return START_NOT_STICKY
    }
}
