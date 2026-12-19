package app.omnichat

import android.content.Context
import androidx.compose.ui.graphics.Color
import app.omnichat.engine.EngineApi
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

/** How long a Snapchat chat stays in "All" after its last chat, when only Snaps follow: 3 days. */
const val SNAP_QUIET_MS = 3 * 24 * 3600_000L

data class Room(
    val id: String,
    val network: String,
    val name: String,
    val avatar: String,
    val isDm: Boolean,
    val lastTs: Long,
    val unread: Int,
    val markedUnread: Boolean,
    val muted: Boolean,
    val preview: String,
    val previewFrom: String,
    val previewMine: Boolean,
    val pinned: Boolean = false,
    val archived: Boolean = false,
    val community: String = "",
    val communityId: String = "",
    val communityAvatar: String = "",
    /** 1:1 chat whose other person is online now. */
    val online: Boolean = false,
    /** A message request: someone you don't know wrote first. */
    val request: Boolean = false,
    /** The account the chat is on (a network can have several). */
    val loginId: String = "",
    /** A server's channel (Discord): the server's name; "" for any other chat. */
    val server: String = "",
    /** Unread messages that concern the user in a server channel (mentions). */
    val mentionUnread: Int = 0,
    /** A server channel's place in its server: its own name, kind (0 text, 5 announcements),
     *  category and their order, and whether Discord has messages the user hasn't read. */
    val channel: String = "",
    val channelType: Int = 0,
    val channelPos: Int = 0,
    val category: String = "",
    val categoryPos: Int = -1,
    val hasNew: Boolean = false,
    /** The user's own last message: "pending", "sent" or "failed" ("" when the last is someone else's). */
    val previewStatus: String = "",
    /** The first message not read yet (given when one chat is read on its own). */
    val firstUnread: String = "",
    /** Our last message was opened/read by the other side (Snapchat "Opened", blue ticks). */
    val previewRead: Boolean = false,
    /** Matrix/Mosaik room tags (favourite, lowpriority, custom folders). */
    val tags: List<String> = emptyList(),
    /** Telegram broadcast channel / supergroup community (kept out of "All" unless mentioned). */
    val isCommunity: Boolean = false,
    /** Snapchat: Snaps not opened yet that can be watched here, whether the oldest has sound
     *  (purple instead of red), Snaps only the phone can open, and chats not read yet. */
    val snapsNew: Int = 0,
    /** Snapchat: the latest message is a Snap or a notice about one. */
    val lastIsSnap: Boolean = false,
    /** Snapchat: the chat holds something besides Snaps and notices about them (a text, a photo
     *  or voice note sent in chat, a call); see [shownInAll]. */
    val hasChat: Boolean = true,
    /** Snapchat: when the last of those was, 0 when there is none, -1 when the engine doesn't say. */
    val lastChatTs: Long = -1,
    val snapAudio: Boolean = false,
    val snapsPhone: Int = 0,
    val chatsNew: Int = 0,
    /** Read here in ghost mode (or with read receipts off): the others still see it unread. */
    val readHereOnly: Boolean = false,
    /** The chat's own ghost mode (apart from the app's). */
    val ghost: Boolean = false,
    /** The chat's first message is here: nothing older on the network. */
    val historyStart: Boolean = false,
    val privateAccount: Boolean = false,
    /** A WhatsApp community's group: "announcement", "general" or "" (an ordinary group). */
    val communityRole: String = "",
    /** The last line is a system line (someone added, a call): its `com.omnichat.notice`, as JSON text. */
    val previewNotice: String = "",
    /** The last line's text when the engine wrote it (a kind of message, a notice): its
     *  `{t, a?, r?}` as JSON text, written in the app's language by [shownPreview]. */
    val previewI18n: String = "",
    /** The server's place in the user's own Discord list (their folders); -1 when unknown. */
    val serverPos: Int = -1,
) {
    /** The list's line in the app's language: the engine's words translated, the person's own as they are. */
    val shownPreview: String get() =
        previewI18n.takeIf { it.isNotEmpty() }?.let { runCatching { engineSaid(JSONObject(it)) }.getOrNull() } ?: preview

    /** Something new here. Snapchat counts Snaps not opened and chats not read apart (opening a
     *  Snap from the list leaves the chats unread, and reading the chat leaves the Snaps new). */
    val hasUnread: Boolean get() = markedUnread ||
        if (network == "snapchat") snapsNew + snapsPhone + chatsNew > 0 else unread > 0

    /** In "All": every chat except Discord server channels and Telegram communities (unless mentioned). */
    val inAll: Boolean get() = (server.isEmpty() && !isCommunity) || mentionUnread > 0

    /** A Snapchat chat of Snaps only: nothing in it but Snaps (opened or not) and notices about them. */
    val isSnapOnly: Boolean
        get() = network == "snapchat" && !hasChat && chatsNew == 0 && !markedUnread

    /**
     * Whether this chat shows in the unified "All" inbox given the user's Snaps opt-in preference.
     * With Snaps hidden from "All", a Snapchat chat shows there while people talk in it: one with
     * nothing but Snaps for [SNAP_QUIET_MS] (or ever) stays in the Snapchat tab, until a new chat
     * comes. An unread chat, or one marked unread or pinned, stays.
     */
    fun shownInAll(includeSnaps: Boolean): Boolean {
        if (!inAll) return false
        if (includeSnaps || network != "snapchat") return true
        if (isSnapOnly) return false
        if (chatsNew > 0 || markedUnread || pinned || lastChatTs < 0) return true
        return System.currentTimeMillis() - lastChatTs < SNAP_QUIET_MS
    }

    /** Unread badge count in "All" (excludes Snaps when Snaps are hidden from "All"). */
    fun unreadInAll(includeSnaps: Boolean): Boolean = when {
        network == "snapchat" && !includeSnaps -> markedUnread || chatsNew > 0
        else -> hasUnread
    }
}

data class SearchHit(
    val roomId: String, val roomName: String, val network: String,
    val eventId: String, val ts: Long, val senderName: String, val body: String,
    /** The text around the words found, each between U+0002 and U+0003 ("" for a chat's name). */
    val snippet: String = "",
    /** Found in the transcript of a voice message. */
    val inTranscript: Boolean = false,
) {
    companion object {
        fun parse(o: JSONObject) = SearchHit(
            o.getString("room_id"), o.optString("room_name"), o.optString("network"), o.optString("event_id"),
            o.optLong("ts"), o.optString("sender_name"), o.optString("body"), o.optString("snippet"), o.optBoolean("in_transcript"),
        )
    }
}

data class Reaction(val key: String, val count: Int, val mine: Boolean, val myEvent: String, val events: List<String>, val senders: List<String> = emptyList())

data class Message(
    val id: String,
    val sender: String,
    val senderName: String,
    val mine: Boolean,
    val ts: Long,
    val content: JSONObject,
    val edited: Boolean,
    val redacted: Boolean,
    val status: String,
    val statusMsg: String,
    val reactions: List<Reaction>,
    /** Ours, and read by the other side (double blue ticks). */
    val read: Boolean = false,
    val starred: Boolean = false,
    /** Deleted by its sender, still shown (premium keeps what others delete). */
    val deleted: Boolean = false,
) {
    val msgType: String get() = content.optString("msgtype")
    val body: String get() = content.optString("body")
    val mediaUrl: String get() = content.optString("url")
    val replyTo: String
        get() = content.optJSONObject("m.relates_to")?.optJSONObject("m.in_reply_to")?.optString("event_id") ?: ""

    fun preview(): String = when {
        redacted -> tr("Message deleted")
        content.has("org.matrix.msc3381.poll.start") -> "📊 " + (content.optJSONObject("org.matrix.msc3381.poll.start")
            ?.optJSONObject("question")?.optString("org.matrix.msc1767.text").orEmpty().ifEmpty { tr("Poll") })
        content.optString("type") == "m.sticker" -> "💟 " + tr("Sticker")
        msgType == "m.image" -> "📷 " + tr("Photo")
        msgType == "m.video" -> "🎥 " + tr("Video")
        msgType == "m.audio" -> if (content.has("org.matrix.msc3245.voice")) "🎤 " + tr("Voice message") else "🎵 " + tr("Audio")
        msgType == "m.file" -> "📎 $body"
        msgType == "m.location" -> "📍 " + tr("Location")
        systemNotice != null -> noticeSentence(systemNotice!!, mine, senderName)
        // A line the engine writes in English (a Signal timer change, a message not shown yet,
        // "Contact: Ana"): in the app's language, as in the chat.
        saidText != null -> saidText!!
        else -> body
    }
}

data class StatusItem(val id: String, val ts: Long, val content: JSONObject, val seen: Boolean) {
    val msgType: String get() = content.optString("msgtype")
    val body: String get() = content.optString("body")
    val mediaUrl: String get() = content.optString("url")
}

data class StatusGroup(
    val roomId: String,
    val sender: String,
    val senderName: String,
    val avatar: String,
    val network: String,
    val allSeen: Boolean,
    val latestTs: Long,
    val items: List<StatusItem>,
    val closeFriends: Boolean = false, // Instagram: close friends' stories (green ring)
    /** Instagram: watched here in ghost mode; the account still sees them unwatched. */
    val seenHereOnly: Boolean = false,
    /** Snapchat and Instagram: the account the stories were read with ("" for the first
     *  one); its own "seen" is kept and told with it. */
    val account: String = "",
)

/** One account on a network. [isDefault]: the one used when no account is chosen (new chats,
 *  stories, notes, profiles…), set on the Accounts screen. */
/** An account. [web]: an Instagram account still on instagram.com's web client (invited to log in
 *  again as the app); [reconnect]: one whose web session was ended for that, signed out, chats kept. */
data class Login(
    val id: String, val name: String, val state: String, val isDefault: Boolean = false, val warning: String = "", val phoneSeen: Long = 0L,
    val web: Boolean = false, val reconnect: Boolean = false,
)
data class Flow(val id: String, val name: String, val description: String, val kind: String, val recommended: Boolean)
data class NetworkInfo(val id: String, val name: String, val note: String, val setupError: String, val logins: List<Login>, val flows: List<Flow>, val paused: Boolean = false)

object Networks {
    /** The networks we test and support first; the others are behind Accounts → Experimental networks. */
    val core = setOf("whatsapp", "instagram", "messenger", "telegram", "signal", "discord", "snapchat", "tiktok", "sms", "rcs")

    private val names = mapOf(
        "whatsapp" to "WhatsApp", "messenger" to "Messenger", "instagram" to "Instagram",
        "gmessages" to "Google Messages", "telegram" to "Telegram", "slack" to "Slack",
        "twitter" to "X", "linkedin" to "LinkedIn", "discord" to "Discord", "snapchat" to "Snapchat", "tiktok" to "TikTok", "bluesky" to "Bluesky",
        "googlechat" to "Google Chat", "signal" to "Signal", "line" to "LINE", "teams" to "Teams",
        "gvoice" to "Google Voice", "groupme" to "GroupMe", "tumblr" to "Tumblr", "zulip" to "Zulip", "irc" to "IRC",
        "kakaotalk" to "KakaoTalk", "mattermost" to "Mattermost", "tinder" to "Tinder", "sms" to "SMS", "rcs" to "RCS",
    )
    private val colors = mapOf(
        "whatsapp" to Color(0xFF25D366), "messenger" to Color(0xFF0084FF), "instagram" to Color(0xFFE1306C),
        "gmessages" to Color(0xFF1A73E8), "telegram" to Color(0xFF2AABEE), "slack" to Color(0xFF611F69),
        "twitter" to Color(0xFF6E767D), "linkedin" to Color(0xFF0A66C2), "discord" to Color(0xFF5865F2), "snapchat" to Color(0xFFF7D300), "tiktok" to Color(0xFFFE2C55),
        "bluesky" to Color(0xFF1185FE), "googlechat" to Color(0xFF00AC47), "signal" to Color(0xFF3A76F0),
        "line" to Color(0xFF06C755), "teams" to Color(0xFF5B5FC7), "gvoice" to Color(0xFF34A853),
        "groupme" to Color(0xFF00AFF0), "tumblr" to Color(0xFF36465D), "zulip" to Color(0xFF6492FE), "irc" to Color(0xFF8A8A8A),
        "kakaotalk" to Color(0xFFFEE500), "mattermost" to Color(0xFF1E325C), "tinder" to Color(0xFFFE3C72),
        "sms" to Color(0xFF34B95A), "rcs" to Color(0xFF1A73E8),
    )

    fun name(id: String) = names[id] ?: id
    fun color(id: String) = colors[id] ?: Color.Gray
}

private fun JSONArray?.objects(): List<JSONObject> =
    if (this == null) emptyList() else (0 until length()).map { getJSONObject(it) }

