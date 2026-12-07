package app.omnichat

import android.Manifest
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.database.ContentObserver
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.provider.ContactsContract
import android.provider.Telephony
import android.telephony.SmsManager
import android.util.Log
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

/**
 * The phone's SMS and MMS in the inbox. Mosaik isn't the phone's SMS app: it reads the
 * Telephony provider (and watches it for new ones), sends with SmsManager, and leaves
 * notifications and the "read" state to the phone's own SMS app.
 */
object SmsBridge {
    val permissions = arrayOf(Manifest.permission.READ_SMS, Manifest.permission.SEND_SMS, Manifest.permission.READ_CONTACTS)
    private const val ACTION_SENT = "app.omnichat.SMS_SENT"
    /** The first import takes this far back; older SMS stay on the phone only. */
    private const val FIRST_DAYS = 365L
    private const val BATCH = 300

    private var observer: ContentObserver? = null
    private var pending: Job? = null
    @Volatile private var core: app.omnichat.rs.Engine? = null

    /** Whether Mosaik is the phone's SMS app (it then notifies them and keeps them read). */
    fun isDefaultApp(context: Context): Boolean = Telephony.Sms.getDefaultSmsPackage(context) == context.packageName

    fun granted(context: Context) = permissions.all { context.checkSelfPermission(it) == PackageManager.PERMISSION_GRANTED }

    private fun prefs(context: Context) = context.getSharedPreferences("mosaik_sms", Context.MODE_PRIVATE)

    internal fun engine(): app.omnichat.rs.Engine? = core

    /** At start: the network shows in Accounts; with SMS turned on and allowed, they keep coming in. */
    fun start(app: OmniApp, engine: app.omnichat.rs.Engine) {
        core = engine
        engine.smsSetSender(object : app.omnichat.rs.SmsSender {
            override fun send(eventId: String, addressesJson: String, text: String) {
                val to = JSONArray(addressesJson).let { a -> (0 until a.length()).map { a.getString(it) } }
                if (to.size > 1) sendGroup(app, eventId, to, text) else sendNow(app, eventId, to[0], text)
            }
            override fun markRead(thread: String) = SmsDefault.markRead(app, thread)
        })
        if (engine.smsEnabled()) {
            if (granted(app)) watch(app, engine) else engine.smsEnable(false)
        }
    }

    /** After the user allowed it in Accounts: turns SMS on and brings them in. */
    suspend fun enable(context: Context) = withContext(Dispatchers.IO) {
        val engine = engine() ?: return@withContext
        prefs(context).edit().clear().apply()
        engine.smsEnable(true)
        watch(context.applicationContext, engine)
    }

    fun disable(context: Context) {
        observer?.let { context.contentResolver.unregisterContentObserver(it) }
        observer = null
        prefs(context).edit().clear().apply()
        engine()?.smsEnable(false)
    }

    private fun watch(context: Context, engine: app.omnichat.rs.Engine) {
        if (observer == null) {
            observer = object : ContentObserver(Handler(Looper.getMainLooper())) {
                override fun onChange(selfChange: Boolean) {
                    // A burst of changes (an MMS writes several rows): read once they settle.
                    pending?.cancel()
                    pending = OmniApp.instance.scope.launch(Dispatchers.IO) { delay(800); catchUp(context, engine) }
                }
            }.also { context.contentResolver.registerContentObserver(Uri.parse("content://mms-sms/"), true, it) }
        }
        OmniApp.instance.scope.launch(Dispatchers.IO) { catchUp(context, engine) }
    }

    /**
     * The chat of these numbers (an "sms:" link, or a new SMS written from Mosaik): the phone's
     * conversation for them, made if new, and its chat here. Null without SMS turned on.
     */
    suspend fun openChat(context: Context, numbers: List<String>): String? = withContext(Dispatchers.IO) {
        val engine = engine() ?: return@withContext null
        if (!engine.smsEnabled() || !granted(context)) return@withContext null
        runCatching {
            val thread = SmsDefault.threadOf(context, numbers)
            val cache = HashMap<String, String>()
            val names = JSONObject().apply { numbers.forEach { n -> nameOf(context, n, cache).takeIf { it.isNotEmpty() }?.let { put(n, it) } } }
            engine.smsOpen(thread.toString(), JSONArray(numbers).toString(), names.toString())
        }.onFailure { Log.w(OmniApp.TAG, "SMS chat: ${it.message}") }.getOrNull()
    }

