package app.omnichat

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import androidx.compose.runtime.mutableIntStateOf

/**
 * Media auto-download, as WhatsApp has it: for each kind of connection (mobile data, Wi-Fi,
 * roaming) the kinds of media that download by themselves. The rest shows its place with its
 * size, and a tap downloads it. Voice messages always download; thumbnails and blurred
 * previews always show.
 *
 * The connection is the phone's at the time: a network not counted (Wi-Fi, Ethernet) uses the
 * Wi-Fi choice, a counted one the mobile data choice (a phone's hotspot too), and mobile data
 * abroad the roaming choice. With Android's Data Saver on, only voice messages download by
 * themselves on a counted network.
 */
object AutoDownload {
    enum class Kind(val key: String) { PHOTO("photo"), AUDIO("audio"), VIDEO("video"), DOCUMENT("document"), VOICE("voice") }

    enum class Connection { WIFI, MOBILE, ROAMING, OFFLINE }

    /** The kinds chosen for each connection (voice messages are never in a choice: always on). */
    data class Choices(val mobile: Set<Kind>, val wifi: Set<Kind>, val roaming: Set<Kind>) {
        fun of(connection: Connection): Set<Kind> = when (connection) {
            Connection.WIFI -> wifi
            Connection.ROAMING -> roaming
            // Offline nothing downloads anyway; what is asked meanwhile follows mobile data.
            Connection.MOBILE, Connection.OFFLINE -> mobile
        }
    }

    /** The kinds a user can choose, in the order the settings list them. */
    val CHOOSABLE = listOf(Kind.PHOTO, Kind.AUDIO, Kind.VIDEO, Kind.DOCUMENT)

    /** WhatsApp's defaults: photos on mobile data, everything on Wi-Fi, nothing when roaming. */
    val DEFAULTS = Choices(mobile = setOf(Kind.PHOTO), wifi = CHOOSABLE.toSet(), roaming = emptySet())

    /** Videos and documents larger than this wait for a tap even where they download by themselves. */
    const val LARGE_BYTES = 100L * 1024 * 1024

    // ---- The decision (no Android in it: unit tested) ----

    /**
     * Whether media of [kind] downloads by itself on [connection] with [choices]. [dataSaver]:
     * Android's Data Saver is on for Mosaik. [bytes]: the file's size when known (0 otherwise).
     */
    fun allows(kind: Kind, connection: Connection, choices: Choices, dataSaver: Boolean = false, bytes: Long = 0L): Boolean {
        if (kind == Kind.VOICE) return true
        if (dataSaver && connection != Connection.WIFI) return false
        if ((kind == Kind.VIDEO || kind == Kind.DOCUMENT) && bytes > LARGE_BYTES) return false
        return kind in choices.of(connection)
    }

    /** The connection from what Android says of the network in use. */
    fun classify(online: Boolean, cellular: Boolean, roaming: Boolean, metered: Boolean): Connection = when {
        !online -> Connection.OFFLINE
        cellular && roaming -> Connection.ROAMING
        metered -> Connection.MOBILE
        else -> Connection.WIFI
    }

    /**
     * The choices from the setting before this one ("Download photos automatically": "always",
     * "wifi", "never", or null when it was never changed). Photos keep what was chosen for
     * them; the other kinds follow WhatsApp, except after "never", which keeps everything waiting
     * for a tap.
     */
    fun migrate(old: String?): Choices = when (old) {
        "never" -> Choices(emptySet(), emptySet(), emptySet())
        "wifi" -> DEFAULTS.copy(mobile = emptySet(), roaming = emptySet())
        "always" -> DEFAULTS.copy(roaming = setOf(Kind.PHOTO))
        else -> DEFAULTS
    }

    fun encode(kinds: Set<Kind>): String = CHOOSABLE.filter { it in kinds }.joinToString(",") { it.key }
    fun decode(raw: String): Set<Kind> = raw.split(',').mapNotNull { k -> CHOOSABLE.firstOrNull { it.key == k.trim() } }.toSet()

    /** The kind of a message's media, or null for what is not downloaded media (texts, stickers…). */
    fun kindOf(msgType: String, content: org.json.JSONObject): Kind? = when (msgType) {
        "m.image" -> Kind.PHOTO
        "m.video" -> Kind.VIDEO
        "m.audio" -> if (content.has("org.matrix.msc3245.voice") || content.has("org.matrix.msc1767.audio")) Kind.VOICE else Kind.AUDIO
        "m.file" -> Kind.DOCUMENT
        else -> null
    }