/** Thin coroutine wrapper over the Go engine; every call runs off the main thread. */
class Repo private constructor(
    private val core: EngineApi,
    /** The repo this one is a view of ([asIgAccount]): its caches are shared. */
    private val root: Repo?,
    fixedIgAccount: String,
) {
    constructor(core: EngineApi) : this(core, null, "")

    /** The Rust engine runs (the Go one lacks the newer Instagram calls). */
    val rustEngine: Boolean get() = core is app.omnichat.engine.RustEngine
    /** Network of each chat seen in a list, so a chat opens straight in its network's look. */
    private val networkOf: java.util.concurrent.ConcurrentHashMap<String, String> = root?.networkOf ?: java.util.concurrent.ConcurrentHashMap()

    /**
     * The Instagram account whose stories, notes, requests and profiles are shown (several
     * Instagram accounts: the one picked in the Instagram view; "" for the first one). In a
     * view made by [asIgAccount], that account, for good.
     */
    @Volatile var igAccount: String = fixedIgAccount
    /** The Snapchat account whose friends' stories are shown (the one picked in the Snapchat
     *  view; "" for the first one). */
    var snapAccount: String
        get() = root?.snapAccount ?: ownSnapAccount
        set(v) { if (root != null) root.snapAccount = v else ownSnapAccount = v }
    @Volatile private var ownSnapAccount = ""

    /** The views by Instagram account, made once (on the root repo only). */
    private val igViews = java.util.concurrent.ConcurrentHashMap<String, Repo>()

    /**
     * This repo acting as Instagram account [login]: profiles, posts, comments, follows and
     * stories opened from that account's chat or story act as that account, whatever account
     * the Instagram view shows. "" (account unknown) keeps this one.
     */
    fun asIgAccount(login: String): Repo {
        if (login.isEmpty() || (root != null && login == igAccount)) return this
        val base = root ?: this
        return base.igViews.getOrPut(login) { Repo(core, base, login) }
    }

    fun knownNetwork(roomId: String): String? = networkOf[roomId]

    suspend fun roomNetwork(roomId: String): String =
        networkOf[roomId] ?: runCatching { roomInfo(roomId).network }.getOrDefault("").also { if (it.isNotEmpty()) networkOf[roomId] = it }

    suspend fun rooms(network: String = "", archived: Boolean = false): List<Room> = withContext(Dispatchers.IO) {
        val limit = if (network == "discord") 2000L else 500L
        JSONArray(core.listRooms(network, limit, archived)).objects().also { list ->
            list.forEach { networkOf[it.getString("id")] = it.getString("network") }
        }.map(::roomOf)
    }

    /** The private space's chats (only while it is open: the engine refuses otherwise). */
    suspend fun privateRooms(): List<Room> = withContext(Dispatchers.IO) {
        JSONArray((core as app.omnichat.engine.RustEngine).engine.privateRooms()).objects().map(::roomOf)
    }

    /** One chat, read on its own (not by listing them all). */
    suspend fun room(id: String): Room? = withContext(Dispatchers.IO) {
        JSONObject(core.getRoom(id)).takeIf { it.has("id") }?.also { networkOf[id] = it.getString("network") }?.let(::roomOf)
    }

    private fun roomOf(it: JSONObject): Room =
            Room(
                it.getString("id"), it.getString("network"), it.optString("name"), it.optString("avatar"),
                it.optBoolean("is_dm"), it.optLong("last_ts"), it.optInt("unread"), it.optBoolean("marked_unread"),
                it.optBoolean("muted"), it.optString("preview"), it.optString("preview_from"), it.optBoolean("preview_mine"),
                it.optBoolean("pinned"), it.optBoolean("archived"),
                it.optString("community"), it.optString("community_id"), it.optString("community_avatar"),
                it.optBoolean("online"), it.optBoolean("request"), it.optString("login_id"),
                it.optString("server"), it.optInt("mention_unread"),
                it.optString("channel"), it.optInt("channel_type"), it.optInt("channel_pos"),
                it.optString("category"), it.optInt("category_pos", -1), it.optBoolean("has_new"),
                it.optString("preview_status"), it.optString("first_unread"),
                it.optBoolean("preview_read"),
                it.optJSONArray("tags").let { a -> if (a == null) emptyList() else (0 until a.length()).map { idx -> a.optString(idx) }.filter { t -> t.isNotEmpty() } },
                it.optBoolean("is_community"),
                snapsNew = it.optInt("snaps_new"),
                lastIsSnap = it.optBoolean("last_is_snap"),
                hasChat = it.optBoolean("has_chat", true),
                lastChatTs = it.optLong("last_chat_ts", -1),
                snapAudio = it.optBoolean("snap_audio"),
                snapsPhone = it.optInt("snaps_phone"),
                chatsNew = it.optInt("chats_new"),
                readHereOnly = it.optBoolean("read_here_only"),
                ghost = it.optBoolean("ghost"),
                historyStart = it.optBoolean("history_start"),
                privateAccount = it.optBoolean("private_account"),
                communityRole = it.optString("community_role"),
                serverPos = it.optInt("server_pos", -1),
                previewNotice = it.optJSONObject("preview_notice")?.toString().orEmpty(),
                previewI18n = it.optJSONObject("preview_i18n")?.toString().orEmpty(),
            )

    suspend fun setPinned(roomId: String, pinned: Boolean) = withContext(Dispatchers.IO) { core.setPinned(roomId, pinned) }
    suspend fun setArchived(roomId: String, archived: Boolean) = withContext(Dispatchers.IO) { core.setArchived(roomId, archived) }
    suspend fun setTelegramApp(apiId: String, apiHash: String) = withContext(Dispatchers.IO) { core.setTelegramApp(apiId, apiHash) }

    suspend fun search(query: String, network: String = "", loginId: String = "", links: Boolean = false): List<SearchHit> = withContext(Dispatchers.IO) {
        JSONArray(core.searchInbox(query, 60, network, loginId, links)).objects().map(SearchHit::parse).filterNot { Shield.mustUnlock(OmniApp.instance, it.roomId) }
    }

    /** Messages holding the words of [query] (in one chat when [roomId] is set), newest first, older than [beforeTs]. */
    suspend fun searchMessages(query: String, roomId: String = "", beforeTs: Long = 0, limit: Long = 60): List<SearchHit> = withContext(Dispatchers.IO) {
        JSONArray(core.searchMessages(query, roomId, beforeTs, limit)).objects().map(SearchHit::parse).filterNot { Shield.mustUnlock(OmniApp.instance, it.roomId) }
    }

    suspend fun setTranscript(eventId: String, text: String, language: String = "") = withContext(Dispatchers.IO) { runCatching { core.setTranscript(eventId, text, language) } }
    fun transcript(eventId: String): String = runCatching { core.transcript(eventId) }.getOrDefault("")

    suspend fun timeline(roomId: String, beforeTs: Long, limit: Long = 50): List<Message> = withContext(Dispatchers.IO) {
        JSONArray(core.timeline(roomId, beforeTs, limit)).objects().map { o ->
            val kept = if (o.optBoolean("redacted")) o.optJSONObject("kept") else null
            Message(
                o.getString("id"), o.getString("sender"), o.optString("sender_name"), o.optBoolean("mine"),
                o.optLong("ts"), kept ?: o.optJSONObject("content") ?: JSONObject(), o.optBoolean("edited"),
                o.optBoolean("redacted") && kept == null, o.optString("status"), o.optString("status_msg"),
                o.optJSONArray("reactions").objects().map { r ->
                    Reaction(
                        r.getString("key"), r.optInt("count"), r.optBoolean("mine"), r.optString("my_event"),
                        r.optJSONArray("events").let { a -> if (a == null) emptyList() else (0 until a.length()).map { a.getString(it) } },
                        r.optJSONArray("senders").let { a -> if (a == null) emptyList() else (0 until a.length()).map { a.getString(it) } },
                    )
                },
                o.optBoolean("read"),
                o.optBoolean("starred"),
                deleted = kept != null,
            )
        }
    }

    suspend fun statuses(): List<StatusGroup> = withContext(Dispatchers.IO) {
        JSONArray(core.statuses()).objects().map { g ->
            StatusGroup(
                g.getString("room_id"), g.getString("sender"), g.optString("sender_name"), g.optString("avatar"),
                g.optString("network"), g.optBoolean("all_seen"), g.optLong("latest_ts"),
                g.optJSONArray("items").objects().map {
                    StatusItem(it.getString("id"), it.optLong("ts"), it.optJSONObject("content") ?: JSONObject(), it.optBoolean("seen"))
                },
            )
        }
    }

    suspend fun markStatusSeen(roomId: String, eventId: String, tellSender: Boolean) =
        withContext(Dispatchers.IO) { core.markStatusSeen(roomId, eventId, tellSender) }

    /** The chat with someone, on account [loginId] when given (else the network's default). */
    suspend fun directRoom(network: String, userId: String, loginId: String = ""): String =
        withContext(Dispatchers.IO) { if (loginId.isEmpty()) core.directRoom(network, userId) else core.startChatAs(network, loginId, userId) }

    suspend fun networks(): List<NetworkInfo> = withContext(Dispatchers.IO) { networksOf(JSONArray(core.networks())) }

    suspend fun privateNetworks(): List<NetworkInfo> = withContext(Dispatchers.IO) {
        val engine = (core as app.omnichat.engine.RustEngine).engine
        networksOf(JSONObject(engine.privateSettings()).getJSONArray("networks"))
    }

    private fun networksOf(list: JSONArray): List<NetworkInfo> {
        // Networks turned off in this build (Snapchat until it is stable, SMS in the published APK) are not offered, and
        // their chats don't show (the inbox lists the networks given here).
        return list.objects().filter { (BuildConfig.SNAPCHAT || it.getString("id") != "snapchat") && (BuildConfig.SMS || it.getString("id") != "sms") }.map { n ->
            NetworkInfo(
                n.getString("id"), n.getString("name"), n.optString("note"), n.optString("setup_error"),
                n.optJSONArray("logins").objects().map { Login(it.getString("id"), it.optString("name"), it.optString("state"), it.optBoolean("default"), it.optString("warning"), it.optLong("phone_seen"), it.optBoolean("web"), it.optBoolean("reconnect")) },
                n.optJSONArray("flows").objects().map {
                    Flow(it.getString("id"), it.optString("name"), it.optString("description"), it.optString("kind"), it.optBoolean("recommended"))
                },
                n.optBoolean("paused"),
            )
        }
    }

    suspend fun sendText(roomId: String, text: String, replyTo: String = "") =
        withContext(Dispatchers.IO) { core.sendText(roomId, Shield.clean(text), replyTo) }

    suspend fun sendFile(roomId: String, path: String) = withContext(Dispatchers.IO) { core.sendFile(roomId, Shield.cleanFile(OmniApp.instance, path), "") }

    /**
     * A message sent by a paid feature ([feature]: "broadcast" for group messages, "away" for the
     * away message): the engine checks the plan before sending, not only the app.
     */
    suspend fun sendPaidText(feature: String, roomId: String, text: String) =
        withContext(Dispatchers.IO) { (core as app.omnichat.engine.RustEngine).engine.sendPaidText(feature, roomId, Shield.clean(text)) }

    suspend fun sendPaidFile(feature: String, roomId: String, path: String) =
        withContext(Dispatchers.IO) { (core as app.omnichat.engine.RustEngine).engine.sendPaidFile(feature, roomId, Shield.cleanFile(OmniApp.instance, path)) }
    /** Sends text whose "@Name" parts mention people ([user ID to name] from the chat's members). */
    suspend fun sendTextMentions(roomId: String, text: String, replyTo: String, mentions: Map<String, String>) =
        withContext(Dispatchers.IO) {
            val arr = JSONArray()
            mentions.forEach { (user, name) -> arr.put(JSONObject().put("user_id", user).put("name", name)) }
            core.sendTextMentions(roomId, Shield.clean(text), replyTo, arr.toString())
        }

    /** The network's own theme of a chat, as JSON (null when it has none). */
    suspend fun chatTheme(roomId: String): String? = withContext(Dispatchers.IO) { runCatching { core.chatTheme(roomId) }.getOrNull()?.takeIf { it.isNotEmpty() } }
    /** The latest stickers seen or sent, in any chat (their addresses). */
    suspend fun recentStickers(): List<String> = withContext(Dispatchers.IO) {
        val a = org.json.JSONArray(core.recentStickers(120))
        (0 until a.length()).map { a.getJSONObject(it).optString("url") }.filter { it.isNotEmpty() }
    }
    /** Sends a sticker (WebP preferred). */
    suspend fun sendSticker(roomId: String, path: String) = withContext(Dispatchers.IO) { core.sendSticker(roomId, path) }

    // --- Sticker packs (engine_stickers.rs) ---
    data class StickerPack(val id: String, val title: String, val network: String, val mine: Boolean, val stickers: List<String>)
    suspend fun stickerPacks(): List<StickerPack> = withContext(Dispatchers.IO) {
        val a = org.json.JSONArray(core.stickerPacks())
        (0 until a.length()).map { i ->
            val o = a.getJSONObject(i)
            val s = o.optJSONArray("stickers") ?: org.json.JSONArray()
            StickerPack(o.optString("id"), o.optString("title"), o.optString("network"), o.optBoolean("mine"), (0 until s.length()).map { s.getJSONObject(it).optString("url") })
        }
    }
    /** Keeps the whole pack of a Telegram sticker or of a sticker pack sent on WhatsApp. */
    suspend fun importStickerPack(roomId: String, eventId: String): String = withContext(Dispatchers.IO) { core.importStickerPack(roomId, eventId) }
    suspend fun addMySticker(path: String, emoji: String = ""): String = withContext(Dispatchers.IO) { core.addMySticker(path, emoji) }
    /** Removes a whole pack (`url` empty) or one of its stickers. */
    suspend fun removeSticker(packId: String, url: String = "") = withContext(Dispatchers.IO) { core.removeSticker(packId, url) }
    // --- end of sticker packs ---

    /** Sends a GIF (.gif or .mp4); WhatsApp and Instagram get an MP4 made from a .gif (Instagram's
     *  app login takes no .gif upload, only MP4 videos). */
    suspend fun sendGif(roomId: String, network: String, path: String) = withContext(Dispatchers.IO) {
        val f = java.io.File(path)
        if (f.extension.equals("gif", true) && (network == "whatsapp" || network == "instagram")) {
            val r = GifToMp4.convert(f, java.io.File(f.parentFile, f.nameWithoutExtension + ".mp4"))
            core.sendGIF(roomId, r.file.absolutePath, r.durationMs.toLong())
        } else {
            core.sendGIF(roomId, path, 0)
        }
    }

    suspend fun profilePhoto(roomId: String, userId: String): String =
        withContext(Dispatchers.IO) { core.profilePhoto(roomId, userId) }

    /** The user's own profile on a network (JSON: name, about, username, phone, avatar, avatar_file, can_edit). */
    suspend fun myProfile(network: String, loginId: String = ""): JSONObject =
        withContext(Dispatchers.IO) { JSONObject(core.myProfile(network, loginId)) }
    suspend fun setMyName(network: String, name: String, loginId: String = "") = withContext(Dispatchers.IO) { core.setMyName(network, loginId, name) }
    suspend fun setMyAbout(network: String, about: String, loginId: String = "") = withContext(Dispatchers.IO) { core.setMyAbout(network, loginId, about) }
    /** Empty path removes the photo. */
    suspend fun setMyAvatar(network: String, path: String, loginId: String = "") = withContext(Dispatchers.IO) { core.setMyAvatar(network, loginId, path) }

    /** Posts a WhatsApp status: text on a colour (path empty) or a photo/MP4 with a caption. */
    suspend fun postWhatsAppStatus(text: String, bgArgb: Long = 0, path: String = "", loginId: String = "") =
        withContext(Dispatchers.IO) { core.postWhatsAppStatus(loginId, Shield.clean(text), bgArgb, if (path.isEmpty()) path else Shield.cleanFile(OmniApp.instance, path)) }

    /** Posts a photo to the user's Instagram story; returns its media ID. */
    suspend fun instagramPostStory(path: String, loginId: String = "") =
        withContext(Dispatchers.IO) { core.instagramPostStory(loginId, path) }

    // ---- One story to several accounts ----

    /** The accounts a story can be posted with (each network's default one first). */
    suspend fun storyTargets(): List<StoryTarget> = withContext(Dispatchers.IO) { JSONArray(core.storyTargets()).objects().map(StoryTarget::parse) }
    /** A photo or video of the phone, without its place, device and date, before it is posted. */
    suspend fun storyFile(path: String): String = Shield.cleanFile(OmniApp.instance, path)
    /** Posts one story ([story]: see the engine's `post_story`) with one account; returns its ID. */
    suspend fun postStory(target: StoryTarget, story: JSONObject): String = withContext(Dispatchers.IO) {
        val s = JSONObject(story.toString()).put("text", Shield.clean(story.optString("text")))
        core.postStory(target.network, target.loginId, s.toString()).also { Analytics.feature("story_post_${target.network}") }
    }
    suspend fun igMusicSearch(loginId: String, query: String): List<StoryTrack> =
        withContext(Dispatchers.IO) { JSONArray(core.instagramMusicSearch(loginId, query)).objects().map(StoryTrack::parse) }
    /** Instagram's lists of songs: [list] "for_you", "trending" or "saved". */
    suspend fun igMusicSuggestions(loginId: String, list: String): List<StoryTrack> =
        withContext(Dispatchers.IO) { JSONArray(core.instagramMusicSuggestions(loginId, list)).objects().map(StoryTrack::parse) }
    suspend fun igMentionSearch(loginId: String, query: String): List<StoryPerson> =
        withContext(Dispatchers.IO) { JSONArray(core.instagramMentionSearch(loginId, query)).objects().map(StoryPerson::parse) }

    // ---- Ghost mode (premium): read and watch without the other side knowing ----

    data class Ghost(val read: Boolean, val typing: Boolean, val online: Boolean, val stories: Boolean, val viewOnce: Boolean = false) {
        val any get() = read || typing || online || stories || viewOnce
    }

    suspend fun ghost(): Ghost = withContext(Dispatchers.IO) {
        val o = JSONObject(core.ghost())
        Ghost(o.optBoolean("read"), o.optBoolean("typing"), o.optBoolean("online"), o.optBoolean("stories"), o.optBoolean("view_once"))
    }

    suspend fun setGhost(g: Ghost) = withContext(Dispatchers.IO) {
        core.setGhost(
            JSONObject().put("read", g.read).put("typing", g.typing).put("online", g.online).put("stories", g.stories)
                .put("view_once", g.viewOnce).toString(),
        )
        // The Quick Settings tile shows it at once.
        Tiles.refresh(OmniApp.instance)
    }

    /** The one switch: everything on (a ghost) or everything off. */
    suspend fun setGhostAll(on: Boolean) = setGhost(Ghost(on, on, on, on, on))
    /** Link previews made for what the user sends (privacy): on, or off for every network. */
    suspend fun linkPreviews(): Boolean = withContext(Dispatchers.IO) { (core as app.omnichat.engine.RustEngine).engine.linkPreviews() }
    suspend fun setLinkPreviews(on: Boolean) = withContext(Dispatchers.IO) { (core as app.omnichat.engine.RustEngine).engine.setLinkPreviews(on) }

    /** Opens delivered view once media: the file and the openings left, or null once used up. */
    /** The file and how many openings remain; throws with the engine's reason ("already opened"…). */
    suspend fun viewOnceOpen(roomId: String, eventId: String): Pair<String, Int> = withContext(Dispatchers.IO) {
        JSONObject(core.viewOnceOpen(roomId, eventId)).let { it.getString("path") to it.optInt("remaining") }
            // Fetched ahead as it arrived: watched now, so no longer removed as read for nothing.
            .also { app.omnichat.ui.Preloader.usedPath(it.first) }
    }

    /** Called when the media is closed: after its last opening the file is deleted. */
    suspend fun viewOnceClosed(roomId: String, eventId: String) = withContext(Dispatchers.IO) { runCatching { core.viewOnceClosed(roomId, eventId) } }

    // ---- Scheduled messages ----

    data class ScheduledMessage(
        val id: Long, val roomId: String, val kind: String, val body: String, val path: String,
        val sendAt: Long, val state: String, val error: String,
    )

    suspend fun scheduleMessage(roomId: String, text: String, sendAt: Long, path: String = "", replyTo: String = ""): Long =
        withContext(Dispatchers.IO) { core.scheduleMessage(roomId, Shield.clean(text), if (path.isEmpty()) path else Shield.keptClean(OmniApp.instance, path), replyTo, sendAt) }

    suspend fun scheduled(roomId: String = ""): List<ScheduledMessage> = withContext(Dispatchers.IO) {
        JSONArray(core.scheduled(roomId)).objects().map {
            ScheduledMessage(
                it.getLong("id"), it.getString("room_id"), it.optString("kind"), it.optString("body"), it.optString("path"),
                it.optLong("send_at"), it.optString("state"), it.optString("error"),
            )
        }
    }

    suspend fun editScheduled(id: Long, text: String, sendAt: Long = 0) = withContext(Dispatchers.IO) { core.editScheduled(id, text, sendAt) }
    suspend fun cancelScheduled(id: Long) = withContext(Dispatchers.IO) { core.cancelScheduled(id) }

    // ---- Local: starred, delete for me, drafts, export ----

    suspend fun setStarred(roomId: String, eventId: String, on: Boolean) = withContext(Dispatchers.IO) { core.setStarred(roomId, eventId, on) }
    /** Starred messages of a chat, or of all chats (each with "room_id" and "room_name"). */
    suspend fun starred(roomId: String = ""): List<JSONObject> = withContext(Dispatchers.IO) { JSONArray(core.starred(roomId)).objects().filterNot { Shield.mustUnlock(OmniApp.instance, it.optString("room_id")) } }
    /** "Delete for me": hides the message in this app only. */
    suspend fun hideMessage(roomId: String, eventId: String) = withContext(Dispatchers.IO) { core.hideMessage(roomId, eventId) }
    suspend fun setDraft(roomId: String, text: String) = withContext(Dispatchers.IO) { core.setDraft(roomId, text) }
    suspend fun draft(roomId: String): String = withContext(Dispatchers.IO) { core.draft(roomId) }
    /** Writes the chat as a .txt (WhatsApp export format) and returns the file. */
    suspend fun exportChat(roomId: String): java.io.File = withContext(Dispatchers.IO) { java.io.File(core.exportChat(roomId)) }

    data class ExportResult(val file: java.io.File, val mime: String, val messageCount: Int, val voiceCount: Int)

    /** Loads messages of a room chronologically for export / custom message range picker. */
    suspend fun loadMessagesForExport(
        roomId: String,
        sinceTs: Long = 0L,
        maxMessages: Int = 20_000,
    ): List<Message> = withContext(Dispatchers.IO) {
        val seen = LinkedHashMap<String, Message>()
        var beforeTs = Long.MAX_VALUE
        val pageSize = 500L
        while (seen.size < maxMessages) {
            val page = timeline(roomId, beforeTs, pageSize)
            if (page.isEmpty()) break
            var minTs = Long.MAX_VALUE
            var added = 0
            for (m in page) {
                if (m.ts < minTs) minTs = m.ts
                if (sinceTs > 0L && m.ts < sinceTs) continue
                if (seen.put(m.id, m) == null) added++
            }
            if (page.size < pageSize || minTs >= beforeTs) break
            if (sinceTs > 0L && minTs < sinceTs) break
            if (added == 0 && sinceTs == 0L) break
            beforeTs = minTs
        }
        seen.values.sortedBy { it.ts }
    }

    /**
     * Exports a chat over a chosen period or custom message-to-message range.
     * When [includeVoices] is true and voice notes exist in the range, downloads/decrypts them
     * and packages them alongside the transcript in a `.zip` archive.
     */
    suspend fun exportChatRange(
        context: Context,
        roomId: String,
        roomName: String,
        sinceTs: Long = 0L,
        fromEventId: String? = null,
        toEventId: String? = null,
        includeVoices: Boolean = false,
        onProgress: (Int, Int) -> Unit = { _, _ -> },
    ): ExportResult = withContext(Dispatchers.IO) {
        val all = loadMessagesForExport(
            roomId = roomId,
            sinceTs = if (fromEventId != null || toEventId != null) 0L else sinceTs,
        )
        val filtered = if (fromEventId != null || toEventId != null) {
            val i1 = fromEventId?.let { id -> all.indexOfFirst { it.id == id } }?.takeIf { it >= 0 } ?: 0
            val i2 = toEventId?.let { id -> all.indexOfFirst { it.id == id } }?.takeIf { it >= 0 } ?: (all.lastIndex)
            if (all.isEmpty()) emptyList() else all.subList(minOf(i1, i2), maxOf(i1, i2) + 1)
        } else {
            all
        }
        require(filtered.isNotEmpty()) { tr("No messages in this range.") }

        val fmt = java.text.SimpleDateFormat("dd/MM/yyyy, HH:mm", java.util.Locale.getDefault())
        // A view once voice note is never exported (it is never saved either).
        val voiceMsgs = if (includeVoices) filtered.filter { !it.redacted && it.msgType == "m.audio" && it.mediaUrl.isNotEmpty() && !it.content.has("com.omnichat.view_once") } else emptyList()
        val voiceFiles = LinkedHashMap<String, Pair<String, java.io.File>>()
        if (voiceMsgs.isNotEmpty()) {
            var done = 0
            onProgress(0, voiceMsgs.size)
            for (m in voiceMsgs) {
                val p = runCatching { core.mediaPath(m.mediaUrl) }.getOrNull().orEmpty()
                if (p.isNotEmpty()) {
                    val f = java.io.File(p)
                    if (f.isFile && f.length() > 0) {
                        val mime = m.content.optJSONObject("info")?.optString("mimetype").orEmpty().lowercase()
                        val ext = when {
                            "ogg" in mime || "opus" in mime -> "ogg"
                            "mp4" in mime || "m4a" in mime || "aac" in mime -> "m4a"
                            "mpeg" in mime || "mp3" in mime -> "mp3"
                            "wav" in mime -> "wav"
                            f.extension.isNotEmpty() -> f.extension.lowercase()
                            else -> "m4a"
                        }
                        val idx = voiceFiles.size + 1
                        val entryName = "voice_%03d.%s".format(java.util.Locale.US, idx, ext)
                        voiceFiles[m.id] = entryName to f
                    }
                }
                done++
                onProgress(done, voiceMsgs.size)
            }
        }

        val sb = StringBuilder()
        for (m in filtered) {
            // The engine names every sender ("Someone" when nothing names them: names.rs).
            val who = if (m.mine) tr("You") else m.senderName
            val line = when {
                m.redacted -> tr("This message was deleted")
                m.msgType == "m.audio" -> {
                    val attached = voiceFiles[m.id]?.first
                    if (attached != null) "<voice attached: $attached>" else "<audio omitted>"
                }
                m.msgType == "m.image" -> if (m.content.optString("type") == "m.sticker") "<sticker omitted>" else "<photo omitted>"
                m.msgType == "m.video" -> "<video omitted>"
                m.msgType == "m.file" -> "<file omitted: ${m.content.optString("filename").ifEmpty { m.body }}>"
                else -> m.body
            }
            sb.append(fmt.format(java.util.Date(m.ts))).append(" - ").append(who).append(": ").append(line).append('\n')
        }

        val dir = java.io.File(context.filesDir, "core-rs/exports").apply { mkdirs() }
        val safe = roomName.map { if (it.isLetterOrDigit() || it == ' ' || it == '-') it else '_' }.joinToString("").trim().ifEmpty { "chat" }
        val txtName = "Chat with $safe.txt"
        if (voiceFiles.isEmpty()) {
            val outFile = java.io.File(dir, txtName)
            outFile.writeText(sb.toString(), Charsets.UTF_8)
            ExportResult(outFile, "text/plain", filtered.size, 0)
        } else {
            val zipFile = java.io.File(dir, "Chat with $safe.zip")
            java.util.zip.ZipOutputStream(java.io.BufferedOutputStream(java.io.FileOutputStream(zipFile))).use { zos ->
                zos.putNextEntry(java.util.zip.ZipEntry(txtName))
                zos.write(sb.toString().toByteArray(Charsets.UTF_8))
                zos.closeEntry()
                val buf = ByteArray(16 * 1024)
                for ((entryName, src) in voiceFiles.values) {
                    zos.putNextEntry(java.util.zip.ZipEntry(entryName))
                    java.io.FileInputStream(src).use { fis ->
                        while (true) {
                            val n = fis.read(buf)
                            if (n <= 0) break
                            zos.write(buf, 0, n)
                        }
                    }
                    zos.closeEntry()
                }
            }
            ExportResult(zipFile, "application/zip", filtered.size, voiceFiles.size)
        }
    }

    // ---- Saving ----

    /**
     * Saves a message's photo, video, voice note or file to the phone (Pictures/Omnichat…).
     * View once media is refused: the sender chose that it can only be seen once.
     */
    suspend fun saveMessageMedia(context: Context, msg: Message): android.net.Uri = withContext(Dispatchers.IO) {
        require(!msg.content.has("com.omnichat.view_once")) { "View once media can't be saved" }
        val path = core.mediaPath(msg.mediaUrl).ifEmpty { error("The file is not available") }
        val info = msg.content.optJSONObject("info")
        val name = msg.content.optString("filename").ifEmpty { msg.content.optString("body") }
        GallerySaver.save(context, java.io.File(path), info?.optString("mimetype").orEmpty(), name)
    }

    /** Downloads a story (Instagram item URL, or a WhatsApp status's mxc:// URI) to the phone. */
    suspend fun saveStory(context: Context, mediaUrl: String, isVideo: Boolean): android.net.Uri = withContext(Dispatchers.IO) {
        val path = core.mediaPath(mediaUrl).ifEmpty { error("The story is not available") }
        GallerySaver.save(context, java.io.File(path), if (isVideo) "video/mp4" else "image/jpeg", "story-${System.currentTimeMillis()}")
    }

    /** Saves a post's photos and videos (their best versions) to the phone's gallery, one after
     *  the other, as the story save does; the number saved. */
    suspend fun saveIgMedia(context: Context, items: List<IgMedia>, name: String): Int = withContext(Dispatchers.IO) {
        var saved = 0
        for ((i, m) in items.withIndex()) {
            val video = m.video.isNotEmpty()
            val url = if (video) m.video else m.image.ifEmpty { m.thumb }
            if (url.isEmpty()) continue
            val path = core.mediaPath(url).ifEmpty { error("This post is unavailable") }
            val suffix = if (items.size > 1) "-${i + 1}" else ""
            GallerySaver.save(context, java.io.File(path), if (video) "video/mp4" else "image/jpeg", "$name$suffix")
            saved++
        }
        saved
    }

    /** A chat's "media", "files", "audio" or "links", newest first. */
    suspend fun roomMedia(roomId: String, kind: String, beforeTs: Long = 0, limit: Long = 100): List<JSONObject> =
        withContext(Dispatchers.IO) { JSONArray(core.roomMedia(roomId, kind, beforeTs, limit)).objects() }

    /** Shares a place. */
    suspend fun sendLocation(roomId: String, lat: Double, lon: Double, name: String = "") =
        withContext(Dispatchers.IO) { core.sendLocation(roomId, lat, lon, name) }
    /** Shares a live location for `minutes` (Telegram): its event ID, then moved and stopped. */
    suspend fun sendLiveLocation(roomId: String, lat: Double, lon: Double, minutes: Int): String =
        withContext(Dispatchers.IO) { (core as app.omnichat.engine.RustEngine).engine.sendLiveLocation(roomId, lat, lon, minutes.toUInt()) }
    suspend fun moveLiveLocation(roomId: String, eventId: String, lat: Double, lon: Double) =
        withContext(Dispatchers.IO) { (core as app.omnichat.engine.RustEngine).engine.moveLiveLocation(roomId, eventId, lat, lon) }
    suspend fun stopLiveLocation(roomId: String, eventId: String) =
        withContext(Dispatchers.IO) { (core as app.omnichat.engine.RustEngine).engine.stopLiveLocation(roomId, eventId) }

    // ---- WhatsApp cards (contacts, group invites) ----
    /** Sends a contact card: its name and phone numbers (WhatsApp). */
    suspend fun sendContact(roomId: String, name: String, phones: List<String>) =
        withContext(Dispatchers.IO) { core.sendContact(roomId, name, JSONArray(phones).toString()) }
    /** Joins the group of an invite card: {"room_id", "pending"} (an admin has to approve). */
    suspend fun waJoinInvite(roomId: String, eventId: String): JSONObject =
        withContext(Dispatchers.IO) { JSONObject(core.waJoinInvite(roomId, eventId)) }
    /** Joins a group from its invite link, seen in a chat of the account: as waJoinInvite. */
    suspend fun waJoinLink(roomId: String, link: String): JSONObject =
        withContext(Dispatchers.IO) { JSONObject(core.waJoinLink(roomId, link)) }
    /** Creates a WhatsApp event (times in ms, 0 for none). */
    suspend fun waSendEvent(roomId: String, name: String, description: String, startMs: Long, endMs: Long, place: String, call: Boolean): String =
        withContext(Dispatchers.IO) { (core as app.omnichat.engine.RustEngine).engine.whatsappSendEvent(roomId, name, description, startMs, endMs, place, call) }
    /** Answers a WhatsApp event: "going", "not_going" or "maybe". */
    suspend fun waAnswerEvent(roomId: String, eventId: String, answer: String) =
        withContext(Dispatchers.IO) { (core as app.omnichat.engine.RustEngine).engine.whatsappAnswerEvent(roomId, eventId, answer) }
    /** Answers a business message with its answer number `index`. */
    suspend fun waAnswerBusiness(roomId: String, eventId: String, index: Int): String =
        withContext(Dispatchers.IO) { (core as app.omnichat.engine.RustEngine).engine.whatsappAnswerBusiness(roomId, eventId, index.toUInt()) }
    /** Sends a chat an invite card to one of the user's WhatsApp groups. */
    suspend fun waSendGroupInvite(roomId: String, groupRoomId: String): String =
        withContext(Dispatchers.IO) { (core as app.omnichat.engine.RustEngine).engine.whatsappSendGroupInvite(roomId, groupRoomId) }

    /** Sends a photo, video or voice note that opens only once (WhatsApp). */
    suspend fun sendViewOnce(roomId: String, path: String) = withContext(Dispatchers.IO) { core.sendViewOnce(roomId, Shield.cleanFile(OmniApp.instance, path)) }.also { Analytics.feature("send_view_once") }
    /** Sends an ephemeral Snapchat Snap (photo/video; `durationSecs = 0` for no limit, `1..10` for timer). */
    suspend fun sendSnap(roomId: String, path: String, durationSecs: Int = 0): String =
        withContext(Dispatchers.IO) {
            val rs = core as? app.omnichat.engine.RustEngine ?: throw UnsupportedOperationException("Snaps require Rust engine")
            rs.sendSnap(roomId, Shield.cleanFile(OmniApp.instance, path), durationSecs.coerceIn(0, 10).toUInt())
        }.also { Analytics.feature("snap_send") }
    /** Saves or unsaves a Snapchat message or Snap in the chat. */
    suspend fun snapSaveMessage(roomId: String, eventId: String, save: Boolean) =
        withContext(Dispatchers.IO) {
            val rs = core as? app.omnichat.engine.RustEngine ?: return@withContext
            rs.snapSaveMessage(roomId, eventId, save)
        }.also { Analytics.feature(if (save) "snap_save" else "snap_unsave") }
    /** A chat's own settings (each follows the general one, or Yes or No here), and the keeper's progress. */
    suspend fun chatSettings(roomId: String): JSONObject = withContext(Dispatchers.IO) {
        val rs = core as? app.omnichat.engine.RustEngine ?: throw UnsupportedOperationException(tr("Not available in this engine"))
        JSONObject(rs.chatSettings(roomId))
    }
    /** `choice`: "default", "on" or "off". */
    suspend fun setChatSetting(roomId: String, key: String, choice: String) = withContext(Dispatchers.IO) {
        val rs = core as? app.omnichat.engine.RustEngine ?: throw UnsupportedOperationException(tr("Not available in this engine"))
        rs.setChatSetting(roomId, key, choice)
    }
    // ---- Discord: bots' commands and buttons, voice channels, stickers (ui/DiscordExtras.kt) ----
    private fun dcEngine(): app.omnichat.engine.RustEngine =
        core as? app.omnichat.engine.RustEngine ?: throw UnsupportedOperationException(tr("Not available in this engine"))
    suspend fun discordCommands(roomId: String): JSONArray = withContext(Dispatchers.IO) { JSONArray(dcEngine().discordCommands(roomId)) }
    suspend fun discordRunCommand(roomId: String, commandId: String, args: String) = withContext(Dispatchers.IO) { dcEngine().discordRunCommand(roomId, commandId, args) }
    suspend fun discordPress(roomId: String, eventId: String, componentType: Int, customId: String, values: List<String>?) = withContext(Dispatchers.IO) {
        dcEngine().discordPress(roomId, eventId, componentType.toLong(), customId, values?.let { JSONArray(it).toString() }.orEmpty())
    }
    suspend fun discordVoiceChannels(roomId: String): JSONObject = withContext(Dispatchers.IO) { JSONObject(dcEngine().discordVoiceChannels(roomId)) }
    suspend fun discordStickers(roomId: String): JSONArray = withContext(Dispatchers.IO) { JSONArray(dcEngine().discordStickers(roomId)) }
    suspend fun discordSendSticker(roomId: String, stickerId: String) = withContext(Dispatchers.IO) { dcEngine().discordSendSticker(roomId, stickerId) }
    suspend fun discordSelectChoices(roomId: String, componentType: Int, channelTypes: JSONArray?): JSONArray = withContext(Dispatchers.IO) {
        JSONArray(dcEngine().discordSelectChoices(roomId, componentType.toLong(), channelTypes?.toString().orEmpty()))
    }
    suspend fun discordSubmitModal(roomId: String, modalId: String, values: JSONObject) = withContext(Dispatchers.IO) { dcEngine().discordSubmitModal(roomId, modalId, values.toString()) }
    // ---- end Discord ----
    suspend fun react(roomId: String, eventId: String, key: String) = withContext(Dispatchers.IO) { core.react(roomId, eventId, key) }
    suspend fun resend(eventId: String) = withContext(Dispatchers.IO) { core.resend(eventId) }
    suspend fun redact(roomId: String, eventId: String) = withContext(Dispatchers.IO) { core.redact(roomId, eventId) }
    suspend fun edit(roomId: String, eventId: String, text: String) = withContext(Dispatchers.IO) { core.edit(roomId, eventId, Shield.clean(text)) }
    suspend fun markRead(roomId: String) = withContext(Dispatchers.IO) { core.markRead(roomId, "") }
    suspend fun setTyping(roomId: String, typing: Boolean) = withContext(Dispatchers.IO) { core.setTyping(roomId, typing) }
    /** The other person's online status: {"online", "last_seen" (Unix ms)}, or {}. */
    suspend fun presence(roomId: String): String = withContext(Dispatchers.IO) { runCatching { core.presence(roomId) }.getOrDefault("{}") }
    suspend fun setViewing(roomId: String) = withContext(Dispatchers.IO) { core.setViewing(roomId) }
    // --- Chat info and management, contacts, new chats, voice, polls ---

    suspend fun roomInfo(roomId: String): RoomInfo = withContext(Dispatchers.IO) { RoomInfo.parse(JSONObject(core.roomInfo(roomId))) }
    suspend fun capabilities(network: String): Caps = withContext(Dispatchers.IO) { Caps.parse(JSONObject(core.networkCapabilities(network))) }

    suspend fun canSendText(roomId: String, network: String): Boolean {
        if (network.isEmpty()) return false
        if (network != "snapchat") return true
        return roomInfo(roomId).caps.sendText ?: (capabilities(network).sendText == true)
    }
    suspend fun setRoomName(roomId: String, name: String) = withContext(Dispatchers.IO) { core.setRoomName(roomId, name) }
    suspend fun setRoomTopic(roomId: String, topic: String) = withContext(Dispatchers.IO) { core.setRoomTopic(roomId, topic) }
    suspend fun setRoomAvatar(roomId: String, path: String) = withContext(Dispatchers.IO) { core.setRoomAvatar(roomId, path) }
    suspend fun setMembership(roomId: String, userId: String, membership: String) = withContext(Dispatchers.IO) { core.setMembership(roomId, userId, membership) }
    // Instagram: profiles, followers and stories, read-only (viewing a story sends no "seen").
    suspend fun igProfile(username: String): IgProfile = withContext(Dispatchers.IO) { IgProfile.parse(JSONObject(core.instagramProfile(igAccount, username))) }
    /** A page of followers or following: [count] people asked (Instagram gives followers 25 at a
     *  time whatever is asked, following up to 200). */
    suspend fun igFollows(userId: String, kind: String, next: String, query: String, count: Int = 25): Pair<List<IgUser>, String> = withContext(Dispatchers.IO) {
        val o = JSONObject(core.instagramFollows(igAccount, userId, kind, next, query, count))
        o.optJSONArray("users").objects().map { IgUser.parse(it) } to o.optString("next")
    }
    // ---- Instagram following (engine_ig_follow.rs) ----
    /** Follows or unfollows someone (unfollowing also withdraws a request); the state after. */
    suspend fun igFollow(userId: String, follow: Boolean): IgFollowState = withContext(Dispatchers.IO) {
        IgFollowState.parse(JSONObject(core.instagramFollow(igAccount, userId, follow))).also { Analytics.feature(if (follow) "ig_follow" else "ig_unfollow") }
    }
    /** Removes someone from the user's own followers (Instagram's "Remove"). */
    suspend fun igRemoveFollower(userId: String) = withContext(Dispatchers.IO) { core.instagramRemoveFollower(igAccount, userId); Analytics.feature("ig_remove_follower") }
    /** Whether the user follows each of these people, as a list page shows it. */
    suspend fun igFriendships(ids: List<String>): Map<String, IgFollowState> = withContext(Dispatchers.IO) {
        if (ids.isEmpty()) return@withContext emptyMap()
        val o = JSONObject(core.instagramFriendships(igAccount, JSONArray(ids).toString()))
        o.keys().asSequence().associateWith { IgFollowState.parse(o.getJSONObject(it)) }
    }
    /** Unfollows these people in the engine, paced (one every 20 to 40 s, capped per hour and
     *  day, stopped at Instagram's first refusal); people added while it runs join it. */
    suspend fun igUnfollowMany(ids: List<String>): IgUnfollowBatch = withContext(Dispatchers.IO) {
        IgUnfollowBatch.parse(JSONObject(core.instagramUnfollowMany(igAccount, JSONArray(ids).toString()))).also { Analytics.feature("ig_unfollow_many") }
    }
    suspend fun igUnfollowPause(pause: Boolean): IgUnfollowBatch = withContext(Dispatchers.IO) { IgUnfollowBatch.parse(JSONObject(core.instagramUnfollowPause(igAccount, pause))) }
    suspend fun igUnfollowCancel(): IgUnfollowBatch = withContext(Dispatchers.IO) { IgUnfollowBatch.parse(JSONObject(core.instagramUnfollowCancel(igAccount))) }
    suspend fun igUnfollowStatus(): IgUnfollowBatch = withContext(Dispatchers.IO) { IgUnfollowBatch.parse(JSONObject(core.instagramUnfollowStatus(igAccount))) }
    /** Why an account can't be seen: `{verdict, username, …}` (engine_ig_check.rs). */
    suspend fun igAccountCheck(username: String, userId: String = ""): JSONObject = withContext(Dispatchers.IO) {
        JSONObject(core.instagramAccountCheck(igAccount, username, userId)).also { Analytics.feature("ig_account_check") }
    }
    /** This repo's Instagram account as last read: (login, its ID, its username). */
    @Volatile private var igMine: Triple<String, String, String>? = null
    private suspend fun igMe(): Triple<String, String, String> {
        // The account read once: a switch while the profile loads doesn't file A's ID under B.
        val login = igAccount
        igMine?.takeIf { it.first == login }?.let { return it }
        val p = runCatching { myProfile("instagram", login) }.getOrNull()
        val me = Triple(login, p?.optString("login_id").orEmpty(), p?.optString("username").orEmpty())
        if (me.second.isNotEmpty()) igMine = me
        return me
    }
    /** The connected Instagram account's own ID ("" when not connected). */
    suspend fun igMyId(): String = igMe().second
    /** The username of this repo's Instagram account ("" when not known). */
    suspend fun igMyUsername(): String = igMe().third
    /** Pictures of the stories tray as first seen, by account: Instagram signs their links again
     *  at each read, and a new link for the same picture made the row load it again (a blink). */
    private val igTrayPics: java.util.concurrent.ConcurrentHashMap<String, String> = root?.igTrayPics ?: java.util.concurrent.ConcurrentHashMap()
    private fun steadyPic(user: String, pic: String): String {
        val had = igTrayPics[user]
        if (had != null && had.substringBefore('?') == pic.substringBefore('?')) return had
        igTrayPics[user] = pic
        return pic
    }

    /** The tray after stories were watched here, without asking Instagram: what is watched whole
     *  is no longer new. The order stays; only the rings change. */
    fun igSeenHere(tray: List<StatusGroup>): List<StatusGroup> = tray.map { g ->
        if (g.network != "instagram" || g.allSeen) g
        else if (igCachedStories(g.sender)?.let { list -> list.isNotEmpty() && list.all { it.seen } && list.maxOf { it.ts } >= g.latestTs } == true) g.copy(allSeen = true)
        else g
    }

    suspend fun igStories(): List<StatusGroup> = withContext(Dispatchers.IO) {
        val login = igAccount
        JSONArray(core.instagramStories(login)).objects().map {
            StatusGroup("", it.getString("user_id"), it.optString("name").ifEmpty { it.optString("username") }, steadyPic(it.getString("user_id"), it.optString("pic")),
                "instagram", it.optBoolean("seen"), it.optLong("latest_ts"), emptyList(), it.optBoolean("close_friends"),
                seenHereOnly = it.optBoolean("seen_here_only"), account = it.optString("login"))
        }.also { tray -> igTrayRefreshed(login, tray) }
    }

    /** The stories read ahead follow the tray just read: seen elsewhere (the Instagram app,
     *  another device) is seen here too, and an account with a newer story is read again. */
    private fun igTrayRefreshed(login: String, tray: List<StatusGroup>) {
        for (g in tray) {
            val key = igKey(login, g.sender)
            val (t, list) = igStoryCache[key] ?: continue
            when {
                list.isNotEmpty() && g.latestTs > list.maxOf { it.ts } -> igStoryCache.remove(key)
                g.allSeen && list.any { !it.seen } -> igStoryCache[key] = t to list.map { it.copy(seen = true) }
            }
        }
    }
    suspend fun igStoryItems(userId: String): List<StatusItem> = igStoryItemsOf(listOf(userId))[userId].orEmpty()

    // Stories read ahead (from the inbox tray, before they are opened), kept 5 minutes, by
    // Instagram account and story owner: what one account has seen is not the other's.
    private val igStoryCache: java.util.concurrent.ConcurrentHashMap<String, Pair<Long, List<StatusItem>>> = root?.igStoryCache ?: java.util.concurrent.ConcurrentHashMap()
    private fun igKey(login: String, owner: String) = "$login\u0000$owner"
    fun igCachedStories(userId: String): List<StatusItem>? =
        igStoryCache[igKey(igAccount, userId)]?.takeIf { System.currentTimeMillis() - it.first < 5 * 60_000 }?.second

    /** Reads the stories of the first accounts of the tray ahead, with their first photo. */
    suspend fun igPrefetchStories(userIds: List<String>) {
        val missing = userIds.filter { igCachedStories(it) == null && !it.startsWith("highlight:") }
        if (missing.isEmpty()) return
        val got = runCatching { igStoryItemsOf(missing) }.getOrNull() ?: return
        got.values.mapNotNull { list -> (list.firstOrNull { !it.seen } ?: list.firstOrNull())?.takeIf { it.msgType == "m.image" } }
            .forEach { mediaPath(it.mediaUrl) }
    }

    /** Stories of several accounts in one request, by account ID (as given). */
    suspend fun igStoryItemsOf(userIds: List<String>): Map<String, List<StatusItem>> {
        val login = igAccount
        return igStoryItemsFetch(login, userIds).also { m ->
            val now = System.currentTimeMillis()
            m.forEach { (k, v) -> igStoryCache[igKey(login, k)] = now to v }
        }
    }

    private suspend fun igStoryItemsFetch(login: String, userIds: List<String>): Map<String, List<StatusItem>> = withContext(Dispatchers.IO) {
        JSONArray(core.instagramStoryItems(login, userIds.joinToString(","))).objects().groupBy({ it.optString("owner_id") }) {
            val video = it.optString("kind") == "video"
            val content = JSONObject().put("msgtype", if (video) "m.video" else "m.image")
                // The account they were read with (the engine names it also for "", the
                // all-accounts view), and the one they are kept under here.
                .put("ig_login", it.optString("login").ifEmpty { login })
                .put("ig_cache_login", login)
                .put("url", if (video) it.optString("video") else it.optString("image"))
                .put("thumbnail_url", it.optString("image"))
                .put("ig_media_id", it.optString("media_id"))
                .put("ig_owner_id", it.optString("owner_id"))
                .put("ig_owner_username", it.optString("owner_username"))
                .put("ig_taken_at", it.optLong("taken_at"))
                .put("ig_liked", it.optBoolean("liked"))
            it.optJSONArray("links")?.let { links -> if (links.length() > 0) content.put("ig_links", links) }
            it.optJSONArray("polls")?.let { polls -> if (polls.length() > 0) content.put("ig_polls", polls) }
            it.optJSONObject("music")?.let { m -> content.put("ig_music", m) }
            if (it.optBoolean("mentioned")) content.put("ig_mentioned", true)
            StatusItem(it.getString("id"), it.optLong("ts"), content, it.optBoolean("seen"))
        }.let { byOwner ->
            // Owner IDs come back as numbers; map them to what was asked (usernames included).
            if (userIds.size == 1) mapOf(userIds[0] to byOwner.values.flatten()) else userIds.associateWith { byOwner[it.removePrefix("instagram:").removePrefix("@")].orEmpty() }
        }
    }

    /** Marks a story item watched: here always, and on Instagram when [tell] (no ghost). */
    suspend fun igStorySeen(item: StatusItem, tell: Boolean = true) {
        val prefix = igKey(item.content.optString("ig_cache_login", item.content.optString("ig_login", igAccount)), "")
        igStoryCache.replaceAll { k, (t, list) -> if (!k.startsWith(prefix)) t to list else t to list.map { if (it.id == item.id) it.copy(seen = true) else it } }
        // Kept going when the viewer closes right after: the story was watched.
        withContext(Dispatchers.IO + kotlinx.coroutines.NonCancellable) { igStoryTell(item, tell) }
    }
    private fun igStoryTell(item: StatusItem, tell: Boolean) {
        val c = item.content
        // The account the stories were opened from ("" in the all-accounts view: the engine
        // finds it).
        val login = c.optString("ig_login", igAccount)
        if (tell) core.instagramStorySeen(login, c.optString("ig_owner_id"), c.optString("ig_media_id"), c.optString("ig_owner_id"), c.optLong("ig_taken_at"))
        else core.instagramStorySeenHere(login, c.optString("ig_media_id"), c.optString("ig_owner_id"), c.optLong("ig_taken_at"))
    }
    /** Tells an account its stories watched here in ghost mode were seen. */
    suspend fun igStorySendSeen(userId: String) = withContext(Dispatchers.IO) { core.instagramStorySendSeen(igAccount, userId) }
    suspend fun igStoryLike(item: StatusItem, like: Boolean) = withContext(Dispatchers.IO) { core.instagramStoryLike(item.content.optString("ig_login", igAccount), item.id, like) }
    /** Votes on a story's poll; the new counts when Instagram gives them (else empty). */
    suspend fun igStoryPollVote(item: StatusItem, pollId: String, vote: Int): List<Long> = withContext(Dispatchers.IO) {
        val a = JSONArray(core.instagramStoryPollVote(item.content.optString("ig_login", igAccount), item.content.optString("ig_media_id"), pollId, vote.toLong()))
        (0 until a.length()).map { a.optLong(it) }
    }
    // ---- Snapchat friends' stories (empty while the engine keeps them off) ----
    suspend fun snapStories(account: String = snapAccount): List<StatusGroup> = withContext(Dispatchers.IO) {
        JSONArray(core.snapchatStories(account)).objects().map { g ->
            StatusGroup(
                "", g.getString("sender"), g.optString("sender_name"), g.optString("avatar"), "snapchat",
                g.optBoolean("all_seen"), g.optLong("latest_ts"),
                g.optJSONArray("items").objects().map {
                    StatusItem(it.getString("id"), it.optLong("ts"), it.optJSONObject("content") ?: JSONObject(), it.optBoolean("seen"))
                },
                seenHereOnly = g.optBoolean("seen_here_only"),
                account = account,
            )
        }
    }
    /** A snap of a friend's story was shown: remembered here, and Snapchat told when [tell]
     *  (the engine also keeps it quiet in ghost mode). */
    suspend fun snapStorySeen(group: StatusGroup, item: StatusItem, tell: Boolean) =
        withContext(Dispatchers.IO + kotlinx.coroutines.NonCancellable) {
            val c = item.content
            core.snapchatStorySeen(group.account, item.id, c.optString("snap_owner").ifEmpty { group.sender }, c.optLong("created_ms"), c.optLong("expires_ms"), tell)
        }
    // Instagram: message requests, pinned messages, notes, a profile's posts and highlights.
    suspend fun igRequests(): List<IgRequest> = withContext(Dispatchers.IO) { JSONArray(core.instagramRequests(igAccount)).objects().map { IgRequest.parse(it) } }
    suspend fun igAnswerRequest(threadId: String, accept: Boolean) = withContext(Dispatchers.IO) { core.instagramAnswerRequest(igAccount, threadId, accept) }
    suspend fun igPinMessage(roomId: String, eventId: String, pin: Boolean) = withContext(Dispatchers.IO) { core.instagramPinMessage(roomId, eventId, pin) }
    suspend fun igPinned(roomId: String): List<String> = withContext(Dispatchers.IO) {
        val a = JSONArray(core.instagramPinned(roomId)); (0 until a.length()).map { a.getString(it) }
    }
    suspend fun igFollowRequests(): List<IgUser> = withContext(Dispatchers.IO) { JSONArray(core.instagramFollowRequests(igAccount)).objects().map { IgUser.parse(it) } }
    suspend fun igAnswerFollow(userId: String, approve: Boolean) = withContext(Dispatchers.IO) { core.instagramAnswerFollow(igAccount, userId, approve) }
    suspend fun igNotes(): List<IgNote> = withContext(Dispatchers.IO) { JSONArray(core.instagramNotes(igAccount)).objects().map { IgNote.parse(it) } }
    suspend fun igSetNote(text: String) = withContext(Dispatchers.IO) { core.instagramSetNote(igAccount, Shield.clean(text)) }
    suspend fun igDeleteNote(id: String) = withContext(Dispatchers.IO) { core.instagramDeleteNote(igAccount, id) }
    suspend fun igPosts(username: String, next: String): Pair<List<IgPost>, String> = withContext(Dispatchers.IO) {
        val o = JSONObject(core.instagramPosts(igAccount, username, next))
        o.optJSONArray("posts").objects().map { IgPost.parse(it) } to o.optString("next")
    }
    /** One post or reel in full (the Reels and Tagged tabs only give its tile). */
    /** A shared TikTok to play here: url, cover, w, h, desc, author, username, avatar, likes, comments. */
    suspend fun tiktokVideo(id: String): JSONObject = withContext(Dispatchers.IO) {
        // Its link plays only with the cookie of the page that gave it.
        JSONObject(core.tiktokVideo(id)).also { app.omnichat.ui.StoryVideoCache.tiktokCookieFor(it.optString("url"), it.optString("cookie")) }
    }
    /** A sent message's receipts: `{sent, receipts: [{user_id, name, kind, ts}]}`. */
    suspend fun messageInfo(roomId: String, eventId: String): JSONObject = withContext(Dispatchers.IO) { JSONObject(core.messageInfo(roomId, eventId)) }

    suspend fun igMedia(id: String): IgPost = withContext(Dispatchers.IO) {
        // A TikTok tile known only by its picture (a profile's latest videos), read in full.
        if (isTikTok(id)) {
            val o = JSONObject(core.tiktokMedia(id))
            app.omnichat.ui.StoryVideoCache.tiktokCookieFor(o.optString("video"), o.optString("video_cookie"))
            return@withContext ttKnown(listOf(IgPost.parse(o))).first()
        }
        IgPost.parse(JSONObject(core.instagramMedia(igAccount, id)))
    }
    /** The Reels feed (what instagram.com/reels shows), ten at a time, like [igPosts]. */
    suspend fun igReelsFeed(next: String): Pair<List<IgPost>, String> = withContext(Dispatchers.IO) {
        val o = JSONObject(core.instagramReelsFeed(igAccount, next))
        o.optJSONArray("posts").objects().map { IgPost.parse(it) } to o.optString("next")
    }
    suspend fun igLikeMedia(id: String, like: Boolean) {
        if (isTikTok(id)) return ttPage("POST", "api/commit/item/digg/?aweme_id=$id&type=${if (like) 1 else 0}&from_page=video", usual = true).let {}
        withContext(Dispatchers.IO) { core.instagramLikeMedia(igAccount, id, like) }
    }
    /** A post's comments, or a comment's replies when [parent] is given: (comments, next cursor). */
    suspend fun igComments(mediaId: String, parent: String = "", next: String = ""): Pair<List<IgComment>, String> = withContext(Dispatchers.IO) {
        val o = JSONObject(
            if (isTikTok(mediaId)) core.tiktokComments(mediaId, parent, next)
            else if (parent.isEmpty()) core.instagramComments(igAccount, mediaId, next) else core.instagramCommentReplies(igAccount, parent, next),
        )
        o.optJSONArray("comments").objects().map { IgComment.parse(it) }.also { if (isTikTok(mediaId)) ttComments(mediaId, it) } to o.optString("next")
    }
    /**
     * Writes a comment, or a reply in the thread of [replyTo]. TikTok also names the reply
     * answered ([replyToReply]); Instagram's thread names only its comment.
     */
    suspend fun igComment(mediaId: String, text: String, replyTo: String = "", replyToReply: String = ""): IgComment {
        if (isTikTok(mediaId)) {
            val words = enc(Shield.clean(text))
            val reply = if (replyTo.isNotEmpty()) "&reply_id=$replyTo&reply_to_reply_id=${replyToReply.ifEmpty { "0" }}" else ""
            val o = ttPage("POST", "api/comment/publish/?aweme_id=$mediaId&text=$words&text_extra=%5B%5D$reply&from_page=video", usual = true)
            return withContext(Dispatchers.IO) { IgComment.parse(JSONObject(core.tiktokRead("comment", o.toString()))) }.also { ttComments(mediaId, listOf(it)) }
        }
        return withContext(Dispatchers.IO) { IgComment.parse(JSONObject(core.instagramComment(igAccount, mediaId, Shield.clean(text), replyTo))) }
    }
    suspend fun igDeleteComment(mediaId: String, commentId: String) {
        if (isTikTok(mediaId)) return ttPage("POST", "api/comment/delete/?cid=$commentId&from_page=video", usual = true).let {}
        withContext(Dispatchers.IO) { core.instagramDeleteComment(igAccount, mediaId, commentId) }
    }
    suspend fun igLikeComment(commentId: String, like: Boolean) {
        ttCommentVideo[commentId]?.let { video ->
            return ttPage("POST", "api/comment/digg/?aweme_id=$video&cid=$commentId&digg_type=${if (like) 1 else 2}&channel_id=0&from_page=video", usual = true).let {}
        }
        withContext(Dispatchers.IO) { core.instagramLikeComment(igAccount, commentId, like) }
    }
    /** Reposts to this account's followers; returns the repost's ID. */
    suspend fun igRepost(mediaId: String): String {
        if (isTikTok(mediaId)) { ttPage("POST", "tiktok/v1/upvote/publish?aid=1988&item_id=$mediaId"); return "tiktok" }
        return withContext(Dispatchers.IO) { core.instagramRepost(igAccount, mediaId) }
    }
    suspend fun igUnrepost(mediaId: String, repostId: String) {
        if (isTikTok(mediaId)) return ttPage("POST", "tiktok/v1/upvote/delete?aid=1988&item_id=$mediaId").let {}
        withContext(Dispatchers.IO) { core.instagramUnrepost(igAccount, mediaId, repostId) }
    }

    /** Who liked a post or reel (the page Instagram shows; empty when the author hides it). */
    suspend fun igLikers(mediaId: String): List<IgUserRow> = withContext(Dispatchers.IO) {
        JSONArray(core.instagramLikers(igAccount, mediaId)).objects().map { IgUserRow.parse(it) }
    }

    /** Who liked a comment, a page at a time: (people, next page's cursor or ""). */
    suspend fun igCommentLikers(commentId: String, next: String): Pair<List<IgUserRow>, String> = withContext(Dispatchers.IO) {
        val o = JSONObject(core.instagramCommentLikers(igAccount, commentId, next))
        o.optJSONArray("people").objects().map { IgUserRow.parse(it) } to o.optString("next")
    }

    /**
     * Adds a story the user was mentioned in to the user's own story, as Instagram's "Add to
     * your story": the story's picture on its blurred self with its author's name, which
     * mentions them (they are told; the name opens their profile). [picture]: the story's photo,
     * or a video's cover.
     */
    suspend fun igAddToMyStory(picture: String, ownerId: String, ownerName: String): String {
        val src = mediaPath(picture) ?: throw IllegalStateException(tr("This story is no longer available."))
        return withContext(Dispatchers.IO) {
            val (file, label) = StoryReshare.compose(OmniApp.instance, src, ownerName)
            try {
                val mention = JSONArray().put(JSONObject().put("user_id", ownerId).put("x", label[0]).put("y", label[1]).put("width", label[2]).put("height", label[3]))
                core.instagramPostStoryMentioning(igAccount, file.absolutePath, mention.toString())
            } finally { file.delete() }
        }
    }

    /** The story a "mentioned you" message points at (its author's stories, read now), or null once gone. */
    suspend fun igMentionedStory(ownerId: String, storyId: String): StatusItem? =
        igStoryItemsOf(listOf(ownerId)).values.flatten().firstOrNull { it.id == storyId || it.id.substringBefore('_') == storyId }

    // --- TikTok's feed, as Instagram's Reels (the same viewer, comments and sound page) ---

    /** IDs of the TikTok videos shown (their actions go to TikTok), and each comment's video. */
    private val ttVideos: MutableSet<String> = root?.ttVideos ?: java.util.Collections.newSetFromMap(java.util.concurrent.ConcurrentHashMap<String, Boolean>())
    private val ttCommentVideo: java.util.concurrent.ConcurrentHashMap<String, String> = root?.ttCommentVideo ?: java.util.concurrent.ConcurrentHashMap()
    fun isTikTok(id: String) = id in ttVideos

    private fun ttKnown(posts: List<IgPost>): List<IgPost> = posts.onEach { if (it.network == "tiktok") ttVideos.add(it.id) }

    /** tiktok.com's page (see [TikTokPage]) sends it; its answer. */
    private suspend fun ttPage(method: String, path: String, usual: Boolean = false): JSONObject = TikTokPage.call(OmniApp.instance, method, "/$path", usual = usual)

    /** TikTok's For You feed: (videos, next). */
    suspend fun ttFeed(next: String): Pair<List<IgPost>, String> = withContext(Dispatchers.IO) {
        app.omnichat.ui.StoryVideoCache.tiktokCookie = core.tiktokVideoCookie()
        val o = JSONObject(core.tiktokFeed(next))
        ttKnown(o.optJSONArray("posts").objects().map { IgPost.parse(it) }) to o.optString("next")
    }

    /**
     * A TikTok video read in full from tiktok.com's page (as its video page reads it), with
     * whether the user liked and saved it: a video shared in a chat is liked, commented and
     * saved here then.
     */
    suspend fun ttItem(id: String): IgPost {
        val o = ttPage("GET", "api/item/detail/?itemId=$id", usual = true)
        return withContext(Dispatchers.IO) {
            app.omnichat.ui.StoryVideoCache.tiktokCookie = core.tiktokVideoCookie()
            ttKnown(listOf(IgPost.parse(JSONObject(core.tiktokRead("item", o.toString()))))).first()
        }
    }

    /** Adds a TikTok video to the favourites, or takes it out. */
    suspend fun ttFavorite(p: IgPost, on: Boolean) {
        ttPage("POST", "api/item/collect/?aid=1988&itemId=${p.id}&secUid=${java.net.URLEncoder.encode(p.authorSecUid, "UTF-8")}&action=${if (on) 1 else 2}")
    }

    // --- TikTok profiles, the Following feed, search ---

    /** A TikTok account's profile by username; "" for the user's own. */
    suspend fun ttProfile(username: String): IgProfile = withContext(Dispatchers.IO) { IgProfile.parse(JSONObject(core.tiktokProfile(username))) }

    /**
     * An account's videos, thirty at a time: from tiktok.com's page (TikTok wants its signature
     * for this list), else, without the page, its latest videos from TikTok's embed.
     */
    suspend fun ttVideos(p: IgProfile, next: String): Pair<List<IgPost>, String> {
        val viaPage = if (TikTokPage.hasSession() && p.secUid.isNotEmpty()) runCatching {
            val o = ttPage("GET", "api/post/item_list/?secUid=${enc(p.secUid)}&count=30&cursor=${next.ifEmpty { "0" }}&coverFormat=2&from_page=user&needPinnedItemIds=true&post_item_list_request_type=0", usual = true)
            withContext(Dispatchers.IO) { JSONObject(core.tiktokRead("items", o.toString())) }
        }.getOrNull()?.takeIf { it.optJSONArray("posts")?.length() ?: 0 > 0 || next.isNotEmpty() } else null
        val o = viaPage ?: withContext(Dispatchers.IO) { JSONObject(core.tiktokVideos(p.username, p.secUid, next)) }
        return ttKnown(o.optJSONArray("posts").objects().map { IgPost.parse(it) }) to o.optString("next")
    }

    /** TikTok's Following feed (videos of the accounts the user follows): (videos, next). */
    suspend fun ttFollowingFeed(next: String): Pair<List<IgPost>, String> = withContext(Dispatchers.IO) {
        app.omnichat.ui.StoryVideoCache.tiktokCookie = core.tiktokVideoCookie()
        val o = JSONObject(core.tiktokFollowing(next))
        ttKnown(o.optJSONArray("posts").objects().map { IgPost.parse(it) }) to o.optString("next")
    }

    /** Follows a TikTok account, or stops; whether the user follows it now (as TikTok answered). */
    suspend fun ttFollow(p: IgProfile, follow: Boolean): Boolean {
        val t = if (follow) 1 else 0
        val o = ttPage(
            "POST",
            "api/commit/follow/user/?action_type=$t&channel_id=0&from=18&fromWeb=1&from_page=user&from_pre=0&sec_user_id=${enc(p.secUid)}&type=$t&user_id=${p.id}",
            usual = true,
        )
        return o.optInt("follow_status", t) != 0
    }

    /**
     * Searches TikTok's accounts: (accounts, next). [next] is what the previous page gave
     * ("" for the first).
     */
    suspend fun ttSearchUsers(query: String, next: String): Pair<List<TtUserRow>, String> {
        val (cursor, searchId) = next.split('|', limit = 2).let { it[0].ifEmpty { "0" } to it.getOrElse(1) { "" } }
        val sid = if (searchId.isNotEmpty()) "&search_id=${enc(searchId)}" else ""
        val o = ttPage("GET", "api/search/user/full/?keyword=${enc(query)}&cursor=$cursor&from_page=search$sid&web_search_code=${enc(ttSearchCode)}", usual = true)
        return withContext(Dispatchers.IO) {
            val r = JSONObject(core.tiktokRead("search_users", o.toString()))
            r.optJSONArray("users").objects().map { TtUserRow.parse(it) } to r.optString("next").let { if (it.isEmpty()) "" else "$it|${r.optString("search_id").ifEmpty { searchId }}" }
        }
    }

    /** Searches TikTok's videos: (videos, next), as [ttSearchUsers]. */
    suspend fun ttSearchVideos(query: String, next: String): Pair<List<IgPost>, String> {
        val (cursor, searchId) = next.split('|', limit = 2).let { it[0].ifEmpty { "0" } to it.getOrElse(1) { "" } }
        val sid = if (searchId.isNotEmpty()) "&search_id=${enc(searchId)}" else ""
        val o = ttPage(
            "GET",
            "api/search/item/full/?keyword=${enc(query)}&count=12&cursor=$cursor&offset=$cursor&from_page=search&is_non_personalized_search=0$sid&web_search_code=${enc(ttSearchCode)}",
            usual = true,
        )
        return withContext(Dispatchers.IO) {
            val r = JSONObject(core.tiktokRead("search_items", o.toString()))
            ttKnown(r.optJSONArray("posts").objects().map { IgPost.parse(it) }) to r.optString("next").let { if (it.isEmpty()) "" else "$it|${r.optString("search_id").ifEmpty { searchId }}" }
        }
    }

    private fun enc(s: String) = java.net.URLEncoder.encode(s, "UTF-8").replace("+", "%20")

    /** What tiktok.com's search page says of itself on each search (the same on every one). */
    private val ttSearchCode = """{"tiktok":{"client_params_x":{"search_engine":{"ies_mt_user_live_video_card_use_libra":1,"mt_search_general_user_live_card":1}},"search_server":{}}}"""

    /** A TikTok video's comments: kept by video, for the likes on them. */
    fun ttComments(videoId: String, comments: List<IgComment>) = comments.forEach { ttCommentVideo[it.id] = videoId }

    /** A sound's page: the sound, how many reels use it, and a page of them. */
    suspend fun igAudio(music: IgMusic, next: String = ""): Triple<IgMusic?, Long, Pair<List<IgPost>, String>> {
        if (music.network == "tiktok") {
            val detail = if (next.isEmpty()) runCatching { ttPage("GET", "api/music/detail/?aid=1988&musicId=${music.id}&language=en") }.getOrNull() else null
            val items = ttPage("GET", "api/music/item_list/?aid=1988&musicID=${music.id}&count=30&cursor=${next.ifEmpty { "0" }}")
            return withContext(Dispatchers.IO) {
                val d = detail?.let { JSONObject(core.tiktokRead("music", it.toString())) }
                val page = JSONObject(core.tiktokRead("items", items.toString()))
                Triple(d?.optJSONObject("music")?.let { IgMusic.parse(it) }, d?.optLong("count") ?: 0L, ttKnown(page.optJSONArray("posts").objects().map { IgPost.parse(it) }) to page.optString("next"))
            }
        }
        return igAudioInstagram(music, next)
    }
    private suspend fun igAudioInstagram(music: IgMusic, next: String): Triple<IgMusic?, Long, Pair<List<IgPost>, String>> = withContext(Dispatchers.IO) {
        val o = JSONObject(core.instagramAudio(igAccount, music.id, music.assetId, next))
        Triple(o.optJSONObject("music")?.let { IgMusic.parse(it) }, o.optLong("count"), o.optJSONArray("posts").objects().map { IgPost.parse(it) } to o.optString("next"))
    }
    /** Publishes on the user's Instagram: a photo as a post or a story, a video as a reel or a story. Returns its ID. */
    suspend fun igPublish(path: String, video: Boolean, story: Boolean, caption: String, loginId: String = igAccount): String = withContext(Dispatchers.IO) {
        val clean = Shield.cleanFile(OmniApp.instance, path)
        val words = Shield.clean(caption)
        if (!video) {
            if (story) core.instagramPostStory(loginId, clean) else core.instagramPostPhoto(loginId, clean, words)
        } else {
            val r = android.media.MediaMetadataRetriever()
            try {
                r.setDataSource(clean)
                val rot = r.extractMetadata(android.media.MediaMetadataRetriever.METADATA_KEY_VIDEO_ROTATION)?.toIntOrNull() ?: 0
                var w = r.extractMetadata(android.media.MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH)?.toIntOrNull() ?: 0
                var h = r.extractMetadata(android.media.MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT)?.toIntOrNull() ?: 0
                if (rot == 90 || rot == 270) { val t = w; w = h; h = t }
                val ms = r.extractMetadata(android.media.MediaMetadataRetriever.METADATA_KEY_DURATION)?.toLongOrNull() ?: 0
                val frame = r.getFrameAtTime(0) ?: throw IllegalStateException(tr("This video can't be read."))
                val cover = java.io.File(OmniApp.instance.cacheDir, "ig-cover-${System.nanoTime()}.jpg")
                cover.outputStream().use { frame.compress(android.graphics.Bitmap.CompressFormat.JPEG, 90, it) }
                try {
                    core.instagramPostVideo(loginId, clean, cover.absolutePath, w.toUInt(), h.toUInt(), ms.toULong(), words, story)
                } finally { cover.delete() }
            } finally { r.release() }
        }.also { Analytics.feature(if (story) "ig_publish_story" else if (video) "ig_publish_reel" else "ig_publish_post") }
    }
    /** Publishes 2 to 20 photos, in this order, as one carousel post. Returns its ID. */
    suspend fun igPublishCarousel(paths: List<String>, caption: String, loginId: String = igAccount): String = withContext(Dispatchers.IO) {
        val clean = paths.map { Shield.cleanFile(OmniApp.instance, it) }
        core.instagramPostCarousel(loginId, JSONArray(clean).toString(), Shield.clean(caption))
            .also { Analytics.feature("ig_publish_carousel") }
    }
    suspend fun igDeletePost(mediaId: String) = withContext(Dispatchers.IO) { core.instagramDeletePost(igAccount, mediaId) }
    /** A profile's Reels or Tagged tab ([tab] "reels" or "tagged"), page by page like [igPosts]. */
    suspend fun igProfileTab(userId: String, tab: String, next: String): Pair<List<IgPost>, String> = withContext(Dispatchers.IO) {
        val o = JSONObject(core.instagramProfileTab(igAccount, userId, tab, next))
        o.optJSONArray("posts").objects().map { IgPost.parse(it) } to o.optString("next")
    }
    suspend fun igHighlights(userId: String): List<IgHighlight> = withContext(Dispatchers.IO) {
        JSONArray(core.instagramHighlights(igAccount, userId)).objects().map { IgHighlight(it.optString("id"), it.optString("title"), it.optString("cover")) }
    }

    suspend fun setMuted(roomId: String, until: Long) = withContext(Dispatchers.IO) { core.setMuted(roomId, until) }
    suspend fun setMarkedUnread(roomId: String, unread: Boolean) = withContext(Dispatchers.IO) { core.setMarkedUnread(roomId, unread) }
    suspend fun setBlocked(roomId: String, block: Boolean) = withContext(Dispatchers.IO) { core.setBlocked(roomId, block) }
    suspend fun deleteChat(roomId: String, forEveryone: Boolean) = withContext(Dispatchers.IO) { core.deleteChat(roomId, forEveryone) }
    suspend fun setDisappearing(roomId: String, ms: Long) = withContext(Dispatchers.IO) { core.setDisappearing(roomId, ms) }
    suspend fun forward(eventId: String, toRoomId: String) = withContext(Dispatchers.IO) { core.forwardMessage(eventId, toRoomId) }
    suspend fun markReadHere(roomId: String) = withContext(Dispatchers.IO) { core.markReadHere(roomId) }
    /** Snapchat: every Snap of the chat not opened yet is marked viewed; how many were. */
    suspend fun snapViewAll(roomId: String): Int = withContext(Dispatchers.IO) { core.snapViewAll(roomId).toInt() }
    /** A chat's own ghost mode, kept apart from the app's. */
    suspend fun setRoomGhost(roomId: String, on: Boolean) = withContext(Dispatchers.IO) { core.setRoomGhost(roomId, on) }
    /** Tells the network a chat read in ghost mode is read (the others then see it read). */
    suspend fun markReadNetwork(roomId: String) = withContext(Dispatchers.IO) { core.markReadNetwork(roomId) }
    suspend fun acceptRequest(roomId: String) = withContext(Dispatchers.IO) { core.acceptRequest(roomId) }
    /** `loginId`: one account's people ("" for every account's). */
    suspend fun contacts(network: String, loginId: String = ""): List<Contact> =
        withContext(Dispatchers.IO) { JSONArray(core.contactsAs(network, loginId)).objects().map(Contact::parse) }
    suspend fun searchUsers(network: String, query: String, loginId: String = ""): List<Contact> =
        withContext(Dispatchers.IO) { JSONArray(core.searchUsersAs(network, loginId, query)).objects().map(Contact::parse) }
    suspend fun startChat(network: String, identifier: String, loginId: String = ""): String =
        withContext(Dispatchers.IO) { if (loginId.isEmpty()) core.startChat(network, identifier) else core.startChatAs(network, loginId, identifier) }

    /** The chat with someone met in another chat (a group's member), from that chat's account. */
    suspend fun startChatFrom(roomId: String, network: String, identifier: String): String =
        startChat(network, identifier, room(roomId)?.loginId.orEmpty())
    suspend fun createGroup(network: String, name: String, participants: List<String>, loginId: String = ""): String =
        withContext(Dispatchers.IO) { core.createGroupAs(network, loginId, name, JSONArray(participants).toString()) }
    /** Telegram: starts a topic in a forum; returns the topic's chat. */
    suspend fun createTopic(roomId: String, title: String): String = withContext(Dispatchers.IO) { core.createTopic(roomId, title) }
    /** Telegram: a new link that lets people join the group. */
    suspend fun inviteLink(roomId: String): String = withContext(Dispatchers.IO) { core.inviteLink(roomId) }
    suspend fun sendVoice(roomId: String, path: String, durationMs: Int, waveform: List<Int>) =
        withContext(Dispatchers.IO) { core.sendVoice(roomId, path, durationMs.toLong(), JSONArray(waveform).toString()) }
    /** Makes a poll (engine_poll.rs `create_poll`): its message, or "" when it shows once the
     *  network sends it back. The engine checks it against the network's limits first. */
    suspend fun createPoll(roomId: String, spec: NewPollSpec): String = withContext(Dispatchers.IO) { core.createPoll(roomId, spec.json()) }
    /** The user's vote: the answers chosen, none to take it back. */
    suspend fun votePoll(roomId: String, pollId: String, answers: List<String>) =
        withContext(Dispatchers.IO) { core.votePoll(roomId, pollId, JSONArray(answers).toString()) }
    /** A poll as the screens draw it (null when the message isn't one any more). */
    suspend fun pollState(pollId: String): PollState? = withContext(Dispatchers.IO) {
        runCatching { PollState.parse(JSONObject(core.pollState(pollId))) }.getOrNull()
    }
    /** Asks the network for the latest results (Telegram, Discord, Messenger); they come as changes. */
    suspend fun refreshPoll(roomId: String, pollId: String) = withContext(Dispatchers.IO) { runCatching { core.refreshPoll(roomId, pollId) } }
    suspend fun closePoll(roomId: String, pollId: String) = withContext(Dispatchers.IO) { core.closePoll(roomId, pollId) }
    /** Who chose an answer (asked to Discord and Telegram; known here for the others). */
    suspend fun pollVoters(roomId: String, pollId: String, answerId: String): List<PollVoter> = withContext(Dispatchers.IO) {
        JSONArray(core.pollVoters(roomId, pollId, answerId)).objects().map { PollState.voter(it) }
    }

    /** A media's file, downloaded on first use. [ahead]: by the preloader, nobody looks at it yet. */
    suspend fun mediaPath(uri: String, ahead: Boolean = false): String? = withContext(Dispatchers.IO) {
        if (!ahead) app.omnichat.ui.Preloader.used(uri)
        if (uri.isEmpty()) null else runCatching { core.mediaPath(uri) }.getOrNull()
    }
    /** The media's file if it is already on the phone, without downloading it (null when not). */
    suspend fun mediaCached(uri: String): String? = withContext(Dispatchers.IO) {
        if (uri.isEmpty()) null else runCatching { core.mediaCached(uri) }.getOrNull()?.takeIf { it.isNotEmpty() }
    }

    suspend fun startLogin(network: String, flow: String) = withContext(Dispatchers.IO) { JSONObject(core.startLogin(network, flow)) }
    suspend fun submitLogin(session: String, input: JSONObject) = withContext(Dispatchers.IO) { JSONObject(core.submitLogin(session, input.toString())) }
    suspend fun waitLogin(session: String) = withContext(Dispatchers.IO) { JSONObject(core.waitLogin(session)) }
    fun cancelLogin(session: String) = core.cancelLogin(session)
    suspend fun logout(network: String, loginId: String) = withContext(Dispatchers.IO) {
        if (network == "sms") SmsBridge.disable(OmniApp.instance) else core.logout(network, loginId)
    }.also {
        OmniApp.instance.accountsChanged()
    }

    /** The figures of one-to-one chats over the last days. */
    suspend fun activityStats(days: Int, filterJson: String): JSONObject = withContext(Dispatchers.IO) { JSONObject((core as app.omnichat.engine.RustEngine).engine.activityStats(days.toUInt(), filterJson)) }

    /** Extra Privacy: what Mosaik's server received from this phone is deleted. */
    suspend fun eraseCollected() = withContext(Dispatchers.IO) { (core as? app.omnichat.engine.RustEngine)?.engine?.eraseCollected() }
    /** Labs: engine features still being tested, each on or off (none outside the Rust engine). */
    suspend fun labs(): Map<String, Boolean> = withContext(Dispatchers.IO) {
        val o = JSONObject((core as? app.omnichat.engine.RustEngine)?.engine?.labs() ?: "{}")
        o.keys().asSequence().associateWith { o.optBoolean(it) }
    }
    suspend fun setLab(name: String, on: Boolean) = withContext(Dispatchers.IO) {
        val rs = core as? app.omnichat.engine.RustEngine ?: throw UnsupportedOperationException(tr("Not available in this engine"))
        rs.engine.setLab(name, on)
    }
    suspend fun purgeMedia(days: Int): Int = withContext(Dispatchers.IO) { (core as? app.omnichat.engine.RustEngine)?.engine?.purgeMedia(days.toUInt())?.toInt() ?: 0 }

    suspend fun premiumCheckout(plan: String): String = withContext(Dispatchers.IO) { core.premiumCheckout(plan) }
    /** Sends a problem report to Mosaik's server; returns its reference. */
    suspend fun sendReport(text: String, log: String, info: String): String = withContext(Dispatchers.IO) { core.sendReport(text, log, info) }
    suspend fun suggestNetwork(network: String, note: String) = suggest("network", network, note)
    /** An idea ("feature" or "network"); true when it went without the phone's reference (Extra Privacy). */
    suspend fun suggest(kind: String, text: String, note: String): Boolean = withContext(Dispatchers.IO) { (core as app.omnichat.engine.RustEngine).engine.suggest(kind, text, note) }
    suspend fun premiumClaim(session: String) { withContext(Dispatchers.IO) { core.premiumClaim(session) }; Premium.refresh(core) }
    suspend fun premiumActivate(key: String) { withContext(Dispatchers.IO) { core.premiumActivate(key) }; Premium.refresh(core) }
    /** A free trial from a beta code: once per phone, told by a hash of its Android ID. */
    suspend fun premiumTrial(context: android.content.Context, code: String) {
        withContext(Dispatchers.IO) { core.premiumTrial(code.trim(), Referral.device(context)) }
        Premium.refresh(core)
    }
    /** The phone as the free trials know it: a hash of its Android ID (kept across reinstalls). */
    fun trialDevice(context: android.content.Context): String = Referral.device(context)
    suspend fun premiumForget() { withContext(Dispatchers.IO) { core.premiumForget() }; Premium.refresh(core) }
    /** The popups the licence server has for this phone (see ui/ServerPopups.kt). */
    suspend fun serverPopups(request: String): String = withContext(Dispatchers.IO) { core.serverPopups(request) }
    suspend fun premiumRefresh() = Premium.refresh(core)

    /** Snapchat: reads this account's chats here again when another session (Snapchat Web, or
     *  Mosaik logged in on its own elsewhere) took the key that reads them. */
    /** The Instagram account stops using its instagram.com session, to log in again as the app
     *  (signed out until then, chats kept). */
    suspend fun igEndWebSession(loginId: String) = withContext(Dispatchers.IO) { core.instagramEndWebSession(loginId) }

    suspend fun snapUseHere(loginId: String) {
        withContext(Dispatchers.IO) { core.snapUseHere(loginId) }
        OmniApp.instance.accountsChanged()
    }

    /** Makes one of a network's accounts the default one (kept by the engine, so the computers
     *  linked to this phone agree); "" goes back to the first one. */
    suspend fun setDefaultAccount(network: String, loginId: String) {
        app.omnichat.ui.InboxMemory.defaultChanged(network)
        withContext(Dispatchers.IO) { core.setDefaultAccount(network, loginId) }
        // What was read for "no account named" was the former default's.
        if (network == "instagram") igMine = null
        OmniApp.instance.accountsChanged()
    }

    /** Turns a network off without removing its accounts (offline, hidden), or back on. */
    suspend fun setNetworkPaused(network: String, paused: Boolean) =
        withContext(Dispatchers.IO) { core.setNetworkPaused(network, paused) }.also { OmniApp.instance.accountsChanged() }
}