    /** Reads what is new now (after a message was stored by Mosaik as the phone's SMS app). */
    fun refresh(context: Context) {
        val engine = engine() ?: return
        OmniApp.instance.scope.launch(Dispatchers.IO) { catchUp(context.applicationContext, engine) }
    }

    /** Reads what is new since the last time (by row ID), SMS then MMS, and hands it over. */
    @Synchronized
    private fun catchUp(context: Context, engine: app.omnichat.rs.Engine) {
        if (!granted(context) || !engine.smsEnabled()) return
        runCatching {
            val p = prefs(context)
            val threads = threadAddresses(context)
            val names = HashMap<String, String>()
            val since = System.currentTimeMillis() - FIRST_DAYS * 86_400_000L
            var lastSms = p.getLong("sms", -1)
            while (true) {
                val batch = readSms(context, lastSms, since, threads, names)
                if (batch.isEmpty()) break
                engine.smsImport(JSONArray(batch.map { it.second }).toString())
                lastSms = batch.maxOf { it.first }
                p.edit().putLong("sms", lastSms).apply()
            }
            var lastMms = p.getLong("mms", -1)
            while (true) {
                val batch = readMms(context, lastMms, since, threads, names)
                if (batch.isEmpty()) break
                engine.smsImport(JSONArray(batch.map { it.second }).toString())
                lastMms = batch.maxOf { it.first }
                p.edit().putLong("mms", lastMms).apply()
            }
        }.onFailure { Log.w(OmniApp.TAG, "SMS import: ${it.message}") }
    }

    /** Each conversation's numbers (a group has several), from the provider's own lists. */
    private fun threadAddresses(context: Context): Map<Long, List<String>> {
        val canonical = HashMap<Long, String>()
        context.contentResolver.query(Uri.parse("content://mms-sms/canonical-addresses"), arrayOf("_id", "address"), null, null, null)?.use { c ->
            while (c.moveToNext()) canonical[c.getLong(0)] = c.getString(1).orEmpty()
        }
        val out = HashMap<Long, List<String>>()
        context.contentResolver.query(Uri.parse("content://mms-sms/conversations?simple=true"), arrayOf("_id", "recipient_ids"), null, null, null)?.use { c ->
            while (c.moveToNext()) {
                out[c.getLong(0)] = c.getString(1).orEmpty().split(' ').mapNotNull { it.toLongOrNull()?.let(canonical::get) }.filter { it.isNotBlank() }
            }
        }
        return out
    }

    private fun nameOf(context: Context, number: String, cache: HashMap<String, String>): String = cache.getOrPut(number) {
        runCatching {
            context.contentResolver.query(
                Uri.withAppendedPath(ContactsContract.PhoneLookup.CONTENT_FILTER_URI, Uri.encode(number)),
                arrayOf(ContactsContract.PhoneLookup.DISPLAY_NAME), null, null, null,
            )?.use { if (it.moveToFirst()) it.getString(0).orEmpty() else "" }
        }.getOrNull().orEmpty()
    }

    private fun message(context: Context, id: String, thread: Long, addresses: List<String>, from: String, mine: Boolean, ts: Long, body: String, read: Boolean, cache: HashMap<String, String>) =
        JSONObject().put("id", id).put("thread", thread.toString()).put("addresses", JSONArray(addresses))
            .put("names", JSONObject().apply { addresses.forEach { a -> nameOf(context, a, cache).takeIf { it.isNotEmpty() }?.let { put(a, it) } } })
            .put("from", from).put("mine", mine).put("ts", ts).put("body", body).put("read", read)

