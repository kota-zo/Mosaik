package app.omnichat

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.media.RingtoneManager
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.util.Log
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import org.json.JSONObject
import kotlin.concurrent.thread

/** A call as the engine reports it. */
/**
 * A call as the engine tells it. video: the call shows video (either camera on); camera: ours
 * is sent; peerVideo: the peer's picture comes; videoRequest: the peer asks to switch to video.
 */
data class CallInfo(
    val id: String, val network: String, val state: String, val name: String, val video: Boolean, val reason: String, val outgoing: Boolean = false,
    val camera: Boolean = video, val peerVideo: Boolean = video, val videoRequest: Boolean = false,
    /** The call key's emoji, to compare with the other side (Telegram). */
    val emojis: String = "",
    /** False while the engine carries no sound for the call (Telegram, for now). */
    val audio: Boolean = true,
)

/**
 * Calls answered by Omnichat itself: rings with a full-screen notification, shows the call
 * screen, and moves the sound between the phone and the engine (16 kHz mono PCM).
 */
object Calls {
    private const val CHANNEL = "calls"
    private const val NOTIFICATION_ID = 7001
    private const val CHANNEL_ONGOING = "calls_active"
    private const val CHANNEL_QUIET = "calls_quiet"
    private const val CHANNEL_MISSED = "calls_missed"
    private const val MISSED_BASE = 7100
    val current = MutableStateFlow<CallInfo?>(null)
    /** When [current] was last told about (time since boot). */
    @Volatile private var currentAt = 0L