/** Small app settings kept on the phone. */
object Prefs {
    private fun prefs(context: Context) = context.getSharedPreferences("settings", Context.MODE_PRIVATE)

    /** Whether a network's calls ring in Mosaik (off: Mosaik stays silent, the official app rings). */
    fun callsOn(context: Context, network: String) = prefs(context).getBoolean("calls_on_$network", network != "telegram") // Telegram: off until its calls' sound is checked on a real call
    fun setCallsOn(context: Context, network: String, on: Boolean) = prefs(context).edit().putBoolean("calls_on_$network", on).apply()

    /** Every answered call recorded from its start. */
    fun autoRecordCalls(context: Context) = prefs(context).getBoolean("calls_auto_record", false)
    fun setAutoRecordCalls(context: Context, on: Boolean) = prefs(context).edit().putBoolean("calls_auto_record", on).apply()

    /** The subscription page was opened: read the licence again when back. */
    fun pendingRefresh(context: Context) = prefs(context).getBoolean("pending_refresh", false)
    fun setPendingRefresh(context: Context, on: Boolean) = prefs(context).edit().putBoolean("pending_refresh", on).apply()

    /** A payment started here and not yet turned into a licence: (checkout session, when). */
    fun pendingCheckout(context: Context): Pair<String, Long>? =
        prefs(context).getString("pending_checkout", null)?.let { it to prefs(context).getLong("pending_checkout_at", 0) }
    fun setPendingCheckout(context: Context, session: String?) = prefs(context).edit().apply {
        if (session == null) remove("pending_checkout") else putString("pending_checkout", session).putLong("pending_checkout_at", System.currentTimeMillis())
    }.apply()

