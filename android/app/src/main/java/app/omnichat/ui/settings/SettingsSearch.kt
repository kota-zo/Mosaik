package app.omnichat.ui.settings

import android.content.Context
import app.omnichat.Networks
import app.omnichat.incomingCallNetworks
import app.omnichat.tr
import java.text.Normalizer

/** One setting the search finds: its name, what it does, and the page (or screen) it is on. */
internal class SettingEntry(val title: String, val text: String, val where: String, val keywords: String = "", val open: () -> Unit)

/** The title of each page, as its header and the search results show it. */
internal fun pageTitle(page: String): String = when (page) {
    SettingsPages.NOTIFICATIONS -> tr("Notifications & calls")
    SettingsPages.FOCUS -> tr("Focus modes")
    SettingsPages.PRIVACY -> tr("Privacy")
    SettingsPages.CHATS -> tr("Chats & appearance")
    SettingsPages.MESSAGES -> tr("Messages & tools")
    SettingsPages.STORAGE -> tr("Storage & data")
    SettingsPages.HELP -> tr("Help & about")
    SettingsPages.DEVICES -> tr("Connected devices")
    SettingsPages.MORE_NETWORKS -> tr("More networks")
    SettingsPages.LABS -> tr("Labs")
    else -> SettingsPages.networkOf(page)?.let { Networks.name(it) } ?: tr("Settings")
}

/**
 * Every setting, for the search field. The names are the rows' own, so a result reads as the
 * row it leads to. Network settings are listed for the networks connected.
 */