    private fun readSms(context: Context, after: Long, since: Long, threads: Map<Long, List<String>>, names: HashMap<String, String>): List<Pair<Long, JSONObject>> {
        val out = ArrayList<Pair<Long, JSONObject>>()
        val cols = arrayOf(Telephony.Sms._ID, Telephony.Sms.THREAD_ID, Telephony.Sms.ADDRESS, Telephony.Sms.TYPE, Telephony.Sms.DATE, Telephony.Sms.BODY, Telephony.Sms.READ)
        // Drafts stay out; the first import only takes the last year.
        val where = "${Telephony.Sms._ID} > ? AND ${Telephony.Sms.TYPE} <> ${Telephony.Sms.MESSAGE_TYPE_DRAFT}" + if (after < 0) " AND ${Telephony.Sms.DATE} >= $since" else ""
        context.contentResolver.query(Telephony.Sms.CONTENT_URI, cols, where, arrayOf(after.toString()), "${Telephony.Sms._ID} ASC LIMIT $BATCH")?.use { c ->
            while (c.moveToNext()) {
                val id = c.getLong(0)
                val thread = c.getLong(1)
                val address = c.getString(2).orEmpty()
                val mine = c.getInt(3) != Telephony.Sms.MESSAGE_TYPE_INBOX
                val addresses = threads[thread]?.takeIf { it.isNotEmpty() } ?: listOf(address).filter { it.isNotBlank() }
                if (addresses.isEmpty()) continue
                out += id to message(context, "sms:$id", thread, addresses, if (mine) "" else address, mine, c.getLong(4), c.getString(5).orEmpty(), c.getInt(6) != 0 || after < 0, names)
            }
        }
        return out
    }

    private fun readMms(context: Context, after: Long, since: Long, threads: Map<Long, List<String>>, names: HashMap<String, String>): List<Pair<Long, JSONObject>> {
        val out = ArrayList<Pair<Long, JSONObject>>()
        // MMS dates are in seconds.
        val where = "${Telephony.Mms._ID} > ? AND ${Telephony.Mms.MESSAGE_BOX} IN (${Telephony.Mms.MESSAGE_BOX_INBOX}, ${Telephony.Mms.MESSAGE_BOX_SENT})" + if (after < 0) " AND ${Telephony.Mms.DATE} >= ${since / 1000}" else ""
        context.contentResolver.query(
            Telephony.Mms.CONTENT_URI, arrayOf(Telephony.Mms._ID, Telephony.Mms.THREAD_ID, Telephony.Mms.MESSAGE_BOX, Telephony.Mms.DATE, Telephony.Mms.READ),
            where, arrayOf(after.toString()), "${Telephony.Mms._ID} ASC LIMIT $BATCH",
        )?.use { c ->
            while (c.moveToNext()) {
                val id = c.getLong(0)
                val thread = c.getLong(1)
                val mine = c.getInt(2) == Telephony.Mms.MESSAGE_BOX_SENT
                val addresses = threads[thread].orEmpty()
                if (addresses.isEmpty()) continue
                val (text, media) = mmsParts(context, id)
                val mediaLabel = if (isDefaultApp(context)) tr("Photo or video") else tr("Photo or video (open it in your SMS app)")
                val body = listOfNotNull(media.takeIf { it }?.let { "📷 $mediaLabel" }, text.takeIf { it.isNotBlank() }).joinToString("\n")
                if (body.isEmpty()) continue
                // The first import is history: nothing in it is notified, read or not.
                out += id to message(context, "mms:$id", thread, addresses, if (mine) "" else mmsSender(context, id), mine, c.getLong(3) * 1000, body, c.getInt(4) != 0 || after < 0, names)
            }
        }
        return out
    }

    /** An MMS's text, and whether it also carries a picture or a video. */
    private fun mmsParts(context: Context, id: Long): Pair<String, Boolean> {
        val text = StringBuilder()
        var media = false
        context.contentResolver.query(Uri.parse("content://mms/part"), arrayOf("ct", "text"), "mid = ?", arrayOf(id.toString()), null)?.use { c ->
            while (c.moveToNext()) {
                val type = c.getString(0).orEmpty()
                when {
                    type == "text/plain" -> c.getString(1)?.let { if (text.isNotEmpty()) text.append('\n'); text.append(it) }
                    type.startsWith("image/") || type.startsWith("video/") -> media = true
                }
            }
        }
        return text.toString() to media
    }

    /** Who sent an MMS: its "from" address (type 137). */
    private fun mmsSender(context: Context, id: Long): String =
        context.contentResolver.query(Uri.parse("content://mms/$id/addr"), arrayOf("address"), "type = 137", null, null)?.use { c ->
            if (c.moveToFirst()) c.getString(0).orEmpty() else ""
        }.orEmpty()