    /** Premium: keep the contacts' activity (typing, online, reads) as a timeline per chat. */
    fun activityLog(context: Context) = prefs(context).getBoolean("activity_log", true)
    fun setActivityLog(context: Context, on: Boolean) = prefs(context).edit().putBoolean("activity_log", on).apply()

    /** The chats whose hesitations (typing, then nothing sent) are notified. */
    fun activityAlerts(context: Context): Set<String> = prefs(context).getStringSet("activity_alerts", emptySet()).orEmpty()
    fun setActivityAlert(context: Context, roomId: String, on: Boolean) =
        prefs(context).edit().putStringSet("activity_alerts", activityAlerts(context).let { if (on) it + roomId else it - roomId }).apply()

    /** The chats where someone starting to type (or record) is notified. */
    fun typingAlerts(context: Context): Set<String> = prefs(context).getStringSet("typing_alerts", emptySet()).orEmpty()
    fun setTypingAlert(context: Context, roomId: String, on: Boolean) =
        prefs(context).edit().putStringSet("typing_alerts", typingAlerts(context).let { if (on) it + roomId else it - roomId }).apply()

    /** Whether contacts see that you viewed their status (on by default, as in WhatsApp). */
    // Hidden only while the plan allows it (Premium): a plan that ended shows views again.
    fun statusReceipts(context: Context) = prefs(context).getBoolean("status_receipts", true) || !Premium.has(Premium.Feature.GHOST_MODE)
    fun setStatusReceipts(context: Context, on: Boolean) = prefs(context).edit().putBoolean("status_receipts", on).apply()