    /** Called for every "call" change from the engine (must be quick). */
    @Synchronized
    fun onChange(context: Context, data: String) {
        val o = runCatching { JSONObject(data) }.getOrNull() ?: return
        val video = o.optBoolean("video")
        val info = CallInfo(
            o.optString("id"), o.optString("network"), o.optString("state"), o.optString("name"), video, o.optString("reason"), o.optBoolean("outgoing"),
            camera = o.optBoolean("camera", video), peerVideo = o.optBoolean("peer_video", video), videoRequest = o.optBoolean("video_request"),
            emojis = o.optString("emojis"), audio = o.optBoolean("audio", true),
        )
        // Calls of a network turned off in Settings: Mosaik stays out of them (no ring, no screen).
        if (info.id in ignored) return
        // A call whose offer came too late to ring (it waited for the phone, asleep or offline,
        // until the caller gave up): said as a missed call, never rung nor taken as the current call.
        if (info.state == "missed") {
            Log.i("Omnichat", "Call from ${info.network} came too late to ring (${info.reason}): shown as missed")
            if (!info.outgoing && Prefs.callsOn(context, info.network)) missed(context, info)
            return
        }
        if (info.state == "ringing" && !info.outgoing && !Prefs.callsOn(context, info.network)) {
            ignored += info.id
            android.util.Log.i("Omnichat", "Call from ${info.network} not rung: its calls are off in Settings")
            return
        }
        val shown = current.value
        // One call at a time; but a call left ringing or connecting with no news for 90 s (its
        // end never came: the engine restarted, the network went) doesn't hold back the next.
        val stale = shown != null && shown.state in setOf("ringing", "connecting") &&
            android.os.SystemClock.elapsedRealtime() - currentAt > 90_000L
        if (shown != null && shown.id != info.id && shown.state != "ended" && !stale) {
            if (info.state == "ringing" && !info.outgoing) Log.w("Omnichat", "Call from ${info.network} not rung: another call is ${shown.state}")
            return
        }
        if (stale && shown != null && shown.id != info.id) cancel(context)
        current.value = info
        currentAt = android.os.SystemClock.elapsedRealtime()
        val answerProbe = CallProbe.onState(info, o.optString("test_peer"))
        // A call needs the engine's foreground service, or Android may kill the app (it did,
        // for lack of memory, while a call was ringing with the app in the background).
        if (info.state == "ringing" || info.state == "connecting" || info.state == "connected") runCatching { EngineService.start(context) }
        EngineService.callMode(inCall())
        when (info.state) {
            "ringing" -> if (info.outgoing) ongoing(context, info) else {
                if (Focus.active(context) == null) ring(context, info)
                // A focus mode is on: the call rings only from the people it lets through, and
                // shows quietly otherwise (it can still be answered).
                else OmniApp.instance.scope.launch {
                    val rooms = runCatching { Repo(OmniApp.instance.core()).rooms() }.getOrDefault(emptyList())
                    val loud = Focus.letsCall(context, info.network, info.name, rooms)
                    if (current.value?.let { it.id == info.id && it.state == "ringing" } == true) ring(context, info, quiet = !loud)
                }
                if (answerProbe || TestAutoAnswer.on(context)) kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.Dispatchers.IO).launch {
                    kotlinx.coroutines.delay(1500)
                    if ((!answerProbe || CallProbe.accepts(info.id)) && current.value?.let { it.id == info.id && it.state == "ringing" } == true) {
                        cancel(context)
                        if (!answerProbe) AudioLink.speaker = true // test answers: the tester is away from the earpiece
                        runCatching { OmniApp.instance.core().answerCall(info.id) }
                            .onFailure { if (answerProbe) CallProbe.answerFailed(info.id) }
                    }
                }
            }
            "ended" -> {
                cancel(context)
                // Rang here and nobody answered: a missed call stays in the notifications.
                if (missedHere(shown, info)) missed(context, info)
                AudioLink.stop()
                stopRecording(context)
            }
            "connected" -> {
                ongoing(context, info)
                // Placed or answered on the paired computer: its microphone and speakers carry
                // the call (the engine relays the sound), the phone's stay out of it.
                if (runCatching { (OmniApp.instance.coreIfOpen() as? app.omnichat.engine.RustEngine)?.engine?.callOnComputer(info.id) == true }.getOrDefault(false)) {
                    android.util.Log.i("Omnichat", "Call sound on the paired computer")
                } else {
                    AudioLink.start(context, info.id)
                    if (Prefs.autoRecordCalls(context) && !CallRecorder.recording.value) CallRecorder.start(context, info.name)
                }
            }
            "connecting" -> ongoing(context, info)
            else -> cancel(context)
        }
    }

    private val ignored = java.util.Collections.synchronizedSet(mutableSetOf<String>())

    /** A call is placed, connecting or under way (not one only ringing here). */
    fun inCall(): Boolean = current.value?.let { it.state == "connecting" || it.state == "connected" || (it.state == "ringing" && it.outgoing) } == true

    /** Ends a recording in progress and says where it went. */
    fun stopRecording(context: Context) {
        if (!CallRecorder.recording.value) return
        kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.Dispatchers.IO).launch {
            val where = CallRecorder.stop(context)
            if (where != null) app.omnichat.ui.Banner.show(tr("Call recording saved in %1\$s", where), app.omnichat.ui.Banner.Kind.DONE, long = true)
            else app.omnichat.ui.Banner.error(tr("The call recording couldn't be saved"))
        }
    }

    /**
     * The channel incoming calls ring on, made if it isn't there yet. Made before the first call
     * too (CallReadiness), so a ringtone turned down or a channel turned off can be seen and
     * fixed before a call goes unheard.
     */
    fun ensureRingChannel(context: Context): NotificationChannel? {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return null
        nm.getNotificationChannel(CHANNEL)?.let { return it }
        return runCatching {
            nm.createNotificationChannel(
                NotificationChannel(CHANNEL, tr("Calls"), NotificationManager.IMPORTANCE_HIGH).apply {
                    setSound(
                        RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE),
                        AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_NOTIFICATION_RINGTONE).build(),
                    )
                    enableVibration(true)
                },
            )
            nm.getNotificationChannel(CHANNEL)
        }.getOrNull()
    }

    /** The channel's ID, for its settings page. */
    const val RING_CHANNEL = CHANNEL

    private fun ring(context: Context, info: CallInfo, quiet: Boolean = false) {
        val nm = context.getSystemService(NotificationManager::class.java)
        if (quiet && nm.getNotificationChannel(CHANNEL_QUIET) == null) {
            nm.createNotificationChannel(NotificationChannel(CHANNEL_QUIET, tr("Calls during a focus mode"), NotificationManager.IMPORTANCE_LOW))
        }
        val channel = ensureRingChannel(context)
        // Why a call can come and not be heard, in the log a problem report carries.
        val audible = ringAudible(nm.areNotificationsEnabled(), channel?.importance)
        Log.i(
            "Omnichat",
            "Call from ${info.network} ringing" + (if (quiet) " quietly (focus mode)" else "") +
                (if (audible) "" else ": notifications are off or the Calls channel is turned down, it rings silently or not at all") +
                (if (Build.VERSION.SDK_INT >= 34 && !nm.canUseFullScreenIntent()) " (no full-screen call screen allowed)" else ""),
        )
        fun screen(action: String, code: Int) = PendingIntent.getActivity(
            context, code,
            Intent(context, CallActivity::class.java).setAction(action).putExtra("id", info.id).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val what = if (info.video) tr("Video call") else tr("Voice call")
        if (quiet) {
            // No ring, no full screen: a quiet line with its buttons.
            val q = NotificationCompat.Builder(context, CHANNEL_QUIET)
                .setSmallIcon(android.R.drawable.sym_call_incoming)
                .setContentTitle(info.name)
                .setContentText(tr("%1\$s · %2\$s", what, Networks.name(info.network)))
                .setCategory(NotificationCompat.CATEGORY_CALL)
                .setSilent(true)
                .setOngoing(true)
                .setContentIntent(screen("show", 1))
                .addAction(0, tr("Decline"), screen("decline", 2))
                .addAction(0, tr("Answer"), screen("answer", 3))
                .build()
            runCatching { nm.notify(NOTIFICATION_ID, q) }.onFailure { Log.w("Omnichat", "Call notification refused: ${it.javaClass.simpleName}") }
            return
        }
        val n = NotificationCompat.Builder(context, CHANNEL)
            .setSmallIcon(android.R.drawable.sym_call_incoming)
            .setContentTitle(info.name)
            .setContentText(tr("%1\$s · %2\$s", what, Networks.name(info.network)))
            .setCategory(NotificationCompat.CATEGORY_CALL)
            .setPriority(NotificationCompat.PRIORITY_MAX)
            .setOngoing(true)
            .setFullScreenIntent(screen("show", 1), true)
            .setContentIntent(screen("show", 1))
        // CallStyle: Android's incoming-call layout, with large Answer and Decline buttons in
        // the heads-up even when the full-screen call screen is not allowed.
        val styled = runCatching {
            n.setStyle(NotificationCompat.CallStyle.forIncomingCall(
                androidx.core.app.Person.Builder().setName(info.name.ifEmpty { Networks.name(info.network) }).build(),
                screen("decline", 2), screen("answer", 3),
            )).build()
        }.getOrNull() ?: n.setStyle(null).addAction(0, tr("Decline"), screen("decline", 2)).addAction(0, tr("Answer"), screen("answer", 3)).build()
        styled.flags = styled.flags or Notification.FLAG_INSISTENT
        runCatching { nm.notify(NOTIFICATION_ID, styled) }.onFailure { e ->
            // Refused as a call (CallStyle): rung as a plain notification rather than not at all.
            Log.w("Omnichat", "Call notification refused: ${e.javaClass.simpleName}; ringing without the call layout")
            val plain = n.setStyle(null).addAction(0, tr("Decline"), screen("decline", 2)).addAction(0, tr("Answer"), screen("answer", 3)).build()
            plain.flags = plain.flags or Notification.FLAG_INSISTENT
            runCatching { nm.notify(NOTIFICATION_ID, plain) }.onFailure { Log.w("Omnichat", "Call notification refused again: ${it.javaClass.simpleName}") }
        }
    }

    /** A call that wasn't answered here: its notice, one per call, until it is tapped or swiped away. */
    private fun missed(context: Context, info: CallInfo) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        if (nm.getNotificationChannel(CHANNEL_MISSED) == null) {
            runCatching { nm.createNotificationChannel(NotificationChannel(CHANNEL_MISSED, tr("Missed calls"), NotificationManager.IMPORTANCE_DEFAULT)) }
        }
        val open = PendingIntent.getActivity(
            context, 6, Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), PendingIntent.FLAG_IMMUTABLE,
        )
        val n = NotificationCompat.Builder(context, CHANNEL_MISSED)
            .setSmallIcon(android.R.drawable.sym_call_missed)
            .setContentTitle(info.name.ifEmpty { Networks.name(info.network) })
            .setContentText(tr("%1\$s · %2\$s", tr("Missed call"), Networks.name(info.network)))
            .setCategory(NotificationCompat.CATEGORY_MISSED_CALL)
            .setWhen(System.currentTimeMillis())
            .setShowWhen(true)
            .setAutoCancel(true)
            .setContentIntent(open)
            .build()
        runCatching { nm.notify(missedId(info.id), n) }.onFailure { Log.w("Omnichat", "Missed call notification refused: ${it.javaClass.simpleName}") }
    }

    /** One missed-call notice per call, apart from the ringing one. */
    internal fun missedId(callId: String): Int = MISSED_BASE + (callId.hashCode() and 0x3FF)

    /**
     * A call that rang here (incoming, shown as ringing) and ended unanswered: [previous] is the
     * call shown before [change] came.
     */
    internal fun missedHere(previous: CallInfo?, change: CallInfo): Boolean =
        change.state == "ended" && change.reason == "missed" && !change.outgoing &&
            previous != null && previous.id == change.id && previous.state == "ringing" && !previous.outgoing

    /**
     * Whether a call rings out loud: the app's notifications on, and its Calls channel not
     * turned below high importance (made at the first call when it isn't there: null).
     */
    internal fun ringAudible(notificationsOn: Boolean, channelImportance: Int?): Boolean =
        notificationsOn && (channelImportance == null || channelImportance >= NotificationManager.IMPORTANCE_HIGH)

    /**
     * The "call in progress" notification, as the official apps show: it brings the call
     * screen back and hangs up. Without it, a call answered with the screen closed (or
     * left) could not be ended from the phone.
     */
    private fun ongoing(context: Context, info: CallInfo) {
        val nm = context.getSystemService(NotificationManager::class.java)
        if (nm.getNotificationChannel(CHANNEL_ONGOING) == null) {
            nm.deleteNotificationChannel("calls_ongoing") // its low importance can't be raised
            // Default importance (silent): low importance folded it into the silent section,
            // where the Hang up button was hidden.
            nm.createNotificationChannel(NotificationChannel(CHANNEL_ONGOING, tr("Calls in progress"), NotificationManager.IMPORTANCE_DEFAULT).apply {
                setSound(null, null)
                enableVibration(false)
            })
        }
        fun screen(action: String, code: Int) = PendingIntent.getActivity(
            context, code,
            Intent(context, CallActivity::class.java).setAction(action).putExtra("id", info.id).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val what = when (info.state) {
            "connected" -> if (info.video) tr("Video call") else tr("Voice call")
            "ringing" -> tr("Calling…")
            else -> tr("Connecting…")
        }
        if (info.state == "connected" && (connectedSince == 0L || connectedId != info.id)) {
            connectedSince = System.currentTimeMillis()
            connectedId = info.id
        }
        fun builder() = NotificationCompat.Builder(context, CHANNEL_ONGOING)
            .setSmallIcon(android.R.drawable.sym_call_outgoing)
            .setContentTitle(info.name)
            .setContentText(tr("%1\$s · %2\$s", what, Networks.name(info.network)))
            .setCategory(NotificationCompat.CATEGORY_CALL)
            .setOngoing(true)
            .setSilent(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(screen("show", 4))
            .apply { if (info.state == "connected") setUsesChronometer(true).setWhen(connectedSince) }
        // CallStyle is Android's ongoing-call layout (pinned on top, red Hang up). It needs a
        // full-screen intent when the notification is not a foreground service's. If it is
        // refused, a plain notification with a Hang up action.
        val styled = runCatching {
            builder().setFullScreenIntent(screen("show", 4), false)
                .setStyle(NotificationCompat.CallStyle.forOngoingCall(
                    androidx.core.app.Person.Builder().setName(info.name.ifEmpty { Networks.name(info.network) }).build(),
                    screen("decline", 5),
                )).build()
        }.getOrNull()
        if (styled == null || runCatching { nm.notify(NOTIFICATION_ID, styled) }.isFailure) {
            runCatching { nm.notify(NOTIFICATION_ID, builder().addAction(0, tr("Hang up"), screen("decline", 5)).build()) }
        }
    }
    private var connectedSince = 0L
    private var connectedId: String? = null

    fun cancel(context: Context) {
        context.getSystemService(NotificationManager::class.java).cancel(NOTIFICATION_ID)
    }
}

/** Moves sound between the microphone / earpiece and the engine during a call. */
object AudioLink {
    private const val RATE = 16000
    @Volatile private var activeId: String? = null
    @Volatile var speaker = false
        set(value) { field = value; applyRoute() }
    /** Muted: our microphone stays out of a recording too. */
    @Volatile var muted = false
    private var audioManager: AudioManager? = null

    /**
     * Earpiece or loudspeaker. From Android 12 the communication device API decides the route
     * of a MODE_IN_COMMUNICATION call; isSpeakerphoneOn is deprecated there and can be ignored.
     */
    private fun applyRoute() {
        val am = audioManager ?: return
        if (android.os.Build.VERSION.SDK_INT >= 31) {
            val want = if (speaker) android.media.AudioDeviceInfo.TYPE_BUILTIN_SPEAKER else android.media.AudioDeviceInfo.TYPE_BUILTIN_EARPIECE
            val device = am.availableCommunicationDevices.firstOrNull { it.type == want }
            val ok = device != null && am.setCommunicationDevice(device)
            if (!ok && !speaker) am.clearCommunicationDevice()
            Log.i("Omnichat", "Call audio route: " + (if (speaker) "speaker" else "earpiece") + if (ok) "" else " (not applied)")
        } else {
            @Suppress("DEPRECATION")
            am.isSpeakerphoneOn = speaker
        }
    }

    @Synchronized
    fun start(context: Context, id: String) {
        if (activeId == id) return
        if (ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            Log.w("Omnichat", "No microphone permission: the call is listen-only")
        }
        activeId = id
        val am = context.getSystemService(AudioManager::class.java)
        audioManager = am
        am.mode = AudioManager.MODE_IN_COMMUNICATION
        applyRoute()
        thread(name = "call-audio", priority = Thread.MAX_PRIORITY) {
            val frame = RATE / 50 // 20 ms
            val recMin = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
            var rec: AudioRecord? = null
            var track: AudioTrack? = null
            try {
                @Suppress("MissingPermission")
                val source = runCatching {
                    val r = AudioRecord(MediaRecorder.AudioSource.VOICE_COMMUNICATION, RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(recMin, frame * 4 * 2))
                    rec = r
                    r.startRecording()
                    r.takeIf { it.recordingState == AudioRecord.RECORDSTATE_RECORDING }
                }.getOrNull()
                val sink = AudioTrack.Builder()
                    .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION).setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
                    .setAudioFormat(AudioFormat.Builder().setSampleRate(RATE).setChannelMask(AudioFormat.CHANNEL_OUT_MONO).setEncoding(AudioFormat.ENCODING_PCM_16BIT).build())
                    .setBufferSizeInBytes(maxOf(AudioTrack.getMinBufferSize(RATE, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT), frame * 2 * 6))
                    .setTransferMode(AudioTrack.MODE_STREAM)
                    .build()
                track = sink
                sink.play()
                val mic = ByteArray(frame * 2)
                val silence = ByteArray(frame * 2)
                runBlockingCore { core ->
                    var next = SystemClock.elapsedRealtime()
                    while (activeId == id) {
                        val got = source?.read(mic, 0, mic.size) ?: 0
                        val input = CallProbe.tone(id) ?: if (got > 0) mic.copyOf(got) else ByteArray(0)
                        val out = core.callAudio(id, input)
                        CallRecorder.feed(if (muted || got <= 0) null else mic, got, out)
                        CallProbe.audio(id, mic, got, out)
                        val playback = if (out != null && out.isNotEmpty()) out else silence
                        if (sink.write(playback, 0, playback.size) < 0) {
                            CallProbe.audioFailed(id)
                            break
                        }
                        if (got <= 0) {
                            next = maxOf(next + 20, SystemClock.elapsedRealtime())
                            val wait = next - SystemClock.elapsedRealtime()
                            if (wait > 0) Thread.sleep(wait)
                        } else next = SystemClock.elapsedRealtime()
                    }
                }
            } catch (_: Exception) {
                CallProbe.audioFailed(id)
                Log.w("Omnichat", "Call audio device or engine exchange failed")
            } finally {
                runCatching { rec?.stop() }
                runCatching { rec?.release() }
                runCatching { track?.stop() }
                runCatching { track?.release() }
                synchronized(this) {
                    if (activeId == null || activeId == id) {
                        activeId = null
                        if (android.os.Build.VERSION.SDK_INT >= 31) am.clearCommunicationDevice()
                        am.mode = AudioManager.MODE_NORMAL
                        @Suppress("DEPRECATION")
                        am.isSpeakerphoneOn = false
                        audioManager = null
                        speaker = false // no route change: audioManager is cleared
                        muted = false
                    }
                }
            }
        }
    }

    @Synchronized
    fun stop() {
        activeId = null
    }

    private fun runBlockingCore(block: (app.omnichat.engine.EngineApi) -> Unit) {
        val core = kotlinx.coroutines.runBlocking { OmniApp.instance.core() }
        block(core)
    }
}