    private fun sendNow(context: Context, eventId: String, address: String, text: String) {
        val engine = engine() ?: return
        if (context.checkSelfPermission(Manifest.permission.SEND_SMS) != PackageManager.PERMISSION_GRANTED) {
            engine.smsSent(eventId, "", tr("Mosaik isn't allowed to send SMS."))
            return
        }
        runCatching {
            val sms = context.getSystemService(SmsManager::class.java)
            // As the phone's SMS app, Mosaik writes its sent SMS down itself (Android does it for
            // the other apps); the row is then this message's ID.
            val row = if (isDefaultApp(context)) SmsDefault.storeOutgoing(context, address, text) else null
            val parts = sms.divideMessage(text)
            val started = System.currentTimeMillis()
            // One answer per message, on its last part: then the whole text has gone.
            val sent = ArrayList(parts.indices.map { i ->
                if (i < parts.lastIndex) null else PendingIntent.getBroadcast(
                    context, eventId.hashCode(),
                    Intent(context, SentReceiver::class.java).setAction(ACTION_SENT).putExtra("event", eventId)
                        .putExtra("body", text).putExtra("started", started).putExtra("row", row?.toString()),
                    PendingIntent.FLAG_ONE_SHOT or PendingIntent.FLAG_IMMUTABLE,
                )
            })
            sms.sendMultipartTextMessage(address, null, parts, sent, null)
        }.onFailure { engine.smsSent(eventId, "", it.message ?: tr("Could not send the SMS.")) }
    }

    /**
     * A text to a group: one MMS to all its numbers (needs mobile data), as group chats are on
     * the phone. Only as the phone's SMS app: otherwise its own app answers the group.
     */
    private fun sendGroup(context: Context, eventId: String, to: List<String>, text: String) {
        val engine = engine() ?: return
        if (!isDefaultApp(context)) {
            engine.smsSent(eventId, "", tr("To write to a group, make Mosaik your SMS app (Settings → SMS)."))
            return
        }
        runCatching {
            val tid = "T" + java.lang.Long.toHexString(System.currentTimeMillis())
            val row = SmsDefault.storeOutgoingMms(context, to, text, tid)
            SmsDefault.sendMms(context, MmsPdu.sendText(to, text, tid), eventId, row)
        }.onFailure { engine.smsSent(eventId, "", it.message ?: tr("Could not send the SMS.")) }
    }

    /** The phone's answer to a send. Android writes our sent SMS in its provider: its row is this message's ID. */
    class SentReceiver : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            val event = intent.getStringExtra("event") ?: return
            // Read before goAsync(): after it, resultCode always says 0 (cancelled).
            val ok = resultCode == android.app.Activity.RESULT_OK
            val pending = goAsync()
            OmniApp.instance.scope.launch(Dispatchers.IO) {
                try {
                    val engine = engine() ?: return@launch
                    val row = intent.getStringExtra("row")?.let(Uri::parse)
                    if (!ok) {
                        row?.let { SmsDefault.setOutgoingType(context, it, Telephony.Sms.MESSAGE_TYPE_FAILED) }
                        engine.smsSent(event, "", tr("The SMS couldn't be sent (no signal or no credit?)."))
                        return@launch
                    }
                    row?.let { SmsDefault.setOutgoingType(context, it, Telephony.Sms.MESSAGE_TYPE_SENT) }
                    val id = row?.lastPathSegment?.toLongOrNull() ?: sentRow(context, intent.getStringExtra("body").orEmpty(), intent.getLongExtra("started", 0))
                    // No row found: the message went; it keeps an ID of its own.
                    engine.smsSent(event, id?.let { "sms:$it" } ?: "sent:$event", "")
                } finally {
                    pending.finish()
                }
            }
        }

        private fun sentRow(context: Context, body: String, started: Long): Long? = runCatching {
            context.contentResolver.query(
                Telephony.Sms.CONTENT_URI, arrayOf(Telephony.Sms._ID),
                "${Telephony.Sms.TYPE} <> ${Telephony.Sms.MESSAGE_TYPE_INBOX} AND ${Telephony.Sms.BODY} = ? AND ${Telephony.Sms.DATE} >= ?",
                arrayOf(body, (started - 10_000).toString()), "${Telephony.Sms.DATE} DESC LIMIT 1",
            )?.use { if (it.moveToFirst()) it.getLong(0) else null }
        }.getOrNull()
    }
}