    /** Whether contacts see that you read their messages (read receipts / "seen"). */
    // Hidden only while the plan allows it (Plus).
    fun readReceipts(context: Context) = prefs(context).getBoolean("read_receipts", true) || !Premium.has(Premium.Feature.GHOST_READ_TYPING)
    fun setReadReceipts(context: Context, on: Boolean) = prefs(context).edit().putBoolean("read_receipts", on).apply()

    /** Whether contacts see "typing…" while you write. */
    // Hidden only while the plan allows it (Plus).
    fun typingIndicator(context: Context) = prefs(context).getBoolean("typing_indicator", true) || !Premium.has(Premium.Feature.GHOST_READ_TYPING)
    fun setTypingIndicator(context: Context, on: Boolean) = prefs(context).edit().putBoolean("typing_indicator", on).apply()

    /** Shows the networks outside [Networks.core] in Accounts (off by default). */
    fun experimentalNetworks(context: Context) = prefs(context).getBoolean("experimental_networks", false)
    fun setExperimentalNetworks(context: Context, on: Boolean) = prefs(context).edit().putBoolean("experimental_networks", on).apply()

    /** The welcome screen was seen (first launch). */
    fun welcomed(context: Context) = prefs(context).getBoolean("welcomed", false)
    fun setWelcomed(context: Context) = prefs(context).edit().putBoolean("welcomed", true).apply()