    // ---- The settings ----

    private const val MOBILE = "autodl_mobile"
    private const val WIFI = "autodl_wifi"
    private const val ROAMING = "autodl_roaming"

    /** Changes of the choices or of the connection: the chats look again at what they show. */
    val version = mutableIntStateOf(0)

    private fun prefs(context: Context) = context.getSharedPreferences("settings", Context.MODE_PRIVATE)

    @Volatile private var cached: Choices? = null

    fun choices(context: Context): Choices {
        cached?.let { return it }
        val p = prefs(context)
        val read = if (p.contains(WIFI)) {
            Choices(decode(p.getString(MOBILE, "").orEmpty()), decode(p.getString(WIFI, "").orEmpty()), decode(p.getString(ROAMING, "").orEmpty()))
        } else {
            // First run with this setting: from the photos one before it, which then goes.
            migrate(p.getString("photo_download", null)).also { c ->
                p.edit().putString(MOBILE, encode(c.mobile)).putString(WIFI, encode(c.wifi)).putString(ROAMING, encode(c.roaming))
                    .remove("photo_download").apply()
            }
        }
        cached = read
        return read
    }

    fun set(context: Context, connection: Connection, kinds: Set<Kind>) {
        val key = when (connection) { Connection.WIFI -> WIFI; Connection.ROAMING -> ROAMING; else -> MOBILE }
        val now = choices(context)
        cached = when (connection) {
            Connection.WIFI -> now.copy(wifi = kinds)
            Connection.ROAMING -> now.copy(roaming = kinds)
            else -> now.copy(mobile = kinds)
        }
        prefs(context).edit().putString(key, encode(kinds)).apply()
        version.intValue++
    }

    // ---- The connection, now ----

    @Volatile private var known: Connection? = null
    @Volatile private var watching = false

    /** The phone's connection now; followed from the first call on, so the chats see it change ([version]). */
    fun connection(context: Context): Connection {
        watch(context.applicationContext)
        return known ?: read(context).also { known = it }
    }

    private fun read(context: Context): Connection {
        val cm = context.getSystemService(ConnectivityManager::class.java) ?: return Connection.WIFI
        val caps = cm.activeNetwork?.let { cm.getNetworkCapabilities(it) } ?: return Connection.OFFLINE
        return of(caps)
    }

    /** Counted: neither unmetered nor, for now, free (some 5G plans). */
    private fun of(caps: NetworkCapabilities): Connection = classify(
        online = true,
        cellular = caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR),
        roaming = !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_ROAMING),
        metered = !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED) &&
            !(android.os.Build.VERSION.SDK_INT >= 30 && caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_TEMPORARILY_NOT_METERED)),
    )

    @Synchronized private fun watch(context: Context) {
        if (watching) return
        watching = true
        val cm = context.getSystemService(ConnectivityManager::class.java) ?: return
        runCatching {
            cm.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
                override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) = changed(of(caps))
                // Called only when no other network takes over (a new one comes as its capabilities).
                override fun onLost(network: Network) = changed(Connection.OFFLINE)
            })
        }
    }

    private fun changed(to: Connection) {
        if (known == to) return
        known = to
        version.intValue++
    }

    /** Android's Data Saver is on and holds Mosaik back (on counted networks). */
    fun dataSaver(context: Context): Boolean = runCatching {
        context.getSystemService(ConnectivityManager::class.java)?.restrictBackgroundStatus == ConnectivityManager.RESTRICT_BACKGROUND_STATUS_ENABLED
    }.getOrDefault(false)

    /** Whether media of [kind] ([bytes] long, 0 when unknown) downloads by itself right now. */
    fun now(context: Context, kind: Kind, bytes: Long = 0L): Boolean =
        allows(kind, connection(context), choices(context), dataSaver(context), bytes)

    /** Whether a message's media downloads by itself right now (always for what isn't media). */
    fun now(context: Context, msg: Message): Boolean {
        val kind = kindOf(msg.msgType, msg.content) ?: return true
        return now(context, kind, msg.content.optJSONObject("info")?.optLong("size") ?: 0L)
    }
}