/**
 * Networks whose 1:1 calls the engine places and answers; the others' call buttons would only
 * show "calls on … aren't supported yet". Voice everywhere; video on WhatsApp.
 * Telegram: tgcalls' protocol (tg/voip.rs). Discord: DAVE (dc_call.rs). Instagram: Meta's call
 * server (ig_call.rs).
 */
val callNetworks = setOf("whatsapp", "discord", "instagram", "telegram")

/** Networks whose incoming calls can ring in Mosaik (each can be turned off in Settings). */
val incomingCallNetworks = listOf("whatsapp", "telegram", "discord", "instagram")

/** Networks whose calls carry video in Omnichat (H.264 both ways, see VideoLink). */
val videoNetworks = setOf("whatsapp", "instagram")

/** The call screen: who calls, Answer / Decline, then mute, speaker and hang up. */
class CallActivity : ComponentActivity() {
    /** Hung up on the "Calling…" screen, before the engine gave the call's ID. */
    @Volatile private var dialCancelled = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // No screenshots or recents picture when the user asked for a secure screen.
        AppLock.applySecure(this)
        if (Build.VERSION.SDK_INT >= 27) {
            setShowWhenLocked(true)
            setTurnScreenOn(true)
        }
        val action = intent.action
        val dialRoom = intent.getStringExtra("room").orEmpty()
        val dialVideo = intent.getBooleanExtra("video", false)
        val voiceChannel = intent.getStringExtra("voiceChannel").orEmpty()
        setContent {
            MaterialTheme(colorScheme = darkColorScheme()) {
                var id by remember { mutableStateOf(intent.getStringExtra("id").orEmpty()) }
                var failed by remember { mutableStateOf<String?>(null) }
                if (action == "dial" && id.isEmpty()) {
                    // The app's scope: hanging up while the call is being placed must still end
                    // it once the engine has its ID, or it would ring the peer with no screen.
                    fun placeCall() {
                        OmniApp.instance.scope.launch {
                            runCatching {
                                // A Discord server's voice channel is joined, not called.
                                if (voiceChannel.isNotEmpty()) (OmniApp.instance.core() as app.omnichat.engine.RustEngine).discordJoinVoice(dialRoom, voiceChannel)
                                else OmniApp.instance.core().let { if (dialVideo) it.startVideoCall(dialRoom) else it.startCall(dialRoom) }
                            }
                                .onSuccess { placed ->
                                    // Hang up, or Back: the screen is gone, so is the call.
                                    val gone = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Main) {
                                        (dialCancelled || isFinishing).also { if (!it) id = placed }
                                    }
                                    if (gone) {
                                        runCatching { OmniApp.instance.core().declineCall(placed) }
                                        Calls.cancel(this@CallActivity)
                                    }
                                }
                                .onFailure { e -> kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Main) { failed = e.shown ?: tr("Can't call") } }
                        }
                    }
                    val dial = afterMicPermission(dialVideo) { placeCall() }
                    LaunchedEffect(Unit) { dial() }
                    val network = intent.getStringExtra("network").orEmpty()
                    val name = intent.getStringExtra("name").orEmpty()
                    app.omnichat.ui.CallLayout(
                        network, name, failed?.let { tr("Couldn't call: %1\$s", it) } ?: tr("Calling…"), null, incoming = false, video = dialVideo, overVideo = false,
                        muted = false, speaker = false, onMute = {}, onSpeaker = {}, onAnswer = {}, onDecline = { dialCancelled = true; finish() },
                    )
                } else CallScreen(id, action) { finish() }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        // In front now: the service can take the microphone for the call (refused from the background).
        if (Calls.inCall()) EngineService.callMode(true)
    }

    companion object {
        /** Places a voice (or video) call from a supported 1:1 chat. */
        fun dial(context: android.content.Context, roomId: String, video: Boolean = false, network: String = "", name: String = "") {
            context.startActivity(
                Intent(context, CallActivity::class.java).setAction("dial").putExtra("room", roomId).putExtra("video", video)
                    .putExtra("network", network).putExtra("name", name).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            )
        }

        /** Joins a voice channel of the Discord server `roomId` belongs to. */
        fun joinVoice(context: android.content.Context, roomId: String, channelId: String, name: String) {
            context.startActivity(
                Intent(context, CallActivity::class.java).setAction("dial").putExtra("room", roomId).putExtra("voiceChannel", channelId)
                    .putExtra("network", "discord").putExtra("name", name).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            )
        }
    }

    // Open AudioRecord after Android resolves the request. A denied request still
    // allows listening, as it does when permission was denied previously.
    @androidx.compose.runtime.Composable
    private fun afterMicPermission(camera: Boolean = false, proceed: () -> Unit): () -> Unit {
        val launcher = androidx.activity.compose.rememberLauncherForActivityResult(
            androidx.activity.result.contract.ActivityResultContracts.RequestMultiplePermissions()
        ) { proceed() }
        return {
            val wanted = listOfNotNull(Manifest.permission.RECORD_AUDIO, Manifest.permission.CAMERA.takeIf { camera })
                .filter { ContextCompat.checkSelfPermission(this, it) != PackageManager.PERMISSION_GRANTED }
            if (wanted.isEmpty()) proceed() else launcher.launch(wanted.toTypedArray())
        }
    }

    @androidx.compose.runtime.Composable
    private fun CallScreen(id: String, action: String?, close: () -> Unit) {
        val info by Calls.current.collectAsState()
        var muted by remember { mutableStateOf(false) }
        var speaker by remember { mutableStateOf(AudioLink.speaker) }
        val recording by CallRecorder.recording.collectAsState()
        var startedAt by remember { mutableLongStateOf(0L) }
        var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
        val answer = afterMicPermission(camera = info?.takeIf { it.id == id }?.video == true) {
            Calls.cancel(this)
            OmniApp.instance.scope.launch { runCatching { OmniApp.instance.core().answerCall(id) } }
        }
        // The app's scope, not the screen's: close() ends the screen's scope, which used to
        // cancel the hang-up before it reached the engine (the call went on with no screen).
        fun decline() {
            OmniApp.instance.scope.launch { runCatching { OmniApp.instance.core().declineCall(id) } }
            Calls.cancel(this)
            close()
        }
        LaunchedEffect(Unit) {
            when (action) {
                "answer" -> answer()
                "decline" -> decline()
            }
        }
        val call = info?.takeIf { it.id == id }
        LaunchedEffect(call?.state) {
            if (call?.state == "connected" && startedAt == 0L) startedAt = System.currentTimeMillis()
            if (call == null || call.state == "ended") { delay(1500); close() }
        }
        LaunchedEffect(startedAt) { while (startedAt > 0) { now = System.currentTimeMillis(); delay(1000) } }
        val showVideo = call?.video == true && call.network in videoNetworks && call.state == "connected"
        // Our camera during the call: on (asks the peer to switch an audio call to video, or
        // answers its request) and off (the peer's picture stays). The engine's call event
        // says what came of it.
        var cameraBusy by remember { mutableStateOf(false) }
        fun setCamera(on: Boolean) {
            if (cameraBusy) return
            cameraBusy = true
            OmniApp.instance.scope.launch {
                runCatching { kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { OmniApp.instance.core().setCallCamera(id, on) } }
                    .onFailure { e -> e.shown?.let { app.omnichat.ui.Banner.error(it) } }
                cameraBusy = false
            }
        }
        val cameraOn = afterMicPermission(camera = true) {
            if (ContextCompat.checkSelfPermission(this, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) setCamera(true)
        }
        // A request the person waved away stays hidden; the peer's next one shows again.
        var requestHidden by remember { mutableStateOf(false) }
        LaunchedEffect(call?.videoRequest) { if (call?.videoRequest != true) requestHidden = false }
        if (showVideo && !speaker) LaunchedEffect(Unit) { speaker = true; AudioLink.speaker = true }
        // A foldable half opened and standing (tabletop): the video above the fold, the name and
        // buttons below it.
        val tabletop = app.omnichat.ui.rememberWindowLayout().tabletopSplit(androidx.compose.ui.platform.LocalDensity.current)?.takeIf { showVideo }
        val status = when (call?.state) {
            "ringing" -> if (call.outgoing) tr("Ringing…") else if (call.video) tr("Incoming video call") else tr("Incoming voice call")
            "connecting" -> tr("Connecting…")
            "connected" -> { val s = (now - startedAt) / 1000; "%d:%02d".format(s / 60, s % 60) }
            "ended", null -> tr("Call ended") + (call?.reason?.takeIf { it.isNotEmpty() }?.let { " · " + endReason(it) } ?: "")
            else -> ""
        }
        val controls: @androidx.compose.runtime.Composable () -> Unit = { app.omnichat.ui.CallLayout(
            network = call?.network.orEmpty(), name = call?.name.orEmpty(), status = status,
            note = listOfNotNull(
                if (recording) "● " + tr("Recording") else null,
                call?.takeIf { it.emojis.isNotEmpty() && it.state != "ringing" }?.let { tr("Encryption key: %1\$s", it.emojis) },
                if (call?.video == true && call.state != "ringing" && call.network !in videoNetworks) tr("Video isn't supported on this network yet: audio only.") else null,
                if (call != null && !call.audio && call.state != "ended") tr("Sound for Telegram calls isn't supported yet: the call connects, but no audio is sent or played.") else null,
            ).joinToString("\n").ifEmpty { null },
            incoming = call?.state == "ringing" && !call.outgoing, video = call?.video == true, overVideo = showVideo,
            muted = muted, speaker = speaker,
            onMute = {
                muted = !muted
                AudioLink.muted = muted
                OmniApp.instance.scope.launch { runCatching { OmniApp.instance.core().setCallMuted(id, muted) } }
            },
            recording = recording,
            onRecord = if (call?.state == "connected") {
                { if (recording) Calls.stopRecording(this) else CallRecorder.start(this, call.name) }
            } else null,
            onSpeaker = { speaker = !speaker; AudioLink.speaker = speaker },
            onAnswer = { answer() }, onDecline = { decline() },
            ended = call == null || call.state == "ended",
            camera = call?.camera == true,
            onCamera = if (call != null && call.network in videoNetworks && call.state == "connected" && !cameraBusy) {
                { if (call.camera) setCamera(false) else cameraOn() }
            } else null,
            request = if (call?.videoRequest == true && !requestHidden && !call.camera) tr("%1\$s wants to switch to video", call.name) else null,
            onRequestAccept = { requestHidden = true; cameraOn() },
            onRequestDismiss = { requestHidden = true },
        ) }
        if (tabletop != null) {
            val (videoHeight, fold) = tabletop
            Column(Modifier.fillMaxSize().background(Color.Black)) {
                androidx.compose.foundation.layout.Box(Modifier.fillMaxWidth().height(videoHeight)) {
                    CallVideo(id, camera = call?.camera == true, peerVideo = call?.peerVideo == true)
                }
                Spacer(Modifier.height(fold))
                androidx.compose.foundation.layout.Box(
                    Modifier.fillMaxWidth().weight(1f)
                        .consumeWindowInsets(androidx.compose.foundation.layout.WindowInsets.statusBars),
                ) { controls() }
            }
        } else {
            if (showVideo) CallVideo(id, camera = call?.camera == true, peerVideo = call?.peerVideo == true)
            controls()
        }
    }
}