    /** When Mosaik was first opened on this phone (noted the first time it is asked). */
    fun firstSeen(context: Context): Long {
        val p = prefs(context)
        val t = p.getLong("first_seen", 0L)
        if (t > 0) return t
        val now = System.currentTimeMillis()
        p.edit().putLong("first_seen", now).apply()
        return now
    }

    /** When the invitation to reconnect an Instagram account on the web client was first shown
     *  here, and last dismissed (0: never); see [IgReconnect]. */
    fun igReconnectShown(context: Context, loginId: String) = prefs(context).getLong("ig_reconnect_shown_$loginId", 0L)
    fun setIgReconnectShown(context: Context, loginId: String, at: Long) = prefs(context).edit().putLong("ig_reconnect_shown_$loginId", at).apply()
    fun igReconnectDismissed(context: Context, loginId: String) = prefs(context).getLong("ig_reconnect_dismissed_$loginId", 0L)
    fun setIgReconnectDismissed(context: Context, loginId: String, at: Long) = prefs(context).edit().putLong("ig_reconnect_dismissed_$loginId", at).apply()

    /** The plans were offered once already (never again). */
    fun offerShown(context: Context) = prefs(context).getBoolean("offer_shown", false)
    fun setOfferShown(context: Context) = prefs(context).edit().putBoolean("offer_shown", true).apply()