internal fun settingsIndex(context: Context, connected: Set<String>, nav: SettingsNav): List<SettingEntry> {
    val out = mutableListOf<SettingEntry>()
    fun add(page: String, title: String, text: String, keywords: String = "") =
        out.add(SettingEntry(title, text, pageTitle(page), keywords) { nav.openPage(page) })

    add(SettingsPages.DEVICES, tr("Connect a computer"), tr("Your accounts on the computer too, from one code"), "pc computer desktop pair link qr ordinateur")
    out.add(SettingEntry(tr("Accounts"), tr("Connect, turn off or log out of your networks"), tr("Settings"), "login logout add") { nav.openAccounts() })
    out.add(SettingEntry(tr("What's new"), tr("The latest changes in Mosaik"), tr("About"), "news changelog update version") { app.omnichat.ui.WhatsNew.show() })
    out.add(SettingEntry(tr("Mosaik Plus & Premium"), tr("Plans, billing & cancellation"), tr("Settings"), "subscription plan premium plus") { nav.openPremium() })

    val n = SettingsPages.NOTIFICATIONS
    add(n, tr("Reaction notifications"), tr("When someone reacts to your messages (each chat can turn them off)"))
    add(n, tr("Read voice messages in notifications"), tr("Their words, transcribed on this phone (Android Auto reads them)"), "transcription")
    add(n, tr("Hide messages while locked"), tr("While Mosaik is locked (app lock), notifications say \"New message\", without Reply. Locked chats always do."), "lock screen private hidden")
    add(n, tr("Background notifications"), tr("Keep Mosaik allowed to run in the background"), "battery")
    add(n, tr("Sounds and notification channels"), tr("Android's settings for Mosaik's notifications"), "sound vibration")
    add(n, tr("Record calls automatically"), tr("Saved in Recordings/Mosaik. Check that recording a call is allowed where you live."))
    if (android.os.Build.VERSION.SDK_INT >= 34) add(n, tr("Calls full screen"), tr("Incoming calls show over the lock screen"))
    add(SettingsPages.FOCUS, tr("Focus modes"), tr("Quiet notifications, except from the people you choose"), "do not disturb dnd work home sleep concentration")

    val p = SettingsPages.PRIVACY
    add(p, tr("Ghost mode"), tr("Read, type and watch without others knowing"), "invisible")
    add(p, tr("Full ghost mode"), tr("All of its parts at once"), "ghost all invisible")
    add(p, tr("Hide read receipts"), tr("No \"Seen\" sent; chats stay unread here too"), "seen read opened ghost")
    add(p, tr("Hide typing"), tr("No \"typing…\" on WhatsApp, Discord, Snapchat"), "ghost")
    add(p, tr("Hide online"), tr("WhatsApp; you then don't see others online"), "last seen ghost")
    add(p, tr("Watch stories unseen"), tr("Instagram stories and WhatsApp statuses"), "ghost viewers")
    add(p, tr("Open Snaps & view-once unseen"), tr("The sender isn't told, however often you open them"), "ghost view once")
    add(p, tr("Lock Mosaik"), tr("Ask for your fingerprint, face or screen lock to open Mosaik."), "pin password biometric")
    add(p, tr("Hide chats in recent apps"), tr("The app switcher shows a blank screen, and screenshots are blocked."), "screenshot")
    add(p, tr("Link previews"), tr("Made for the links you send"), "preview url tracking")
    add(p, tr("Extra Privacy"), tr("Trackers, metadata, locked chats, clean-up"))

    val c = SettingsPages.CHATS
    add(c, tr("Apply Mosaik style everywhere"), tr("Use our unified Liquid Glass look on every network instead of native skins"), "skin look")
    add(c, tr("Theme"), tr("System, dark or light"), "dark mode night")
    add(c, tr("Accent colour"), tr("The colour of buttons and your messages"), "color")
    add(c, tr("Background of all chats"), tr("A photo, colours, or each chat's own theme"), "wallpaper")
    add(c, tr("Language"), app.omnichat.I18n.languageName(app.omnichat.I18n.chosen(context)))
    add(c, tr("Customise Spacebar"), tr("Reorder networks in the floating dock"), "order dock")
    if ("instagram" in connected || "tiktok" in connected) add(c, tr("Reels and For You button"), tr("Off, the feed stays out of the way: a long press on the title opens it"), "feed")

    val m = SettingsPages.MESSAGES
    add(m, tr("Folders"), tr("Chats of every network sorted, one message to a whole folder"))
    add(m, tr("Work"), tr("Clients, group messages, quick replies, away message, statistics"))
    add(m, tr("Scheduled messages"), tr("Messages waiting to be sent"), "send later")
    add(m, tr("Reminders"), tr("Messages you asked to be reminded of"))
    add(m, tr("Voice message transcription"), tr("On this phone only; choose a model"), "speech text")
    add(m, tr("Starred messages"), tr("Messages you kept, from every chat"), "saved favourite")

    val s = SettingsPages.STORAGE
    add(s, tr("Storage"), tr("What Mosaik takes on this phone"), "space size")
    add(s, tr("Media auto-download"), tr("Voice messages always download. Other media shows its size: a tap downloads it. With Android's Data Saver on, only voice messages download on mobile data."), "media auto download automatic photos videos audio documents files data")
    add(s, tr("When using mobile data"), tr("Media auto-download"), "media auto download cellular 4g 5g photos videos audio documents")
    add(s, tr("When connected on Wi-Fi"), tr("Media auto-download"), "media auto download wifi wlan photos videos audio documents")
    add(s, tr("When roaming"), tr("Media auto-download"), "media auto download roaming abroad travel photos videos audio documents")
    add(s, tr("Empty the cache"), tr("Emptying the cache removes only copies that can be made again: no message, no photo you received."))

    val l = SettingsPages.LABS
    add(l, tr("Labs"), tr("Features being tested"), "beta experimental test")
    add(l, tr("Experimental networks"), tr("Show more networks (Discord, Slack, LINE, Teams…). They are less tested."), "beta more networks")
    add(l, tr("Restore Messenger chats with your PIN"), tr("At login, your Messenger PIN brings back older encrypted chats. Wrong tries may lock the backup."), "backup pin encrypted facebook")
    add(l, tr("Log in to Instagram as its Android app"), tr("Your Instagram account runs the way Instagram's Android app does. For now only messages: reading them, and sending texts."), "instagram native android login")

    val h = SettingsPages.HELP
    add(h, tr("Report a problem"), tr("Save it as a file or send it to us, with the app's logs"), "bug")
    add(h, tr("Suggest an idea"), tr("A feature or a network you'd like in Mosaik"))
    if (app.omnichat.ui.communityUrl.isNotEmpty()) add(h, tr("Mosaik community"), tr("Talk with other users and follow what's coming, on Discord"))
    add(h, tr("Re-run setup assistant"), tr("Replay the welcome pages and the appearance choices"), "onboarding welcome")
    add(h, tr("About Mosaik"), tr("Version, updates, licences, privacy"))

    for (net in connected) {
        val page = SettingsPages.network(net)
        val name = Networks.name(net)
        add(page, name, tr("Your account and this network's own settings"))
        if (net in profileNetworks) add(page, tr("Your %1\$s profile", name), tr("Name, photo and bio"))
        if (net in incomingCallNetworks) add(page, tr("%1\$s calls", name), tr("Ring in Mosaik"))
        when (net) {
            "instagram" -> {
                add(page, tr("Instagram notes"), tr("The row of notes above Instagram's chats"))
                add(page, tr("Instagram stories"), tr("The row of stories above Instagram's chats"))
            }
            "whatsapp" -> add(page, tr("WhatsApp statuses and notes"), tr("The row above WhatsApp's chats"))
            "snapchat" -> {
                add(page, tr("Show Snaps in All"), tr("Hidden by default to keep your main inbox clean"))
                add(page, tr("Snap notifications"), tr("Shows \"New Snap\" when a Snap arrives"))
                add(page, tr("Discreet notifications"), tr("Snapchat shows \"New Chat\" without revealing message text"))
                add(page, tr("Auto-save Snapchat messages"), tr("Saved in the chat as they arrive, by kind"), "keep")
                add(page, tr("Snapchat stories"), tr("The row of stories above Snapchat's chats"))
            }
            "sms" -> add(page, tr("Use Mosaik as your SMS app"), tr("Mosaik then notifies your SMS, marks them read on the phone and can write to groups. Your SMS stay on the phone."), "default")
        }
    }
    return out
}

/** Lower case, without accents: "Thème" is found by "theme". */
private fun fold(s: String): String =
    Normalizer.normalize(s.lowercase(), Normalizer.Form.NFD).replace(Regex("\\p{Mn}+"), "")

/** The entries holding every word of the query, those whose name matches first. */
internal fun searchSettings(entries: List<SettingEntry>, query: String): List<SettingEntry> {
    val words = fold(query).split(Regex("\\s+")).filter { it.isNotEmpty() }
    if (words.isEmpty()) return emptyList()
    return entries
        .filter { e -> val hay = fold(e.title + " " + e.text + " " + e.where + " " + e.keywords); words.all { it in hay } }
        .sortedBy { e -> if (words.all { it in fold(e.title) }) 0 else 1 }
}

/** The networks whose profile can be shown here (the others say it can't, so no row leads there). */
internal val profileNetworks = setOf("whatsapp", "instagram", "telegram", "discord", "tiktok")