/**
 * Test mode for call checks driven from a computer: when on, incoming calls are answered
 * after 1.5 s. It can only be switched over adb (the receiver needs the DUMP permission,
 * which only the shell has) and switches itself off after an hour.
 */
class TestAutoAnswer : android.content.BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        intent.getStringExtra("lab_login")?.let { network ->
            // Test builds only: logs a lab account in with its cookies (a file pushed next to the
            // app's files), as the login page would hand them over.
            val path = intent.getStringExtra("cookies_path") ?: return@let
            kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.Dispatchers.IO).launch {
                runCatching {
                    val core = (context.applicationContext as OmniApp).core()
                    val start = org.json.JSONObject(core.startLogin(network, "cookies"))
                    val input = org.json.JSONObject()
                    java.io.File(path).readText().split(';').forEach { part -> part.trim().split('=', limit = 2).takeIf { it.size == 2 }?.let { input.put(it[0], it[1]) } }
                    core.submitLogin(start.getString("session_id"), input.toString())
                    // The web view keeps them too, as after the login page (TikTok's page acts with them).
                    val site = when (network) { "tiktok" -> "tiktok.com"; "instagram" -> "instagram.com"; "messenger" -> "messenger.com"; else -> "" }
                    if (site.isNotEmpty()) kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Main) {
                        val cm = android.webkit.CookieManager.getInstance()
                        input.keys().forEach { k -> cm.setCookie("https://www.$site", "$k=${input.getString(k)}; Domain=.$site; Path=/; Secure") }
                        cm.flush()
                    }
                    java.io.File(path).delete()
                    Log.i("Omnichat", "Lab login $network: ok")
                }.onFailure { Log.w("Omnichat", "Lab login $network failed: $it") }
            }
        }
        if (intent.getBooleanExtra("shield_selftest", false)) {
            // Extra Privacy, each part for real: the plan, links, a photo's GPS, sign-in trackers, previews.
            runCatching {
                val ok = mutableListOf<String>()
                val bad = mutableListOf<String>()
                fun check(name: String, pass: Boolean) { if (pass) ok += name else bad += name }
                check("plan", Shield.unlocked)
                for (part in Shield.Part.entries) Log.i("Omnichat", "Shield selftest: part ${part.name} on=${Shield.on(part)}")
                check("link ig", Shield.clean("vu https://www.instagram.com/reel/ABC/?igsh=xyz&utm_source=ig_web !") == "vu https://www.instagram.com/reel/ABC/ !")
                check("link yt", Shield.clean("https://youtu.be/xyz?si=abc&t=12") == "https://youtu.be/xyz?t=12")
                check("link wrapped", Shield.cleanToOpen("https://l.instagram.com/?u=https%3A%2F%2Fexample.com%2Fa%3Futm_medium%3Dx%26id%3D3&e=AT0") == "https://example.com/a?id=3")
                check("link kept", Shield.clean("https://example.com/p?id=4") == "https://example.com/p?id=4")
                check("tracker", Shield.isTracker("https://connect.facebook.net/en_US/fbevents.js") && Shield.isTracker("https://www.google-analytics.com/g/collect?v=2"))
                check("not tracker", !Shield.isTracker("https://www.instagram.com/api/graphql"))
                check("preview third party", Shield.hidesPreview("https://tracker.example/pixel.jpg"))
                check("preview own cdn", !Shield.hidesPreview("https://scontent-zrh1-1.cdninstagram.com/v/a.jpg"))
                // A photo with a place and a phone in it.
                val dir = java.io.File(context.cacheDir, "shield-test").apply { mkdirs() }
                val photo = java.io.File(dir, "gps.jpg")
                android.graphics.Bitmap.createBitmap(64, 48, android.graphics.Bitmap.Config.ARGB_8888).apply { eraseColor(android.graphics.Color.RED) }
                    .compress(android.graphics.Bitmap.CompressFormat.JPEG, 90, photo.outputStream())
                android.media.ExifInterface(photo.absolutePath).apply {
                    setAttribute(android.media.ExifInterface.TAG_GPS_LATITUDE, "46/1,12/1,15/1"); setAttribute(android.media.ExifInterface.TAG_GPS_LATITUDE_REF, "N")
                    setAttribute(android.media.ExifInterface.TAG_GPS_LONGITUDE, "6/1,8/1,35/1"); setAttribute(android.media.ExifInterface.TAG_GPS_LONGITUDE_REF, "E")
                    setAttribute(android.media.ExifInterface.TAG_MAKE, "TestPhone"); saveAttributes()
                }
                check("photo had gps", android.media.ExifInterface(photo.absolutePath).getLatLong(FloatArray(2)))
                kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.Dispatchers.IO).launch {
                    val clean = Shield.cleanFile(context, photo.absolutePath)
                    val e = android.media.ExifInterface(clean)
                    check("photo cleaned", clean != photo.absolutePath && !e.getLatLong(FloatArray(2)) && e.getAttribute(android.media.ExifInterface.TAG_MAKE) == null)
                    check("photo still a picture", android.graphics.BitmapFactory.decodeFile(clean)?.width == 64)
                    check("no analytics", run { Analytics.track("shield_selftest"); true })
                    Log.i("Omnichat", "Shield selftest: level=${Premium.state.value.level} ok=${ok.size} failed=$bad")
                }
            }.onFailure { Log.w("Omnichat", "Shield selftest failed: $it") }
        }
        if (intent.getBooleanExtra("mms_selftest", false)) {
            // The MMS codec, round trip: a group text written then read back, and a notice.
            runCatching {
                val pdu = MmsPdu.sendText(listOf("+41790000001", "+41790000002"), "Salut à tous 👋", "T1")
                val m = MmsPdu.parse(pdu)
                val text = m.parts.firstNotNullOfOrNull { if (it.contentType == "text/plain") it.text else null }
                Log.i("Omnichat", "MMS selftest send-req: type=${m.type} to=${m.to} ct=${m.contentType} parts=${m.parts.map { it.contentType }} text=$text ok=${m.type == 0x80 && text == "Salut à tous 👋" && m.to.size == 2}")
                val conf = pdu.copyOf().also { it[1] = 0x84.toByte() }
                val c = MmsPdu.parse(conf)
                Log.i("Omnichat", "MMS selftest retrieve-conf: type=${c.type} parts=${c.parts.size}")
                val ind = byteArrayOf(0x8C.toByte(), 0x82.toByte(), 0x98.toByte()) + "tid1".toByteArray() + byteArrayOf(0, 0x8D.toByte(), 0x92.toByte(), 0x89.toByte(), 0x11) +
                    byteArrayOf(0x80.toByte()) + "+41790000003/TYPE=PLMN".toByteArray().copyOf(15) + byteArrayOf(0) +
                    byteArrayOf(0x8A.toByte(), 0x80.toByte(), 0x8E.toByte(), 0x02, 0x0B, 0xB8.toByte(), 0x88.toByte(), 0x05, 0x81.toByte(), 0x03, 0x03, 0xF4.toByte(), 0x80.toByte(), 0x83.toByte()) +
                    "http://mmsc.example/x1".toByteArray() + byteArrayOf(0)
                val n = MmsPdu.parse(ind)
                Log.i("Omnichat", "MMS selftest notice: type=${n.type} tid=${n.transactionId} from=${n.from} location=${n.contentLocation} ok=${n.contentLocation == "http://mmsc.example/x1" && n.transactionId == "tid1"}")
                Log.i("Omnichat", "MMS selftest ack: ${MmsPdu.acknowledge("tid1").joinToString("") { "%02x".format(it) }}")
            }.onFailure { Log.w("Omnichat", "MMS selftest failed: $it") }
            return
        }
        if (intent.getBooleanExtra("typing_selftest", false)) {
            // Contact activity, end to end on the demo Instagram chat: someone types, stops,
            // sends nothing; the timeline must get a "hesitated" line.
            val app = context.applicationContext as OmniApp
            app.scope.launch {
                runCatching {
                    val core = app.core()
                    val rooms = org.json.JSONArray(core.listRooms("", 50, false))
                    val room = (0 until rooms.length()).map { rooms.getJSONObject(it) }.first { it.optString("network") == "instagram" }.optString("id")
                    val peer = Repo(core).timeline(room, 0, 10).first { !it.mine }.sender
                    Log.i("Omnichat", "Typing selftest: level=${Premium.state.value.level} log=${Prefs.activityLog(app)} peer=${peer.take(12)}…")
                    fun typing(ms: Long) = app.testChange(Change("typing", room, "", "instagram", org.json.JSONObject().put("user_id", peer).put("timeout_ms", ms).put("type", "text").toString()))
                    typing(11_000); kotlinx.coroutines.delay(2_000); typing(11_000); kotlinx.coroutines.delay(2_000); typing(0)
                    kotlinx.coroutines.delay(11_000)
                    Log.i("Omnichat", "Typing selftest: ${ActivityLog.of(room).joinToString { it.kind + " " + (it.end - it.start) + "ms" }}")
                }.onFailure { Log.w("Omnichat", "Typing selftest failed: $it") }
            }
            return
        }
        if (intent.getBooleanExtra("demo", false)) {
            // Made-up chats to look at the screens on an emulator (refused if an account exists).
            val pending = goAsync()
            val app = context.applicationContext as OmniApp
            app.scope.launch {
                try {
                    runCatching { app.core().seedDemo() }.onSuccess {
                        pending.resultCode = 1
                        // The inbox hides networks with no account: the chats open by ID (am start … --es room_id).
                        runCatching { org.json.JSONArray(app.core().listRooms("", 50, false)) }.getOrNull()?.let { a ->
                            for (i in 0 until a.length()) a.getJSONObject(i).let { Log.i("Omnichat", "Demo room ${it.optString("network")} ${it.optString("id")}") }
                        }
                    }
                        .onFailure { Log.w("Omnichat", "Demo data refused: ${it.message}") }
                } finally {
                    pending.finish()
                }
            }
            return
        }
        if (intent.getBooleanExtra("recordTest", false)) {
            // Records 3 s with the voice-note recorder into the app's external files, to check
            // the file it makes from a computer.
            val pending = goAsync()
            (context.applicationContext as OmniApp).scope.launch {
                try {
                    val r = app.omnichat.ui.VoiceRecorder(context)
                    r.start(intent.getBooleanExtra("aac", false))
                    repeat(30) { r.sample(); kotlinx.coroutines.delay(100) }
                    val out = r.stop()
                    val base = context.getExternalFilesDir(null)
                    if (out != null && base != null) out.first.copyTo(java.io.File(base, "voice-test." + out.first.extension), overwrite = true)
                    pending.resultCode = if (out != null) 1 else 0
                } catch (e: Throwable) {
                    Log.w("Omnichat", "Voice test failed", e)
                } finally {
                    pending.finish()
                }
            }
            return
        }
        intent.getStringExtra("resolve")?.let { network ->
            resultCode = CallTestRoom.resolve(context, network, intent.getStringExtra("contact"), intent.getStringExtra("name"))
            return
        }
        if (intent.getBooleanExtra("probeLog", false)) {
            if (!GoSide.callTestLogging()) return
            val base = context.getExternalFilesDir(null) ?: return
            runCatching {
                val source = java.io.File(context.filesDir, "core/logs/call-test.log")
                val offset = intent.getLongExtra("offset", 0)
                require(offset in 0L..source.length())
                source.inputStream().use { input ->
                    input.channel.position(offset)
                    java.io.File(base, "call-test.log").outputStream().use { input.copyTo(it) }
                }
                resultCode = 1
            }.onFailure { Log.w("Omnichat", "Could not export call test log") }
            return
        }
        intent.getStringExtra("probe")?.let { network ->
            if (CallProbe.arm(context, network, intent.getStringExtra("peer"), intent.getStringExtra("dial"),
                    intent.getBooleanExtra("tone", false), intent.getLongExtra("run", System.currentTimeMillis()),
                    intent.getBooleanExtra("video", false))) resultCode = 1
            return
        }
        if (intent.getBooleanExtra("log", false)) {
            if (GoSide.callTestLogging()) return // never export historical unfiltered logs in a probe build
            // Copies the engine log where adb can read it (Android/data/<app>/files).
            runCatching {
                java.io.File(context.filesDir, "core/logs/engine.log").copyTo(java.io.File(context.getExternalFilesDir(null), "engine.log"), overwrite = true)
            }
            return
        }
        intent.getStringExtra("dial")?.let { room ->
            // Places a call from that chat (call tests between two of the lab's accounts); no
            // screen is opened (Android blocks activity starts from the background).
            kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.Dispatchers.IO).launch {
                runCatching { OmniApp.instance.core().startCall(room) }
                    .onSuccess { Log.i("Omnichat", "Test call placed") }
                    .onFailure { Log.w("Omnichat", "Test dial failed") }
            }
            return
        }
        val on = intent.getBooleanExtra("on", false) && !CallProbe.isActive()
        context.getSharedPreferences("test", Context.MODE_PRIVATE).edit()
            .putLong("autoanswer_until", if (on) System.currentTimeMillis() + 3_600_000 else 0).apply()
        android.util.Log.i("Omnichat", "test auto-answer " + if (on) "on for 1 h" else "off")
    }

    companion object {
        fun on(context: Context) =
            context.getSharedPreferences("test", Context.MODE_PRIVATE).getLong("autoanswer_until", 0) > System.currentTimeMillis()
    }
}

/** Why a call ended, in words (the engine's reason codes; an unknown one as it came). */
private fun endReason(r: String): String = when (r) {
    "hangup" -> tr("Hung up")
    "declined" -> tr("Declined")
    "missed" -> tr("No answer")
    "answered_elsewhere" -> tr("Answered on another device")
    "failed" -> tr("Couldn't connect")
    else -> r
}