    /** Ask for the fingerprint, face or screen lock to open Omnichat. */
    fun appLock(context: Context) = prefs(context).getBoolean("app_lock", false)
    fun setAppLock(context: Context, on: Boolean) = prefs(context).edit().putBoolean("app_lock", on).apply()

    /** How long Omnichat may stay in the background before it locks (ms; 0: at once). */
    fun lockDelay(context: Context) = prefs(context).getLong("lock_delay", 60_000L)
    fun setLockDelay(context: Context, ms: Long) = prefs(context).edit().putLong("lock_delay", ms).apply()

    /** Hide the chats in the recent apps screen and block screenshots. */
    fun secureScreen(context: Context) = prefs(context).getBoolean("secure_screen", false)
    fun setSecureScreen(context: Context, on: Boolean) = prefs(context).edit().putBoolean("secure_screen", on).apply()

    /** Incremented whenever a live UI preference changes (theme, accent, unified style, inbox filters). */
    val uiVersion = kotlinx.coroutines.flow.MutableStateFlow(0)
    private fun bumpUi() { uiVersion.value += 1 }

    /** Apply Mosaik's Cupertino Liquid Glass style everywhere instead of per-network native skins. */
    fun applyMosaikEverywhere(context: Context) = prefs(context).getBoolean("apply_mosaik_everywhere", true)
    fun setApplyMosaikEverywhere(context: Context, on: Boolean) {
        prefs(context).edit().putBoolean("apply_mosaik_everywhere", on).apply()
        bumpUi()
    }

    /** Theme mode: "system", "dark", or "light". */
    fun themeMode(context: Context): String = prefs(context).getString("theme_mode", "system").orEmpty().ifEmpty { "system" }
    fun setThemeMode(context: Context, mode: String) {
        prefs(context).edit().putString("theme_mode", mode).apply()
        bumpUi()
    }

    /** Accent colour preset for the Mosaik skin ("blue", "indigo", "purple", "green", "orange", "pink", "graphite"). */
    fun accentPreset(context: Context): String = prefs(context).getString("accent_preset", "blue").orEmpty().ifEmpty { "blue" }
    fun setAccentPreset(context: Context, preset: String) {
        prefs(context).edit().putString("accent_preset", preset).apply()
        bumpUi()
    }

    /** Include Snapchat Snaps in the unified "All" tab (off by default to keep the inbox clean). */
    /** What is hidden above the chats: "notes", "stories" (Instagram), "statuses" (WhatsApp). */
    fun hidden(context: Context, what: String) = prefs(context).getBoolean("hide_$what", false)
    fun setHidden(context: Context, what: String, on: Boolean) {
        prefs(context).edit().putBoolean("hide_$what", on).apply()
        bumpUi()
    }

    /** Whether the Snapchat choices (Snaps in All, their notifications) were offered, once, after its login. */
    fun snapChoicesAsked(context: Context) = prefs(context).getBoolean("snap_choices_asked", false)
    fun setSnapChoicesAsked(context: Context) = prefs(context).edit().putBoolean("snap_choices_asked", true).apply()

    /** The Reels / For You button in the inbox header (off: the feed opens with a long press on the title). */
    fun feedButton(context: Context) = prefs(context).getBoolean("feed_button", false)
    fun setFeedButton(context: Context, on: Boolean) {
        prefs(context).edit().putBoolean("feed_button", on).apply()
        bumpUi()
    }
    fun showSnapsInAll(context: Context) = prefs(context).getBoolean("show_snaps_in_all", false)
    fun setShowSnapsInAll(context: Context, on: Boolean) {
        prefs(context).edit().putBoolean("show_snaps_in_all", on).apply()
        bumpUi()
    }

    /** Stock-like discreet notifications (e.g. Snapchat shows "New Chat" without message text). */
    /** Notifications say "New message", without Reply, while Mosaik is locked (off: as before). */
    fun notifHideLocked(context: Context) = prefs(context).getBoolean("notif_hide_locked", false)
    fun setNotifHideLocked(context: Context, on: Boolean) {
        prefs(context).edit().putBoolean("notif_hide_locked", on).apply()
        bumpUi()
    }

    fun notifStockPrivacy(context: Context) = prefs(context).getBoolean("notif_stock_privacy", true)
    fun setNotifStockPrivacy(context: Context, on: Boolean) {
        prefs(context).edit().putBoolean("notif_stock_privacy", on).apply()
        bumpUi()
    }

    /**
     * Whether incoming Snaps trigger a "New Snap" notification. Snaps turned off on the home
     * screen ("Snaps: OFF") are not notified either; turning these notifications on shows them
     * on the home screen again.
     */
    fun notifSnaps(context: Context) = prefs(context).getBoolean("notif_snaps", true) && showSnapsInAll(context)
    fun setNotifSnaps(context: Context, on: Boolean) {
        val edit = prefs(context).edit().putBoolean("notif_snaps", on)
        if (on) edit.putBoolean("show_snaps_in_all", true)
        edit.apply()
        bumpUi()
    }

    /**
     * The Snapchat save options as the engine keeps them: the engine saves in chat (new
     * messages, and a chat's history when that chat asks), so the desktop does the same.
     */
    fun pushSnapAutoSave(context: Context) {
        val p = prefs(context)
        val json = org.json.JSONObject()
            .put("older", p.getBoolean("snap_auto_save_older", false))
            .put("on", p.getBoolean("snap_auto_save", false)) // the engine checks the plan
            .put("text", p.getBoolean("snap_auto_save_text", true)).put("photos", p.getBoolean("snap_auto_save_photos", true))
            .put("videos", p.getBoolean("snap_auto_save_videos", true)).put("audio", p.getBoolean("snap_auto_save_audio", true))
            .put("snaps", p.getBoolean("snap_auto_save_snaps", false)).put("mine", p.getBoolean("snap_auto_save_mine", true))
            .toString()
        OmniApp.instance.scope.launch {
            runCatching { (OmniApp.instance.core() as? app.omnichat.engine.RustEngine)?.setSnapAutoSave(json) }
        }
    }

    /** Plus feature: automatically save Snapchat messages in chat (off by default). */
    fun snapAutoSave(context: Context) =
        prefs(context).getBoolean("snap_auto_save", false) && Premium.has(Premium.Feature.SNAP_AUTO_SAVE)
    fun setSnapAutoSave(context: Context, on: Boolean) {
        prefs(context).edit().putBoolean("snap_auto_save", on).also {
            if (!on) it.remove("snap_auto_save_older")
        }.apply()
        pushSnapAutoSave(context)
        bumpUi()
    }

    fun snapAutoSaveOlder(context: Context) = prefs(context).getBoolean("snap_auto_save_older", false)
    fun setSnapAutoSaveOlder(context: Context, on: Boolean) {
        prefs(context).edit().putBoolean("snap_auto_save_older", on).apply()
        pushSnapAutoSave(context)
        bumpUi()
    }

    fun snapAutoSaveText(context: Context) = prefs(context).getBoolean("snap_auto_save_text", true)
    fun setSnapAutoSaveText(context: Context, on: Boolean) {
        prefs(context).edit().putBoolean("snap_auto_save_text", on).apply()
        pushSnapAutoSave(context)
        bumpUi()
    }

    fun snapAutoSavePhotos(context: Context) = prefs(context).getBoolean("snap_auto_save_photos", true)
    fun setSnapAutoSavePhotos(context: Context, on: Boolean) {
        prefs(context).edit().putBoolean("snap_auto_save_photos", on).apply()
        pushSnapAutoSave(context)
        bumpUi()
    }

    fun snapAutoSaveVideos(context: Context) = prefs(context).getBoolean("snap_auto_save_videos", true)
    fun setSnapAutoSaveVideos(context: Context, on: Boolean) {
        prefs(context).edit().putBoolean("snap_auto_save_videos", on).apply()
        pushSnapAutoSave(context)
        bumpUi()
    }

    fun snapAutoSaveAudio(context: Context) = prefs(context).getBoolean("snap_auto_save_audio", true)
    fun setSnapAutoSaveAudio(context: Context, on: Boolean) {
        prefs(context).edit().putBoolean("snap_auto_save_audio", on).apply()
        pushSnapAutoSave(context)
        bumpUi()
    }

    /** Off by default because saving a Snap in chat notifies the sender. */
    fun snapAutoSaveSnaps(context: Context) = prefs(context).getBoolean("snap_auto_save_snaps", false)
    fun setSnapAutoSaveSnaps(context: Context, on: Boolean) {
        prefs(context).edit().putBoolean("snap_auto_save_snaps", on).apply()
        pushSnapAutoSave(context)
        bumpUi()
    }

    /** Also auto-save the user's own sent messages in Snapchat chats. */
    fun snapAutoSaveMine(context: Context) = prefs(context).getBoolean("snap_auto_save_mine", true)
    fun setSnapAutoSaveMine(context: Context, on: Boolean) {
        prefs(context).edit().putBoolean("snap_auto_save_mine", on).apply()
        pushSnapAutoSave(context)
        bumpUi()
    }

    /** Local custom nickname for a chat (Beeper-style "Set custom name for me"). */
    fun customChatName(context: Context, roomId: String): String =
        prefs(context).getString("chat_alias_$roomId", "").orEmpty()
    fun setCustomChatName(context: Context, roomId: String, name: String) {
        val clean = name.trim()
        prefs(context).edit().apply {
            if (clean.isEmpty()) remove("chat_alias_$roomId") else putString("chat_alias_$roomId", clean)
        }.apply()
        bumpUi()
    }

    /** Custom Spacebar network order (comma-separated network IDs). */
    fun networkOrder(context: Context): List<String> =
        prefs(context).getString("network_order", "").orEmpty().split(",").map { it.trim() }.filter { it.isNotEmpty() }
    fun setNetworkOrder(context: Context, order: List<String>) {
        prefs(context).edit().putString("network_order", order.joinToString(",")).apply()
        bumpUi()
    }

    /** Inbox sort mode: "recent" (default), "unread_first", "network". */
    fun inboxSort(context: Context): String = prefs(context).getString("inbox_sort", "recent").orEmpty().ifEmpty { "recent" }
    fun setInboxSort(context: Context, mode: String) {
        prefs(context).edit().putString("inbox_sort", mode).apply()
        bumpUi()
    }

    /** Networks hidden from "All" tab (Beeper-style Inbox Visibility rules). */
    fun hiddenFromAll(context: Context): Set<String> = prefs(context).getStringSet("hidden_from_all", emptySet()).orEmpty()
    fun setHiddenFromAll(context: Context, network: String, hidden: Boolean) {
        val next = hiddenFromAll(context).let { if (hidden) it + network else it - network }
        prefs(context).edit().putStringSet("hidden_from_all", next).apply()
        bumpUi()
    }
}

data class Caps(
    val rename: Boolean, val topic: Boolean, val avatar: Boolean, val members: Boolean, val mute: Boolean,
    val markUnread: Boolean, val block: Boolean, val delete: Boolean, val disappear: Boolean, val polls: Boolean,
    val contacts: Boolean, val searchUsers: Boolean, val startChat: Boolean, val createGroup: Boolean, val requests: Boolean,
    val sendText: Boolean?,
    /** Leaving a group on the network (WhatsApp, Telegram, Discord). */
    val leave: Boolean = false,
    /** Telegram: view once photos and videos, a group's invite link, a forum's new topics. */
    val viewOnce: Boolean = false, val inviteLink: Boolean = false, val newTopic: Boolean = false,
    /** The person of a private chat is blocked (Telegram says so). */
    val blocked: Boolean = false,
    /** Changing the caption of a photo, video or file the user sent (WhatsApp, Telegram). */
    val editCaption: Boolean = false,
    /** The network's stories are shown here (a row above its chats). */
    val stories: Boolean = false,
    /** What a chat lets the user send (room_info's caps; the engine's `room_caps`): photos and
     *  videos, any file, voice notes, stickers and GIFs, a place, a contact. */
    val sendMedia: Boolean = false, val sendFile: Boolean = false, val sendVoice: Boolean = false,
    val sendSticker: Boolean = false, val location: Boolean = false, val contact: Boolean = false,
    /** What can be done to a message: answer it, change it, react, take one's own back
     *  (for everyone), see who read it, pin it. */
    val reply: Boolean = false, val edit: Boolean = false, val react: Boolean = false, val unsend: Boolean = false,
    val msgInfo: Boolean = false, val pin: Boolean = false,
    /** Voice and video calls from this chat. */
    val call: Boolean = false, val videoCall: Boolean = false,
    /** What the network's polls allow, for the poll dialog. */
    val poll: PollLimits = PollLimits(),
    /** WhatsApp: events made and answered here, invites to the user's groups, business answers. */
    val events: Boolean = false, val groupInvite: Boolean = false, val answers: Boolean = false,
) {
    companion object {
        fun parse(o: JSONObject?, network: String = "") = Caps(
            o?.optBoolean("rename") == true, o?.optBoolean("topic") == true, o?.optBoolean("avatar") == true,
            o?.optBoolean("members") == true, o?.optBoolean("mute") == true, o?.optBoolean("mark_unread") == true,
            o?.optBoolean("block") == true, o?.optBoolean("delete") == true, o?.optBoolean("disappear") == true,
            o?.optBoolean("polls") == true, o?.optBoolean("contacts") == true, o?.optBoolean("search_users") == true,
            o?.optBoolean("start_chat") == true, o?.optBoolean("create_group") == true, o?.optBoolean("message_requests") == true,
            o?.takeIf { it.has("send_text") }?.optBoolean("send_text"),
            o?.optBoolean("leave") == true,
            o?.optBoolean("view_once") == true, o?.optBoolean("invite_link") == true, o?.optBoolean("new_topic") == true,
            o?.optBoolean("blocked") == true,
            o?.optBoolean("edit_caption") == true,
            o?.optBoolean("stories") == true,
            o?.optBoolean("send_media") == true, o?.optBoolean("send_file") == true, o?.optBoolean("send_voice") == true,
            o?.optBoolean("send_sticker") == true, o?.optBoolean("location") == true, o?.optBoolean("contact") == true,
            o?.optBoolean("reply") == true, o?.optBoolean("edit") == true, o?.optBoolean("react") == true, o?.optBoolean("unsend") == true,
            o?.optBoolean("msg_info") == true, o?.optBoolean("pin") == true,
            o?.optBoolean("call") == true, o?.optBoolean("video_call") == true,
            PollLimits.parse(o?.optJSONObject("poll"), network),
            o?.optBoolean("events") == true, o?.optBoolean("group_invite") == true, o?.optBoolean("answers") == true,
        )
    }
}

data class Member(val userId: String, val name: String, val avatar: String, val membership: String, val me: Boolean, val identifiers: List<String>) {
    companion object {
        fun parse(o: JSONObject) = Member(
            o.getString("user_id"), o.optString("name"), o.optString("avatar"), o.optString("membership"), o.optBoolean("me"),
            o.optJSONArray("identifiers").let { a -> if (a == null) emptyList() else (0 until a.length()).map { a.getString(it) } },
        )
    }
}

data class RoomInfo(
    val id: String, val network: String, val name: String, val topic: String, val avatar: String, val isDm: Boolean,
    val muted: Boolean, val community: String, val communityId: String, val disappearMs: Long,
    val members: List<Member>, val other: Member?, val children: List<Room>, val caps: Caps,
    /** Blocked from here: the chat's info offers to unblock. */
    val blocked: Boolean = false,
    /** The chat's mute: 0 not muted, -1 always, else when it ends (ms). */
    val mutedUntil: Long = 0,
) {
    companion object {
        fun parse(o: JSONObject) = RoomInfo(
            o.getString("id"), o.optString("network"), o.optString("name"), o.optString("topic"), o.optString("avatar"),
            o.optBoolean("is_dm"), o.optBoolean("muted"), o.optString("community"), o.optString("community_id"),
            o.optLong("disappear_ms"),
            o.optJSONArray("members").let { a -> if (a == null) emptyList() else (0 until a.length()).map { Member.parse(a.getJSONObject(it)) } },
            o.optJSONObject("other")?.let { Member.parse(it) },
            o.optJSONArray("children").let { a ->
                if (a == null) emptyList() else (0 until a.length()).map {
                    val c = a.getJSONObject(it)
                    Room(c.getString("id"), c.optString("network"), c.optString("name"), c.optString("avatar"), c.optBoolean("is_dm"),
                        c.optLong("last_ts"), 0, false, false, "", "", false, false, false)
                }
            },
            Caps.parse(o.optJSONObject("caps"), o.optString("network")),
            o.optBoolean("blocked"),
            o.optLong("muted_until"),
        )
    }
}

/** A contact or search result; [id] is the network's user ID, used to start chats and groups. */
data class Contact(val id: String, val name: String, val avatar: String, val identifiers: List<String>, val mxid: String, val dmRoom: String) {
    companion object {
        fun parse(o: JSONObject) = Contact(
            o.optString("id"), o.optString("name"), o.optString("avatar_url"),
            o.optJSONArray("identifiers").let { a -> if (a == null) emptyList() else (0 until a.length()).map { a.getString(it) } },
            o.optString("mxid"), o.optString("dm_room_mxid"),
        )
    }
}

data class IgProfile(
    val id: String, val username: String, val fullName: String, val biography: String, val externalUrl: String,
    val links: List<String>, val category: String, val followers: Long, val following: Long, val posts: Long,
    val private: Boolean, val verified: Boolean, val picHd: String, val followedByViewer: Boolean, val followsViewer: Boolean,
    val mutual: Long = 0, val hasStory: Boolean = false,
    /** Number of reels; -1 when Instagram did not say. */
    val reels: Long = -1,
    /** Asked to follow this private account, not accepted yet. */
    val requestedByViewer: Boolean = false,
    /** "instagram", or "tiktok": then its secUid, its likes, and whether it is the user's own. */
    val network: String = "instagram", val secUid: String = "", val likes: Long = 0, val me: Boolean = false,
) {
    companion object {
        fun parse(o: JSONObject) = IgProfile(
            o.optString("id"), o.optString("username"), o.optString("full_name"), o.optString("biography"), o.optString("external_url"),
            o.optJSONArray("links").let { a -> if (a == null) emptyList() else (0 until a.length()).map { a.getString(it) } },
            o.optString("category"), o.optLong("followers"), o.optLong("following"), o.optLong("posts"),
            o.optBoolean("private"), o.optBoolean("verified"), o.optString("pic_hd"),
            o.optBoolean("followed_by_viewer"), o.optBoolean("follows_viewer"),
            o.optLong("mutual"), o.optBoolean("has_story"), o.optLong("reels", -1), o.optBoolean("requested_by_viewer"),
            o.optString("network").ifEmpty { "instagram" }, o.optString("sec_uid"), o.optLong("likes"), o.optBoolean("me"),
        )
    }
}

data class IgUser(val id: String, val username: String, val fullName: String, val pic: String, val verified: Boolean, val private: Boolean) {
    companion object {
        fun parse(o: JSONObject) = IgUser(
            o.optString("id"), o.optString("username"), o.optString("full_name"), o.optString("pic"),
            o.optBoolean("verified"), o.optBoolean("private"),
        )
    }
}

/** How the user stands with someone on Instagram: following them, asked to (a private
 *  account), and whether they follow the user (not known from a list page). */
data class IgFollowState(val following: Boolean, val requested: Boolean, val followedBy: Boolean = false) {
    companion object {
        fun parse(o: JSONObject) = IgFollowState(o.optBoolean("following"), o.optBoolean("requested"), o.optBoolean("followed_by"))
    }
}

/** The engine's batch of unfollows (engine_ig_unfollow.rs). */
data class IgUnfollowBatch(
    val state: String, val total: Int, val done: List<String>, val left: Int, val nextAt: Long,
    val stop: String, val error: String, val hour: Int, val day: Int, val hourCap: Int, val dayCap: Int, val coolUntil: Long,
) {
    val active get() = state == "running" || state == "waiting" || state == "paused"
    companion object {
        fun parse(o: JSONObject) = IgUnfollowBatch(
            o.optString("state", "idle"), o.optInt("total"), o.optJSONArray("done")?.let { a -> List(a.length()) { a.optString(it) } } ?: emptyList(),
            o.optInt("left"), o.optLong("next_at"), o.optString("stop"), o.optString("error"),
            o.optInt("hour"), o.optInt("day"), o.optInt("hour_cap"), o.optInt("day_cap"), o.optLong("cool_until"),
        )
    }
}

data class IgRequest(
    val threadId: String, val title: String, val group: Boolean, val hidden: Boolean,
    val users: List<IgUser>, val preview: String, val ts: Long,
) {
    companion object {
        fun parse(o: JSONObject) = IgRequest(
            o.optString("thread_id"), o.optString("title"), o.optBoolean("group"), o.optBoolean("hidden"),
            o.optJSONArray("users").objects().map { IgUser.parse(it) }, o.optString("preview"), o.optLong("ts"),
        )
    }
}

data class IgNote(
    val id: String, val userId: String, val username: String, val name: String, val pic: String, val text: String, val ts: Long, val mine: Boolean,
    val song: String = "", val artist: String = "", val audio: String = "", val cover: String = "", val startMs: Long = 0,
) {
    companion object {
        fun parse(o: JSONObject) = IgNote(
            o.optString("id"), o.optString("user_id"), o.optString("username"), o.optString("name"), o.optString("pic"),
            o.optString("text"), o.optLong("ts"), o.optBoolean("mine"),
            o.optString("song"), o.optString("artist"), o.optString("audio"), o.optString("cover"), o.optLong("start_ms"),
        )
    }
}

/** One photo or video; [w] and [h] are its size in pixels (0 when unknown). */
data class IgMedia(val kind: String, val image: String, val video: String, val thumb: String = "", val w: Int = 0, val h: Int = 0) {
    /** Width over height, for laying it out before it loads. */
    val ratio: Float get() = if (w > 0 && h > 0) w.toFloat() / h else 4f / 5f

    companion object {
        fun parse(o: JSONObject) = IgMedia(
            o.optString("kind"), o.optString("image"), o.optString("video"),
            o.optString("thumb").ifEmpty { o.optString("image") }, o.optInt("w"), o.optInt("h"),
        )
    }
}

data class IgPost(
    val id: String, val code: String, val url: String, val kind: String, val image: String, val video: String,
    val caption: String, val likes: Long, val comments: Long, val ts: Long, val pinned: Boolean, val carousel: List<IgMedia>,
    val thumb: String = image, val w: Int = 0, val h: Int = 0, val plays: Long = 0, val countsHidden: Boolean = false,
    val owner: String = "", val ownerPic: String = "", val liked: Boolean = false,
    /** Only the tile is known (Reels and Tagged tabs): read it in full with [Repo.igMedia] to view it. */
    val partial: Boolean = false,
    val reposts: Long = 0, val repostId: String = "", val commentsOff: Boolean = false,
    /** The song or original audio on it, as the app shows it under the author. */
    val music: IgMusic? = null,
    /** "instagram", or "tiktok" for a video of TikTok's feed (its actions go through [TikTokPage]). */
    val network: String = "instagram",
    /** TikTok: the author's secUid (a favourite names it), whether it is in the favourites, how many. */
    val authorSecUid: String = "", val saved: Boolean = false, val saves: Long = 0,
) {
    /** Every photo or video of the post, in order. */
    val media: List<IgMedia> get() = carousel.ifEmpty { listOf(IgMedia(if (video.isNotEmpty()) "video" else "image", image, video, thumb, w, h)) }

    companion object {
        fun parse(o: JSONObject) = IgPost(
            o.optString("id"), o.optString("code"), o.optString("url"), o.optString("kind"), o.optString("image"), o.optString("video"),
            o.optString("caption"), o.optLong("likes"), o.optLong("comments"), o.optLong("ts"), o.optBoolean("pinned"),
            o.optJSONArray("carousel").objects().map { IgMedia.parse(it) },
            o.optString("thumb").ifEmpty { o.optString("image") }, o.optInt("w"), o.optInt("h"), o.optLong("plays"),
            o.optBoolean("counts_hidden"), o.optString("owner"), o.optString("owner_pic"), o.optBoolean("liked"), o.optBoolean("partial"),
            o.optLong("reposts"), o.optString("repost_id"), o.optBoolean("comments_off"),
            o.optJSONObject("music")?.let { IgMusic.parse(it) },
            o.optString("network").ifEmpty { "instagram" }, o.optString("author_sec_uid"), o.optBoolean("saved"), o.optLong("saves"),
        )
    }
}

/** A song or someone's original audio on Instagram: what it is, and its page's IDs. */
data class IgMusic(
    val id: String, val assetId: String, val title: String, val artist: String, val cover: String, val audio: String,
    val durationMs: Long, val original: Boolean, val startMs: Long = 0, val snippetMs: Long = 0,
    val network: String = "instagram",
) {
    /** "Artist · Title", or "username · Original audio", as under a reel. */
    val label: String get() = listOf(artist, title).filter { it.isNotEmpty() }.joinToString(" · ")

    fun toJson(): JSONObject = JSONObject().put("id", id).put("asset_id", assetId).put("title", title).put("artist", artist)
        .put("cover", cover).put("audio", audio).put("duration_ms", durationMs).put("original", original).put("network", network)

    companion object {
        fun parse(o: JSONObject): IgMusic? = IgMusic(
            o.optString("id"), o.optString("asset_id"), o.optString("title"), o.optString("artist"), o.optString("cover"),
            o.optString("audio"), o.optLong("duration_ms"), o.optBoolean("original"), o.optLong("start_ms"), o.optLong("snippet_ms"),
            o.optString("network").ifEmpty { "instagram" },
        ).takeIf { it.id.isNotEmpty() }
    }
}

/** A TikTok account found by a search: its IDs, username, name, picture, followers, whether the user follows it. */
data class TtUserRow(val id: String, val secUid: String, val username: String, val name: String, val pic: String, val verified: Boolean, val followers: Long, val following: Boolean) {
    companion object {
        fun parse(o: JSONObject) = TtUserRow(
            o.optString("id"), o.optString("sec_uid"), o.optString("username"), o.optString("full_name"), o.optString("pic"),
            o.optBoolean("verified"), o.optLong("followers"), o.optBoolean("following"),
        )
    }
}

/** Someone in a list of people (who liked a post): ID, username, name, picture. */
data class IgUserRow(val id: String, val username: String, val name: String, val pic: String, val verified: Boolean, val following: Boolean) {
    companion object {
        fun parse(o: JSONObject) = IgUserRow(o.optString("id"), o.optString("username"), o.optString("name"), o.optString("pic"), o.optBoolean("verified"), o.optBoolean("following"))
    }
}

/** A comment on an Instagram post (or a reply to one, [parent] set). */
data class IgComment(
    val id: String, val user: String, val userId: String, val pic: String, val verified: Boolean, val text: String,
    val ts: Long, val likes: Long, val liked: Boolean, val replies: Long, val parent: String, val pinned: Boolean,
    val mine: Boolean, val gif: String,
) {
    companion object {
        fun parse(o: JSONObject) = IgComment(
            o.optString("id"), o.optString("user"), o.optString("user_id"), o.optString("pic"), o.optBoolean("verified"),
            o.optString("text"), o.optLong("ts"), o.optLong("likes"), o.optBoolean("liked"), o.optLong("replies"),
            o.optString("parent"), o.optBoolean("pinned"), o.optBoolean("mine"), o.optString("gif"),
        )
    }
}

data class IgHighlight(val id: String, val title: String, val cover: String)
