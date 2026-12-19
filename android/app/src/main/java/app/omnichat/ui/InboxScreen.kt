package app.omnichat.ui

import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.PhotoCamera
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.asPaddingValues
import app.omnichat.Referral
import app.omnichat.Analytics
import app.omnichat.tr
import app.omnichat.shown
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.FastOutLinearInEasing
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ExitToApp
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Reply
import androidx.compose.material.icons.automirrored.filled.ViewList
import androidx.compose.material.icons.filled.AccountCircle
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.AddCircleOutline
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.DoneAll
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.Campaign
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.outlined.RadioButtonUnchecked
import androidx.compose.material.icons.filled.Groups
import androidx.compose.material.icons.filled.LowPriority
import androidx.compose.material.icons.filled.MarkChatRead
import androidx.compose.material.icons.filled.MarkChatUnread
import androidx.compose.material.icons.filled.NotificationsActive
import androidx.compose.material.icons.filled.NotificationsOff
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material.icons.filled.Unarchive
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material.icons.outlined.MarkunreadMailbox
import androidx.compose.material.icons.outlined.PhotoCamera
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.focus.focusRequester
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.draw.clip
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.omnichat.BatteryGuide
import app.omnichat.Focus
import app.omnichat.DirectShare
import app.omnichat.Drafts
import app.omnichat.FolderStore
import app.omnichat.GitHubRelease
import app.omnichat.GitHubUpdater
import app.omnichat.Networks
import app.omnichat.OmniApp
import app.omnichat.IgReconnect
import app.omnichat.Prefs
import app.omnichat.Repo
import app.omnichat.Room
import app.omnichat.SnoozeStore
import app.omnichat.UpdateDialog
import kotlinx.coroutines.FlowPreview
import app.omnichat.batched
import app.omnichat.SearchHit
import androidx.compose.material3.TextField
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.DropdownMenu
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.AddBox
import androidx.compose.material.icons.filled.Slideshow
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.filled.Inbox
import androidx.compose.material.icons.filled.FilterList
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Archive
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.activity.compose.BackHandler
import app.omnichat.StatusGroup
import androidx.compose.runtime.rememberCoroutineScope
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.delay
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.filter

/**
 * What the inbox shows, kept while another screen is on top: coming back (a back gesture
 * drags the inbox in) shows it as it was at once, at the same place, instead of an empty
 * list that fills in and moves while the finger is still on the screen.
 */
internal object InboxMemory {
    /** Unread messages of a chat, as the list last showed them. */
    fun unreadOf(roomId: String): Int = rooms.value?.firstOrNull { it.id == roomId }?.unread ?: 0
    val rooms = mutableStateOf<List<Room>?>(null)
    /** The networks with an account turned on, as last read: kept, so that coming back to the
     *  list never shows a turned-off account's chats for a moment before hiding them. */
    val connected = mutableStateOf<List<String>?>(null)
    val networkRooms = mutableStateMapOf<String, List<Room>>()
    val archived = mutableStateOf<List<Room>?>(null)
    /** Communities and Discord servers opened in the list: still open back from a chat, so
     *  the list comes back at the same place. */
    val expanded = mutableStateMapOf<String, Boolean>()
    val problems = mutableStateOf<List<Pair<String, String>>>(emptyList())
    val statuses = mutableStateOf<List<StatusGroup>>(emptyList())
    val igStories = mutableStateOf<List<StatusGroup>>(emptyList())
    /** Snapchat friends' stories (read when Snapchat's view opens; empty while they are off). */
    val snapStories = mutableStateOf<List<StatusGroup>>(emptyList())
    /** The Snapchat account whose stories are on screen ("" for the first or all). */
    val snapShown = mutableStateOf("")
    /** Each Snapchat account's stories as last read: shown at once when the account is picked
     *  again, then read afresh. */
    val snapByAccount = mutableMapOf<String, List<StatusGroup>>()
    val igNotes = mutableStateOf<List<app.omnichat.IgNote>>(emptyList())
    val igRequests = mutableStateOf<List<app.omnichat.IgRequest>>(emptyList())
    val igUsername = mutableStateOf("")
    val igMyPic = mutableStateOf("")
    val igFollowRequests = mutableStateOf<List<app.omnichat.IgUser>>(emptyList())
    val ghost = mutableStateOf(false)
    /** Each network's accounts (a network can have several). */
    val logins = mutableStateOf<Map<String, List<app.omnichat.Login>>>(emptyMap())
    /** When Instagram's stories and notes were last read (they are read again after a minute). */
    var igReadAt = 0L
    /** Whether the stories were last read without an error (else read again once online). */
    var igStoriesOk = false
    /** Same for the notes: a failed read (account not online yet) is tried again. */
    var igNotesOk = false
    /** The Instagram account whose stories and notes are on screen ("" for the first or all). */
    val igShown = mutableStateOf("")
    /** Each Instagram account's stories, notes and profile as last read: shown at once when
     *  the account is picked again, then read afresh. */
    val igByAccount = mutableMapOf<String, IgView>()

    /** A network's default account changed: what was read for "no account chosen" (the
     *  former default's stories, notes, profile) is dropped and read again. */
    fun defaultChanged(network: String) {
        when (network) {
            "instagram" -> { igByAccount.remove(""); igStoriesOk = false; igNotesOk = false; igReadAt = 0L }
            "snapchat" -> snapByAccount.remove("")
        }
    }
}

data class IgView(
    val stories: List<StatusGroup>,
    val notes: List<app.omnichat.IgNote>,
    val requests: List<app.omnichat.IgRequest>,
    val followRequests: List<app.omnichat.IgUser>,
    val username: String,
    val pic: String,
)

@OptIn(ExperimentalMaterial3Api::class, FlowPreview::class)
@Composable
fun InboxScreen(repo: Repo, openInvite: () -> Unit = {}, openRoom: (String) -> Unit, openSettings: () -> Unit, openAccounts: () -> Unit, newChat: (network: String) -> Unit = {}, openList: (ChatList, String, String) -> Unit = { _, _, _ -> }, openFolders: () -> Unit = {}, openBroadcast: (List<String>) -> Unit = {}, reconnect: (network: String, flow: String) -> Unit = { _, _ -> }) {
    var rooms by InboxMemory.rooms
    var reloadInbox by remember { androidx.compose.runtime.mutableIntStateOf(0) }
    var accountsUnavailable by remember { mutableStateOf(false) }
    // Snaps opened from Snapchat's list play here, above the list.
    SnapListPlayer(repo, openRoom)
    // The "app" on screen: "" is Omnichat's own inbox (all networks, messages only); a
    // network ID shows that network the way its own app does.
    var app by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf("") }
    var logins by InboxMemory.logins
    // In a network's view with several accounts: the one shown ("" for all of them).
    var appAccount by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf("") }
    var chip by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf(Chip.ALL) }
    // The networks with an account that is turned on (null until read): only theirs are shown.
    var connected by InboxMemory.connected
    // Inviting friends, suggested at the moments that matter (see Referral.suggestionMoment).
    var inviteTip by remember { mutableStateOf<Referral.Moment?>(null) }
    val referral by Referral.state.collectAsState()
    val refContext = LocalContext.current
    LaunchedEffect(connected, referral.ok, referral.until) {
        val n = connected?.size ?: return@LaunchedEffect
        if (inviteTip != null) return@LaunchedEffect
        Referral.load()
        delay(5000) // not as the inbox opens, nor with the plans offer (shown at 4 s); problems known first
        if (Upsell.asked.value != null) return@LaunchedEffect
        val moment = Referral.suggestionMoment(refContext, n, InboxMemory.problems.value.isNotEmpty()) ?: return@LaunchedEffect
        inviteTip = moment
        Referral.suggested(refContext, moment, n)
        Analytics.track("upsell_shown", "invite_" + moment.key)
    }
    // Accounts the network signed out, or that can't connect: shown above the chats.
    var problems by InboxMemory.problems
    var statuses by InboxMemory.statuses
    var igStories by InboxMemory.igStories
    var snapStories by InboxMemory.snapStories
    var snapShown by InboxMemory.snapShown
    var igNotes by InboxMemory.igNotes
    var igRequests by InboxMemory.igRequests
    var igUsername by InboxMemory.igUsername
    var igMyPic by InboxMemory.igMyPic
    var showRequests by remember { mutableStateOf(false) }
    var igFollowRequests by InboxMemory.igFollowRequests
    var igShown by InboxMemory.igShown
    var showFollowRequests by remember { mutableStateOf(false) }
    var reelsFeed by remember { mutableStateOf<IgFeed?>(null) }
    var ttFeed by remember { mutableStateOf(false) }
    var publishing by remember { mutableStateOf(false) }
    // The stories shown in the viewer, frozen while it is open.
    var viewing by remember { mutableStateOf<Pair<List<StatusGroup>, Int>?>(null) }
    // A story being written ("" from the unified inbox, else the network whose stories row it came from).
    var composing by remember { mutableStateOf<String?>(null) }
    val expanded = InboxMemory.expanded
    val scope = rememberCoroutineScope()
    var searching by remember { mutableStateOf(false) }
    val listState = androidx.compose.foundation.lazy.rememberLazyListState()
    var query by remember { mutableStateOf("") }
    var searchFilter by remember { mutableStateOf("all") }
    val searchNet = app.ifEmpty { searchFilter.takeIf { it in connected.orEmpty() }.orEmpty() }
    val searchLogin = if (app.isEmpty()) "" else appAccount
    val linksOnly = searchFilter == "links"
    var hits by remember(searchNet, searchLogin, linksOnly) { mutableStateOf<List<SearchHit>>(emptyList()) }
    // The query the results (or the error) answer: until the search for what is typed now has
    // answered, neither the emptiness nor the error shown is that query's.
    var searched by remember(searchNet, searchLogin, linksOnly) { mutableStateOf("") }
    var searchError by remember(searchNet, searchLogin, linksOnly) { mutableStateOf<String?>(null) }
    val context = LocalContext.current
    val draftVer by Drafts.version.collectAsState()
    val snoozeVer by SnoozeStore.version.collectAsState()
    val folderVer by FolderStore.version.collectAsState()
    val uiVer by Prefs.uiVersion.collectAsState()
    val showSnapsInAll = remember(uiVer) { Prefs.showSnapsInAll(context) }
    val hideNotes = remember(uiVer) { Prefs.hidden(context, "notes") }
    val hideStories = remember(uiVer) { Prefs.hidden(context, "stories") }
    val hideSnapStories = remember(uiVer) { Prefs.hidden(context, "snap_stories") }
    val hideStatuses = remember(uiVer) { Prefs.hidden(context, "statuses") }
    // Read once, out of the way, so the archived chats open with their list already there.
    LaunchedEffect(Unit) {
        delay(2500)
        if (InboxMemory.archived.value == null) InboxMemory.archived.value = runCatching { repo.rooms(archived = true) }.getOrNull()
    }
    val customOrder = remember(uiVer) { Prefs.networkOrder(context) }
    val inboxSort = remember(uiVer) { Prefs.inboxSort(context) }
    val hiddenFromAll = remember(uiVer) { Prefs.hiddenFromAll(context) }
    var showFilterSheet by remember { mutableStateOf(false) }
    val drafts = remember(draftVer) { Drafts.all(context) }
    val snoozed = remember(snoozeVer, rooms) { SnoozeStore.activeRooms(context) }
    val folders = remember(folderVer) { FolderStore.folders(context) }
    val lowPriority = remember(folderVer) { FolderStore.lowPriorityRooms(context) }
    var selectedFolder by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf<String?>(null) }
    var folderDialogRoom by remember { mutableStateOf<Room?>(null) }
    var renameDialogRoom by remember { mutableStateOf<Room?>(null) }
    var newFolderDialog by remember { mutableStateOf(false) }
    // Several chats chosen at once (from a chat's menu), and what to do with them.
    var selected by remember { mutableStateOf<Set<String>>(emptySet()) }
    var folderPick by remember { mutableStateOf(false) }
    androidx.activity.compose.BackHandler(enabled = selected.isNotEmpty()) { selected = emptySet() }
    var updateRelease by remember { mutableStateOf<GitHubRelease?>(null) }
    var showUpdateDialog by remember { mutableStateOf(false) }
    var batteryTipDismissed by remember { mutableStateOf(BatteryGuide.dismissed(context) || BatteryGuide.isIgnoringOptimizations(context)) }
    // WhatsApp accounts whose phone has been offline for 12 days (WhatsApp unlinks them at about
    // 14): a discreet note, closed once for that stretch of silence.
    var phoneNotesClosed by remember { mutableStateOf(PhoneNote.closed(context)) }
    var ghost by InboxMemory.ghost
    // The focus mode on, shown in the header (schedules turn modes on and off: read each minute).
    val focusVer by Focus.version.collectAsState()
    var focusTick by remember { mutableStateOf(0) }
    LaunchedEffect(Unit) { while (true) { kotlinx.coroutines.delay(60_000); focusTick++ } }
    val focusOn = remember(focusVer, focusTick) { Focus.active(context) }
    // Instagram accounts on the web client: invited to reconnect as the app, then made to once
    // the deadline has passed (IgReconnect). Looked at again each minute.
    var igInviteVer by remember { mutableStateOf(0) }
    LaunchedEffect(logins, focusTick) {
        logins["instagram"].orEmpty().filter { it.web && IgReconnect.stage(context, it.id) == IgReconnect.Stage.FORCED }.forEach { l ->
            runCatching { repo.igEndWebSession(l.id) }.onFailure { android.util.Log.w("omni-ig", "end web session: ${it.message}") }
        }
    }
    // Reconnect: the web session ends (so the login fills the account's own slot, its chats
    // kept), then Instagram's login opens.
    fun igReconnect(l: app.omnichat.Login) {
        scope.launch {
            val flow = IgReconnect.flow(runCatching { repo.networks() }.getOrNull()?.firstOrNull { it.id == "instagram" }) ?: return@launch openAccounts()
            if (l.web) runCatching { repo.igEndWebSession(l.id) }
            reconnect("instagram", flow)
        }
    }
    var focusAsk by remember { mutableStateOf(false) }
    focusOn?.takeIf { focusAsk }?.let { f ->
        ConfirmSheet(
            title = f.emoji + " " + f.name,
            message = tr("Notifications come quietly, except from the people you let through."),
            confirm = tr("Turn off"),
            onConfirm = { Focus.set(context, f.id, false) },
            onDismiss = { focusAsk = false },
            destructive = false,
            cancel = tr("Close"),
        )
    }
    // Actions on a chat, each confirmed by a banner whose Undo makes the inverse call. The undo
    // runs on the app's scope: the banner can outlive this screen.
    val undoScope = OmniApp.instance.scope
    fun pinChat(r: Room) {
        val on = !r.pinned
        scope.launch {
            runCatching { repo.setPinned(r.id, on) }.onSuccess {
                Banner.done(if (on) tr("Chat pinned") else tr("Chat unpinned"), undo = { undoScope.launch { runCatching { repo.setPinned(r.id, !on) } } })
            }
        }
    }
    fun archiveChat(r: Room) {
        val on = !r.archived
        scope.launch {
            runCatching { repo.setArchived(r.id, on) }.onSuccess {
                Banner.done(if (on) tr("Chat archived") else tr("Chat unarchived"), undo = { undoScope.launch { runCatching { repo.setArchived(r.id, !on) } } })
            }
        }
    }
    fun muteChat(r: Room, until: Long) {
        scope.launch {
            runCatching { repo.setMuted(r.id, until) }.onSuccess {
                // Unmuting has no undo: the end of the earlier mute is not known here.
                if (until != 0L) Banner.done(tr("Chat muted"), undo = { undoScope.launch { runCatching { repo.setMuted(r.id, 0) } } })
                else Banner.done(tr("Chat unmuted"))
            }
        }
    }
    val currentApp by androidx.compose.runtime.rememberUpdatedState(app)
    LaunchedEffect(Unit) {
        ghost = runCatching { repo.ghost().any }.getOrDefault(false)
        GitHubUpdater.check(context).getOrNull()?.let { updateRelease = it }
    }
    BackHandler(enabled = searching || (app == "discord" && DiscordNav.selectedServer.value.isNotEmpty()) || app != "") {
        when {
            searching -> { searching = false; query = "" }
            app == "discord" && DiscordNav.selectedServer.value.isNotEmpty() -> DiscordNav.selectedServer.value = ""
            else -> { app = ""; chip = Chip.ALL }
        }
    }
    // The account picked in a network's view: another network starts from all of them.
    LaunchedEffect(app, logins) {
        if (appAccount != "" && logins[app].orEmpty().none { it.id == appAccount }) appAccount = ""
    }
    // Instagram's stories, notes and requests are an account's own: those of the one picked.
    fun igView() = IgView(igStories, igNotes, igRequests, igFollowRequests, igUsername, igMyPic)
    fun igShow(account: String, v: IgView) {
        igStories = v.stories; igNotes = v.notes; igRequests = v.requests
        igFollowRequests = v.followRequests; igUsername = v.username; igMyPic = v.pic
        igShown = account
    }
    // What was read for [account] (captured before the read): dropped when another account was
    // picked meanwhile, else shown and kept as that account's. False when dropped.
    fun igPut(account: String, f: (IgView) -> IgView): Boolean {
        if (repo.igAccount != account) return false
        val v = f(igView())
        igShow(account, v)
        InboxMemory.igByAccount[account] = v
        return true
    }
    suspend fun loadNotes() {
        val account = repo.igAccount
        runCatching { repo.igNotes() }
            .onSuccess { n -> if (igPut(account) { it.copy(notes = n) }) InboxMemory.igNotesOk = true; android.util.Log.i("omni-ig", "notes: ${n.size}") }
            .onFailure { if (repo.igAccount == account) InboxMemory.igNotesOk = false; android.util.Log.w("omni-ig", "notes failed: ${it.message}") }
    }
    LaunchedEffect(app, appAccount) {
        val want = if (app == "instagram") appAccount else ""
        if (repo.igAccount == want) return@LaunchedEffect
        // The account left keeps what it showed; the one picked shows what it had at once (if
        // seen before), and everything changes together, in one cross-fade, once read.
        // (Only an account that was read: a placeholder left before its read is not kept.)
        if (repo.igAccount in InboxMemory.igByAccount) InboxMemory.igByAccount[repo.igAccount] = igView()
        repo.igAccount = want
        val old = InboxMemory.igByAccount[want]
        // Never seen: nothing until it is read, never the previous account's.
        igShow(want, old ?: IgView(emptyList(), emptyList(), emptyList(), emptyList(), "", ""))
        if ("instagram" !in connected.orEmpty()) return@LaunchedEffect
        InboxMemory.igReadAt = android.os.SystemClock.elapsedRealtime()
        coroutineScope {
            val notes = async { runCatching { repo.igNotes() } }
            val requests = async { runCatching { repo.igRequests() }.getOrDefault(old?.requests ?: emptyList()) }
            val follow = async { runCatching { repo.igFollowRequests() }.getOrDefault(old?.followRequests ?: emptyList()) }
            val me = async { runCatching { repo.myProfile("instagram", want) }.getOrNull() }
            val stories = async { runCatching { repo.igStories() } }
            val n = notes.await()
            val st = stories.await()
            val p = me.await()
            if (repo.igAccount != want) return@coroutineScope
            InboxMemory.igNotesOk = n.isSuccess
            InboxMemory.igStoriesOk = st.isSuccess
            val v = IgView(
                stories = st.getOrDefault(old?.stories ?: emptyList()),
                notes = n.getOrDefault(old?.notes ?: emptyList()),
                requests = requests.await(),
                followRequests = follow.await(),
                // The profile not read: this account's as last seen, never another's.
                username = p?.optString("username") ?: old?.username.orEmpty(),
                pic = p?.optString("avatar") ?: old?.pic.orEmpty(),
            )
            InboxMemory.igByAccount[want] = v
            igShow(want, v)
        }
    }
    // Snapchat's stories are an account's own too: those of the one picked (read with it, and
    // dropped if another account is picked before the read ends).
    suspend fun loadSnapStories() {
        val account = repo.snapAccount
        val s = runCatching { repo.snapStories(account) }.getOrNull() ?: return
        if (repo.snapAccount != account) return
        snapStories = s
        snapShown = account
        InboxMemory.snapByAccount[account] = s
    }
    LaunchedEffect(app, appAccount) {
        if (app != "snapchat") return@LaunchedEffect
        if (repo.snapAccount != appAccount) {
            repo.snapAccount = appAccount
            // Never another account's stories: the picked one's as last read, else none yet.
            snapStories = InboxMemory.snapByAccount[appAccount] ?: emptyList()
            snapShown = appAccount
        }
        if (viewing == null) loadSnapStories()
    }
    LaunchedEffect(app) {
        Analytics.tabView(app)
        if (app == "instagram" && !InboxMemory.igNotesOk && "instagram" in connected.orEmpty()) launch { loadNotes() }
        if (app == "whatsapp" && viewing == null) statuses = runCatching { repo.statuses() }.getOrDefault(statuses)
    }
    LaunchedEffect(app, reloadInbox) {
        val selected = app
        val updated = runCatching { repo.rooms(archived = false) }.getOrNull()
        ensureActive()
        rooms = updated ?: rooms.orEmpty()
        if (selected.isNotEmpty()) {
            val networkRooms = runCatching { repo.rooms(network = selected, archived = false) }.getOrNull()
            ensureActive()
            if (networkRooms != null) InboxMemory.networkRooms[selected] = networkRooms
        }
    }
    LaunchedEffect(query, searchNet, searchLogin, linksOnly) {
        val q = query.trim()
        // Back to the query shown (a letter typed then erased): nothing to search again.
        if (q == searched && searchError == null) return@LaunchedEffect
        if (q.isEmpty()) { hits = emptyList(); searched = ""; searchError = null; return@LaunchedEffect }
        delay(250)
        var failure: String? = null
        val found = try { repo.search(q, searchNet, searchLogin, linksOnly) }
        catch (e: CancellationException) { throw e }
        catch (e: Exception) { failure = e.shown ?: tr("It didn't work"); emptyList() }
        // A newer query cancelled this one meanwhile: its answer is dropped, never shown.
        ensureActive()
        hits = found
        searchError = failure
        searched = q
    }
    LaunchedEffect(reloadInbox) {
        // Instagram stories and notes: read when the inbox opens or Instagram is turned on
        // (not on every message).
        suspend fun loadInstagram() = coroutineScope {
            // All of it for the account shown now; dropped if another is picked meanwhile.
            val account = repo.igAccount
            launch { loadNotes() }
            launch { runCatching { repo.igRequests() }.getOrDefault(emptyList()).let { r -> igPut(account) { it.copy(requests = r) } } }
            launch { runCatching { repo.igFollowRequests() }.getOrDefault(emptyList()).let { r -> igPut(account) { it.copy(followRequests = r) } } }
            launch {
                runCatching { repo.myProfile("instagram", account) }.getOrNull()?.let { p -> igPut(account) { it.copy(username = p.optString("username"), pic = p.optString("avatar")) } }
            }
            runCatching { repo.igStories() }
                .onSuccess { s -> if (igPut(account) { it.copy(stories = s) }) InboxMemory.igStoriesOk = true; android.util.Log.i("omni-ig", "stories: ${s.size}") }
                .onFailure { if (repo.igAccount == account) InboxMemory.igStoriesOk = false; android.util.Log.w("omni-ig", "stories failed: ${it.message}") }
            // The first unseen accounts are read ahead, so opening them is instant.
            launch { repo.igPrefetchStories(igStories.sortedByDescending { it.latestTs }.filter { !it.allSeen }.take(6).map { it.sender }) }
        }
        // Accounts added, removed, turned off or on: the apps row, the chats and the
        // account warnings follow at once.
        suspend fun loadAccounts() {
            // Unreadable (rare): the list still shows, every chat as before.
            val nets = runCatching { repo.networks() }.getOrNull()
            ensureActive()
            accountsUnavailable = nets == null
            if (nets == null) {
                if (connected == null) connected = rooms.orEmpty().map { it.network }.distinct()
                return
            }
            val before = connected
            val now = nets.filter { it.logins.isNotEmpty() && !it.paused }.map { it.id }
            logins = nets.associate { it.id to it.logins }
            connected = now
            if (before == null) now.forEach { net -> Analytics.track("network_connected", net) }
            problems = accountProblems(nets.filter { !it.paused })
            nets.filter { !it.paused }.forEach { n ->
                n.logins.forEach { l ->
                    when (l.state) {
                        "BAD_CREDENTIALS", "LOGGED_OUT" -> Analytics.accountProblem(n.id, signedOut = true)
                        "UNKNOWN_ERROR" -> Analytics.accountProblem(n.id, signedOut = false)
                    }
                }
            }
            if (app != "" && app !in now) { app = ""; chip = Chip.ALL }
            if ("instagram" !in now) {
                igStories = emptyList(); igNotes = emptyList(); igRequests = emptyList(); igFollowRequests = emptyList(); igUsername = ""; igMyPic = ""
                InboxMemory.igByAccount.clear(); InboxMemory.igReadAt = 0L
            }
            if ("snapchat" !in now) { snapStories = emptyList(); InboxMemory.snapByAccount.clear() }
            if (before != null && before != now) rooms = runCatching { repo.rooms(archived = false) }.getOrDefault(rooms.orEmpty())
            // Back on the inbox within a minute: what was read is still shown, not read again.
            val fresh = before == null && android.os.SystemClock.elapsedRealtime() - InboxMemory.igReadAt < 60_000 && InboxMemory.igStoriesOk && InboxMemory.igNotesOk
            // Read once Instagram is really online: at start the account is listed before its
            // connection is up, and a read then fails (no stories until the next start).
            val igOnline = nets.firstOrNull { it.id == "instagram" }?.logins.orEmpty().any { it.state == "CONNECTED" }
            val needed = before == null || "instagram" !in before || !InboxMemory.igStoriesOk || !InboxMemory.igNotesOk
            if ("instagram" in now && igOnline && needed && !fresh) {
                InboxMemory.igReadAt = android.os.SystemClock.elapsedRealtime()
                launch { loadInstagram() }
            }
        }
        launch {
            loadAccounts()
            OmniApp.instance.changes.filter { it.kind == "bridge_state" || it.kind == "accounts" }.batched().collect { loadAccounts() }
        }
        // New stories come without a message: the tray is read again every few minutes.
        launch {
            while (true) {
                delay(5 * 60_000L)
                if ("instagram" !in connected.orEmpty() || viewing != null) continue
                val account = repo.igAccount
                runCatching { repo.igStories() }.onSuccess { s -> if (igPut(account) { it.copy(stories = s) }) InboxMemory.igStoriesOk = true }
                // Notes change without a message too (and a failed read is caught up here).
                if (app == "instagram" || !InboxMemory.igNotesOk) loadNotes()
                InboxMemory.igReadAt = android.os.SystemClock.elapsedRealtime()
            }
        }
        statuses = runCatching { repo.statuses() }.getOrDefault(emptyList())
        OmniApp.instance.changes
            .filter { it.kind in setOf("room", "event", "event_update", "room_deleted", "profile", "message_status", "presence") }
            .batched()
            .collect {
                rooms = runCatching { repo.rooms(archived = false) }.getOrDefault(rooms.orEmpty())
                val selected = currentApp
                if (selected.isNotEmpty()) {
                    val updated = runCatching { repo.rooms(network = selected, archived = false) }.getOrNull()
                    ensureActive()
                    if (updated != null) InboxMemory.networkRooms[selected] = updated
                }
                // Statuses only change on WhatsApp events; while a status is open, keep its list stable.
                if (viewing == null && currentApp == "whatsapp") statuses = runCatching { repo.statuses() }.getOrDefault(statuses)
            }
    }
    SkinTheme(app) {
        val skin = LocalSkin.current
        val appleMode = skin.id.isEmpty()
        // Chats of removed or turned-off accounts are not shown.
        // Until the accounts are read (first start only), nothing: showing every chat, then hiding
        // the turned-off accounts' ones, moved the whole list.
        val all = remember(rooms, connected) { connected?.let { c -> rooms?.filter { it.network in c } } }
        val apps = remember(all, connected, customOrder) {
            val present = (all.orEmpty().map { it.network } + connected.orEmpty()).toSet()
            val defaultOrder = listOf("whatsapp", "instagram", "discord", "snapchat", "tiktok", "telegram", "messenger", "signal")
            val ordered = (customOrder + defaultOrder).distinct()
            ordered.filter { it in present } + present.filter { it !in ordered }.sorted()
        }
        val baseList = if (app != "") {
            InboxMemory.networkRooms[app]?.takeIf { it.isNotEmpty() } ?: all.orEmpty().filter { it.network == app }
        } else all.orEmpty()
        val inApp = remember(baseList, app, appAccount, showSnapsInAll, hiddenFromAll) {
            baseList.filter {
                if (app == "") it.network !in hiddenFromAll && it.shownInAll(showSnapsInAll)
                else it.network == app && (appAccount == "" || it.loginId == appAccount)
            }.map { if (app == "" && it.server.isNotEmpty()) it.copy(communityId = "") else it }
        }
        val requests = remember(inApp) { inApp.filter { it.request } }
        val snoozedInApp = remember(inApp, snoozed) { inApp.filter { !it.request && it.id in snoozed } }
        val lowInApp = remember(inApp, lowPriority, snoozed) { inApp.filter { !it.request && it.id in lowPriority && it.id !in snoozed } }
        val requestCount = when (app) {
            "instagram" -> if (igRequests.isNotEmpty()) igRequests.size else requests.size
            else -> requests.size
        }
        val openRequestsAction: () -> Unit = {
            if (app == "instagram" && (igRequests.isNotEmpty() || requests.isEmpty())) showRequests = true
            else openList(ChatList.REQUESTS, app, appAccount)
        }
        val hasActiveFilter = chip != Chip.ALL || selectedFolder != null || inboxSort != "recent" || (app == "" && hiddenFromAll.isNotEmpty())
        val showBottomDock = !searching && apps.size > 1
        // A wide list pane (tablet in landscape): the networks go in a rail on its left, with the
        // compose button, instead of the dock at the bottom.
        val railMode = showBottomDock && (LocalListPane.current?.let { it >= 440.dp } == true)
        // The network whose feed the header offers: the open tab, or the only network connected.
        val feedNet = app.ifEmpty { apps.singleOrNull().orEmpty() }
        // The feed stays a little hidden (people come here to message, not to scroll): a long
        // press on the title opens it; the header button only when chosen in Settings.
        val feedShown = remember(uiVer) { Prefs.feedButton(context) }
        val openFeed: (() -> Unit)? = when {
            !repo.rustEngine -> null
            feedNet == "instagram" -> ({ reelsFeed = igReelsFeed(repo); Analytics.feature("ig_reels_feed") })
            feedNet == "tiktok" -> ({ ttFeed = true; Analytics.feature("tt_feed") })
            else -> null
        }
        val showComposeBtn = apps.isNotEmpty() && !searching && app != "instagram" && !(app == "discord" && DiscordNav.selectedServer.value.isNotEmpty())

        // Search and filter share one line, the first of the list: it scrolls away with it (a
        // search button then takes its place in the title bar).
        val searchLine: @Composable () -> Unit = {
            val hasSnapConnected = "snapchat" in apps
            Row(
                Modifier.fillMaxWidth().padding(start = 16.dp, end = 12.dp, top = 2.dp, bottom = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                SearchPill(
                    placeholder = if (app == "") tr("Search") else tr("Search %1\$s", Networks.name(app)),
                    appleStyle = appleMode,
                    modifier = Modifier.weight(1f),
                ) { searching = true }
                if (appleMode && app == "" && hasSnapConnected) HeaderButton(
                    onClick = { Prefs.setShowSnapsInAll(context, !showSnapsInAll) },
                    active = showSnapsInAll, activeColor = AppleColors.iosYellow(skin.dark),
                ) {
                    val logo = networkLogo("snapchat")
                    val tint = if (showSnapsInAll) AppleColors.iosYellow(skin.dark) else skin.textDim
                    val label = if (showSnapsInAll) tr("Snaps: ON") else tr("Snaps: OFF")
                    if (logo != null) Icon(logo, contentDescription = label, tint = tint, modifier = Modifier.size(17.dp))
                    else Icon(Icons.Default.PhotoCamera, contentDescription = label, tint = tint, modifier = Modifier.size(16.dp))
                }
                if (appleMode) HeaderButton(
                    onClick = { showFilterSheet = true }, active = hasActiveFilter, activeColor = skin.accent,
                ) {
                    Icon(Icons.Default.Tune, contentDescription = tr("Sort & Filter"), tint = if (hasActiveFilter) skin.accent else skin.text, modifier = Modifier.size(17.dp))
                }
            }
        }
        val searchAway by remember { androidx.compose.runtime.derivedStateOf { listState.firstVisibleItemIndex > 0 } }

        // The list goes down to the very bottom of the screen, under the gesture line and the dock
        // (padding it above them left a black band there).
        val navBar = androidx.compose.foundation.layout.WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
        // Room for the last row above the compose button (or the dock), with its date readable.
        val listBottom = navBar + if (railMode) 24.dp else if (showBottomDock) 96.dp else 92.dp
        Scaffold(
            containerColor = skin.background,
            contentWindowInsets = androidx.compose.foundation.layout.WindowInsets.safeDrawing.only(
                androidx.compose.foundation.layout.WindowInsetsSides.Top + androidx.compose.foundation.layout.WindowInsetsSides.Horizontal,
            ),
            topBar = {
                if (appleMode && !searching) {
                    Row(
                        Modifier.fillMaxWidth().statusBarsPadding().padding(start = 16.dp, end = 12.dp, top = 2.dp, bottom = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        InboxTitle(app, apps, igUsername, openFeed, skin.text, Modifier.weight(1f))
                        Spacer(Modifier.width(8.dp))
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            AnimatedVisibility(
                                searchAway,
                                enter = androidx.compose.animation.scaleIn(tween(160)) + fadeIn(tween(120)) + androidx.compose.animation.expandHorizontally(tween(160)),
                                exit = androidx.compose.animation.scaleOut(tween(120)) + fadeOut(tween(90)) + androidx.compose.animation.shrinkHorizontally(tween(140)),
                            ) {
                                HeaderButton(onClick = { searching = true }) {
                                    Icon(Icons.Default.Search, contentDescription = tr("Search"), tint = skin.text, modifier = Modifier.size(17.dp))
                                }
                            }
                            if (ghost) HeaderButton(onClick = openSettings) { Text("👻", style = MaterialTheme.typography.bodyMedium) }
                            focusOn?.let { f -> HeaderButton(onClick = { focusAsk = true }) { Text(f.emoji, style = MaterialTheme.typography.bodyMedium) } }
                            openFeed?.takeIf { feedShown }?.let { open ->
                                HeaderButton(onClick = open) {
                                    Icon(Icons.Default.Slideshow, contentDescription = if (feedNet == "tiktok") tr("For You") else tr("Reels"), tint = skin.text, modifier = Modifier.size(17.dp))
                                }
                            }
                            HeaderButton(onClick = openAccounts) {
                                Icon(Icons.Default.AccountCircle, contentDescription = tr("Accounts"), tint = skin.accent, modifier = Modifier.size(18.dp))
                            }
                            if (apps.isNotEmpty()) HeaderButton(onClick = { openList(ChatList.ARCHIVED, app, appAccount) }) {
                                Icon(Icons.Default.Archive, contentDescription = tr("Archived chats"), tint = skin.textDim, modifier = Modifier.size(16.dp))
                            }
                            if (requestCount > 0 || app == "instagram") {
                                Box {
                                    HeaderButton(onClick = openRequestsAction) {
                                        Icon(
                                            Icons.Outlined.MarkunreadMailbox,
                                            contentDescription = tr("Message requests"),
                                            tint = if (requestCount > 0) skin.text else skin.textDim,
                                            modifier = Modifier.size(16.dp),
                                        )
                                    }
                                    if (requestCount > 0) {
                                        Box(
                                            Modifier.align(Alignment.TopEnd).offset(x = 3.dp, y = (-3).dp)
                                                .clip(CircleShape)
                                                .background(AppleColors.iosRed(skin.dark))
                                                .padding(horizontal = 4.dp, vertical = 0.5.dp),
                                            contentAlignment = Alignment.Center,
                                        ) {
                                            Text(
                                                if (requestCount > 9) "9+" else requestCount.toString(),
                                                color = Color.White,
                                                fontSize = 9.sp,
                                                lineHeight = 11.sp,
                                                fontWeight = FontWeight.Bold,
                                            )
                                        }
                                    }
                                }
                            }
                            HeaderButton(onClick = openSettings) {
                                Icon(Icons.Default.Settings, contentDescription = tr("Settings"), tint = skin.text, modifier = Modifier.size(17.dp))
                            }
                        }
                    }
                } else {
                    TopAppBar(
                        colors = androidx.compose.material3.TopAppBarDefaults.topAppBarColors(
                            containerColor = Color.Transparent,
                            scrolledContainerColor = Color.Transparent,
                        ),
                        navigationIcon = {
                            // Instagram's "+": a photo or video as a post, a reel or a story.
                            if (app == "instagram" && repo.rustEngine && !searching) IconButton(onClick = { publishing = true }) {
                                Icon(Icons.Default.AddBox, contentDescription = tr("Share on Instagram"))
                            }
                        },
                        title = {
                            when {
                                searching -> {
                                    // One tap on the search pill is enough: the field takes the focus
                                    // and the keyboard opens at once.
                                    val searchFocus = remember { androidx.compose.ui.focus.FocusRequester() }
                                    val kb = androidx.compose.ui.platform.LocalSoftwareKeyboardController.current
                                    LaunchedEffect(Unit) { delay(60); runCatching { searchFocus.requestFocus() }; kb?.show() }
                                    TextField(
                                    value = query, onValueChange = { query = it }, singleLine = true,
                                    placeholder = { Text(tr("Search chats and messages"), maxLines = 1, overflow = TextOverflow.Ellipsis) },
                                    modifier = Modifier.fillMaxWidth().focusRequester(searchFocus),
                                    colors = androidx.compose.material3.TextFieldDefaults.colors(
                                        focusedContainerColor = skin.background, unfocusedContainerColor = skin.background,
                                    ),
                                )
                                }
                                else -> InboxTitle(app, apps, igUsername, openFeed, androidx.compose.ui.graphics.Color.Unspecified, Modifier.fillMaxWidth())
                            }
                        },
                        actions = {
                            if (searching) {
                                IconButton(onClick = { searching = false; query = "" }) { Icon(Icons.Default.Close, contentDescription = tr("Close search")) }
                            } else {
                                if (ghost) IconButton(onClick = openSettings) { Text("👻", style = MaterialTheme.typography.titleLarge) }
                                focusOn?.let { f -> IconButton(onClick = { focusAsk = true }) { Text(f.emoji, style = MaterialTheme.typography.titleLarge) } }
                                run {
                                    IconButton(onClick = { showFilterSheet = true }) {
                                        Icon(
                                            Icons.Default.Tune,
                                            contentDescription = tr("Sort & Filter"),
                                            tint = if (hasActiveFilter) skin.accent else MaterialTheme.colorScheme.onSurface,
                                        )
                                    }
                                }
                                // Instagram's Reels or TikTok's For You, to scroll through here.
                                openFeed?.takeIf { feedShown }?.let { open -> IconButton(onClick = open) {
                                    Icon(Icons.Default.Slideshow, contentDescription = if (feedNet == "tiktok") tr("For You") else tr("Reels"))
                                } }
                                if (app == "instagram") IconButton(onClick = { newChat(app) }) { Icon(Icons.Default.Edit, contentDescription = tr("New message")) }
                                // A story posted to several accounts at once.
                                if (app == "" && repo.rustEngine) IconButton(onClick = { composing = "" }) { Icon(Icons.Default.AddCircleOutline, contentDescription = tr("New story")) }
                                IconButton(onClick = { openList(ChatList.ARCHIVED, app, appAccount) }) {
                                    Icon(Icons.Default.Archive, contentDescription = tr("Archived chats"))
                                }
                                if ((requestCount > 0 || app == "instagram")) {
                                    IconButton(onClick = openRequestsAction) {
                                        Box {
                                            Icon(Icons.Outlined.MarkunreadMailbox, contentDescription = tr("Message requests"))
                                            if (requestCount > 0) {
                                                Box(
                                                    Modifier.align(Alignment.TopEnd).offset(x = 4.dp, y = (-3).dp)
                                                        .size(8.dp).clip(CircleShape)
                                                        .background(AppleColors.iosRed(skin.dark)),
                                                )
                                            }
                                        }
                                    }
                                }
                                IconButton(onClick = openSettings) { Icon(Icons.Default.Settings, contentDescription = tr("Settings")) }
                            }
                        },
                    )
                }
            },
            floatingActionButton = {
                // When the Liquid Glass bottom dock is visible, Compose lives right beside it!
                if (!showBottomDock) {
                    AnimatedVisibility(
                        visible = showComposeBtn,
                        modifier = Modifier.navigationBarsPadding(),
                        enter = androidx.compose.animation.scaleIn(spring(dampingRatio = 0.72f, stiffness = 480f)) + fadeIn(tween(150)),
                        exit = androidx.compose.animation.scaleOut(tween(120)) + fadeOut(tween(120)),
                    ) {
                        if (appleMode) {
                            LiquidGlassCircleButton(onClick = { newChat(app) }, size = 54.dp, dark = skin.dark) {
                                Icon(Icons.Default.Edit, contentDescription = tr("New chat"), tint = skin.accent, modifier = Modifier.size(22.dp))
                            }
                        } else {
                            androidx.compose.material3.FloatingActionButton(
                                onClick = { newChat(app) }, containerColor = skin.accent, contentColor = skin.onAccent,
                                shape = if (app == "whatsapp" || app == "signal") RoundedCornerShape(16.dp) else CircleShape,
                            ) { Icon(Icons.Default.Edit, contentDescription = tr("New chat")) }
                        }
                    }
                }
            },
        ) { pad ->
            val shortcutKey = remember(all, showSnapsInAll, hiddenFromAll) {
                all.orEmpty().filter { it.network !in hiddenFromAll && it.shownInAll(showSnapsInAll) && !it.archived && it.name.isNotBlank() }.take(4).joinToString("\n") { it.id + "\t" + it.name + "\t" + it.avatar }
            }
            LaunchedEffect(shortcutKey) {
                val list = all
                if (shortcutKey.isEmpty() || list.isNullOrEmpty()) return@LaunchedEffect
                delay(1500)
                kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Default) { DirectShare.publishShortcuts(context, repo, list) }
            }
            // What is likely to be opened next is read ahead (messages, then media, within a budget).
            LaunchedEffect(all) { all?.let { list -> kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Default) { Preloader.plan(context, repo, list) } } }
            val switchAlpha = remember { Animatable(1f) }
            var lastSwitchedApp by remember { mutableStateOf(app) }
            LaunchedEffect(app) {
                if (app != lastSwitchedApp) {
                    lastSwitchedApp = app
                    switchAlpha.snapTo(0.84f)
                    switchAlpha.animateTo(1f, tween(120, easing = FastOutSlowInEasing))
                }
            }
            Box(Modifier.padding(pad).fillMaxSize()) {
                Column(Modifier.padding(start = if (railMode) 72.dp else 0.dp).fillMaxSize().graphicsLayer { alpha = switchAlpha.value }) {
                if (!searching) updateRelease?.let { rel ->
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp).clip(RoundedCornerShape(14.dp))
                            .background(skin.accent.copy(alpha = 0.14f)).clickable { showUpdateDialog = true }
                            .padding(horizontal = 14.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(tr("Update available: %1\$s", rel.version), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                        Text(tr("Update"), color = skin.accent, fontWeight = FontWeight.Bold)
                    }
                }
                if (!searching && !batteryTipDismissed && !connected.isNullOrEmpty()) {
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp).clip(RoundedCornerShape(14.dp))
                            .background(if (appleMode) AppleColors.card(skin.dark) else skin.surfaceHigh).clickable {
                                BatteryGuide.requestExemption(context)
                                BatteryGuide.setDismissed(context, true)
                                batteryTipDismissed = true
                            }
                            .padding(horizontal = 14.dp, vertical = 9.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(tr("Allow background activity for instant notifications"), style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(1f))
                        Text(tr("Enable"), color = skin.accent, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(horizontal = 8.dp))
                        Icon(
                            Icons.Default.Close, contentDescription = tr("Dismiss"), tint = skin.textDim,
                            modifier = Modifier.size(18.dp).clickable {
                                BatteryGuide.setDismissed(context, true)
                                batteryTipDismissed = true
                            },
                        )
                    }
                }
                val quietPhones = logins["whatsapp"].orEmpty().filter { it.warning == "phone_inactive" && PhoneNote.key(it) !in phoneNotesClosed }
                if (!searching && quietPhones.isNotEmpty()) {
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp).clip(RoundedCornerShape(14.dp))
                            .background(AppleColors.iosOrange(skin.dark).copy(alpha = 0.12f)).clickable(onClick = openAccounts)
                            .padding(horizontal = 14.dp, vertical = 9.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            tr("%1\$s: %2\$s", Networks.name("whatsapp"), tr("Open WhatsApp on your phone soon, or this account will be disconnected.")),
                            style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(1f),
                        )
                        Spacer(Modifier.width(8.dp))
                        Icon(
                            Icons.Default.Close, contentDescription = tr("Dismiss"), tint = skin.textDim,
                            modifier = Modifier.size(18.dp).clickable { phoneNotesClosed = PhoneNote.close(context, quietPhones) },
                        )
                    }
                }
                val igLogins = logins["instagram"].orEmpty()
                val igInvites = remember(igLogins, igInviteVer, focusTick) { igLogins.filter { it.web && IgReconnect.stage(context, it.id) == IgReconnect.Stage.INVITE } }
                if (!searching) igInvites.forEach { l ->
                    IgReconnectCard(l, several = igLogins.size > 1, onReconnect = { igReconnect(l) }, onDismiss = { IgReconnect.dismiss(context, l.id); igInviteVer++ })
                }
                if (!searching) igLogins.filter { it.reconnect }.forEach { l ->
                    IgReconnectCard(l, several = igLogins.size > 1, onReconnect = { igReconnect(l) }, onDismiss = null)
                }
                if (!searching) problems.forEach { (network, text) ->
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp).clip(RoundedCornerShape(14.dp))
                            .background(AppleColors.iosRed(skin.dark).copy(alpha = 0.15f)).clickable(onClick = openAccounts)
                            .padding(horizontal = 14.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(Icons.Default.ErrorOutline, contentDescription = null, tint = AppleColors.iosRed(skin.dark))
                        Spacer(Modifier.width(10.dp))
                        Text(tr("%1\$s: %2\$s", Networks.name(network), text), style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
                        Text(tr("Fix"), color = skin.accent, fontWeight = FontWeight.SemiBold)
                    }
                }
                val tipMoment = inviteTip
                if (!searching && tipMoment != null && referral.known && problems.isEmpty()) {
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp).clip(RoundedCornerShape(14.dp))
                            .background(skin.accent.copy(alpha = 0.12f))
                            .clickable { inviteTip = null; Analytics.track("upsell_clicked", "invite_" + tipMoment.key); Referral.suggestionOpened(refContext); openInvite() }
                            .padding(horizontal = 14.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            when (tipMoment) {
                                Referral.Moment.FRIEND -> tr("A friend you invited now counts: %1\$s days of Premium for you. Invite another?", referral.referrerDays)
                                Referral.Moment.PREMIUM_ENDED -> tr("Your free Premium days are over. Get more for free: %1\$s days for each friend you invite.", referral.referrerDays)
                                Referral.Moment.NETWORK -> tr("All your chats in one place. A friend juggling apps too? Invite them: %1\$s days of Premium for you, %2\$s for them.", referral.referrerDays, referral.inviteeDays)
                                Referral.Moment.EARLY -> tr("3 days with Mosaik! Know someone juggling their chats too? Invite them: %1\$s days of Premium for you, %2\$s for them.", referral.referrerDays, referral.inviteeDays)
                                Referral.Moment.HABIT -> tr("A week with Mosaik! Invite a friend: %1\$s days of Premium for you, %2\$s for them.", referral.referrerDays, referral.inviteeDays)
                            },
                            style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f),
                        )
                        Spacer(Modifier.width(8.dp))
                        Icon(
                            Icons.Default.Close, contentDescription = tr("Dismiss"), tint = skin.textDim,
                            modifier = Modifier.size(18.dp).clickable { inviteTip = null; Analytics.track("upsell_dismissed", "invite_" + tipMoment.key) },
                        )
                    }
                }
                if (!searching && appleMode && app == "") FolderBar(selectedFolder, all.orEmpty(), { selectedFolder = it; chip = Chip.ALL }, openFolders)
                if (!searching && (chip != Chip.ALL || selectedFolder != null && !(appleMode && app == "" && FolderStore.info(context, selectedFolder.orEmpty()).inBar) || inboxSort != "recent")) {
                    Row(
                        Modifier.fillMaxWidth()
                            .horizontalScroll(rememberScrollState())
                            .padding(horizontal = 16.dp, vertical = 2.dp),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        if (chip != Chip.ALL) {
                            val chipTitle = when (chip) {
                                Chip.PERSONAL -> tr("DMs only")
                                Chip.GROUPS -> tr("Groups")
                                else -> tr(chip.label)
                            }
                            ActiveFilterPill(chipTitle) { chip = Chip.ALL }
                        }
                        selectedFolder?.let { folder ->
                            ActiveFilterPill(folder) { selectedFolder = null }
                        }
                        if (inboxSort != "recent") {
                            val sortTitle = when (inboxSort) {
                                "unread_first" -> tr("Unread first")
                                "network" -> tr("By network")
                                else -> inboxSort
                            }
                            ActiveFilterPill(sortTitle) { Prefs.setInboxSort(context, "recent") }
                        }
                    }
                }
                Box(Modifier.fillMaxSize()) {
                when {
                    searching -> Column(Modifier.fillMaxSize()) {
                        // In a network's view, its accounts: the search stays within the one picked.
                        val searchAccounts = if (app != "") logins[app].orEmpty().sortedByDescending { it.isDefault } else emptyList()
                        val searchAccountNames = remember(searchAccounts) { accountChipLabels(searchAccounts) }
                        // A network picked in the filter only counts in the view of all networks, and
                        // while it is still connected: never another network's results in a network's view.
                        val filter = when (searchFilter) {
                            "all", "links" -> searchFilter
                            else -> if (app == "" && searchFilter in apps) searchFilter else "all"
                        }
                        Row(
                            Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 4.dp),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            SkinChip("All", filter == "all") { searchFilter = "all" }
                            SkinChip("Links", filter == "links") { searchFilter = "links" }
                            if (app == "") apps.forEach { net ->
                                SkinChip(Networks.name(net), filter == net) { searchFilter = net }
                            }
                            else if (searchAccounts.size > 1) {
                                SkinChip(tr("All accounts"), appAccount == "") { appAccount = "" }
                                searchAccounts.forEach { l -> SkinChip(searchAccountNames[l.id].orEmpty(), appAccount == l.id) { appAccount = l.id } }
                            }
                        }
                        val filteredHits = remember(hits, filter, app, apps, hiddenFromAll) {
                            hits.distinctBy { it.roomId + "\u0000" + it.eventId }.filter { h ->
                                val inScope = if (app == "") {
                                    // Only connected networks; one left out of "All" only when picked.
                                    h.network in apps && (h.network == filter || h.network !in hiddenFromAll)
                                } else h.network == app
                                inScope && when (filter) {
                                    "all" -> true
                                    "links" -> h.body.contains("http://", true) || h.body.contains("https://", true)
                                    else -> h.network == filter
                                }
                            }
                        }
                        val q = query.trim()
                        val current = q.isNotEmpty() && q == searched
                        val pending = q.isNotEmpty() && !current
                        // A thin line while the search runs, its place kept so the list doesn't jump.
                        Box(Modifier.fillMaxWidth().height(2.dp)) {
                            if (pending) androidx.compose.material3.LinearProgressIndicator(
                                Modifier.fillMaxSize(), color = skin.accent.copy(alpha = 0.7f), trackColor = Color.Transparent,
                            )
                        }
                        val err = searchError
                        when {
                            q.isEmpty() -> Unit
                            current && err != null -> Column(
                                Modifier.fillMaxWidth().padding(24.dp),
                                horizontalAlignment = Alignment.CenterHorizontally,
                            ) {
                                Icon(Icons.Default.ErrorOutline, contentDescription = null, tint = AppleColors.iosRed(skin.dark), modifier = Modifier.size(28.dp))
                                Spacer(Modifier.height(8.dp))
                                Text(err, color = skin.textDim, textAlign = androidx.compose.ui.text.style.TextAlign.Center, style = MaterialTheme.typography.bodyMedium)
                            }
                            current && filteredHits.isEmpty() -> {
                                // Results kept out by the filter or the account: one tap widens the search.
                                val widen: Pair<String, () -> Unit>? = when {
                                    filter != "all" -> tr("Show all") to { searchFilter = "all" }
                                    app != "" && appAccount != "" -> tr("All accounts") to { appAccount = "" }
                                    else -> null
                                }
                                EmptyState(
                                    icon = Icons.Default.Search,
                                    text = tr("No messages found"),
                                    action = widen?.first ?: "",
                                    onAction = widen?.second,
                                )
                            }
                            else -> LazyColumn(Modifier.fillMaxSize().imePadding(), contentPadding = androidx.compose.foundation.layout.PaddingValues(bottom = navBar + 16.dp)) {
                                items(filteredHits, key = { it.roomId + "\u0000" + it.eventId }) { hit -> SearchHitRow(hit) { ChatJump.set(hit.roomId, hit.eventId); openRoom(hit.roomId) } }
                            }
                        }
                    }
                    // Still loading: the grey outline of the list.
                    all == null -> Column(Modifier.fillMaxSize()) { SkeletonRows(rows = 10, avatar = rowAvatarSize(skin)) }
                    all.isEmpty() -> Column(
                        Modifier.fillMaxSize().padding(32.dp),
                        verticalArrangement = Arrangement.Center,
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        // An account is linked: its chats are on their way (or it needs fixing, said
                        // above the list), never an offer to connect one again.
                        val linked = connected.orEmpty()
                        val syncing = linked.isNotEmpty() && linked.any { net ->
                            logins[net].orEmpty().any { it.state !in setOf("BAD_CREDENTIALS", "LOGGED_OUT", "UNKNOWN_ERROR") }
                        }
                        var waited by remember(linked, syncing, reloadInbox) { mutableStateOf(false) }
                        LaunchedEffect(linked, syncing, reloadInbox) {
                            if (syncing) {
                                delay(12_000)
                                waited = true
                            }
                        }
                        if (syncing && !waited && !accountsUnavailable) {
                            androidx.compose.material3.CircularProgressIndicator(Modifier.size(22.dp), color = skin.accent, strokeWidth = 2.dp)
                            Spacer(Modifier.height(16.dp))
                            Text(tr("Syncing your chats…"), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, textAlign = androidx.compose.ui.text.style.TextAlign.Center)
                        } else {
                            NetworkIcon("", 68.dp)
                            Spacer(Modifier.height(16.dp))
                            Text(if (accountsUnavailable) tr("It didn't work") else tr("No chats yet"), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
                            val needsAccount = linked.isEmpty() && !accountsUnavailable
                            if (needsAccount) {
                                Spacer(Modifier.height(6.dp))
                                Text(tr("Connect an account to see your messages here. Chats appear as they sync."), textAlign = androidx.compose.ui.text.style.TextAlign.Center, color = skin.textDim)
                            }
                            Spacer(Modifier.height(20.dp))
                            IosPrimaryButton(if (needsAccount) tr("Connect an account") else tr("Accounts"), onClick = openAccounts, modifier = Modifier.fillMaxWidth(0.75f))
                            if (!needsAccount) {
                                androidx.compose.material3.TextButton(onClick = { reloadInbox++ }) {
                                    Text(tr("Try again"), color = skin.accent)
                                }
                            }
                        }
                    }
                    app == "discord" && !appleMode -> {
                        val source = InboxMemory.networkRooms["discord"]?.takeIf { it.isNotEmpty() } ?: all.filter { it.network == "discord" }
                        val dcRooms = source.filter { appAccount == "" || it.loginId == appAccount }
                        DiscordInboxPane(
                            repo = repo,
                            rooms = dcRooms,
                            onSearch = { searching = true },
                            openRoom = openRoom,
                            markRead = { r -> scope.launch { runCatching { repo.markRead(r.id) } } },
                            markServerRead = { list -> scope.launch { list.forEach { runCatching { repo.markRead(it.id) } } } },
                            bottomInset = listBottom,
                            dmRow = { r ->
                                RoomRow(
                                    repo, r, showNetwork = false, onClick = { openRoom(r.id) },
                                    account = accountLabel(logins, r, appAccount),
                                    draft = drafts[r.id].orEmpty(),
                                    snoozedUntil = snoozed[r.id]?.wakeAtMs,
                                    lowPriority = r.id in lowPriority,
                                    onPin = { pinChat(r) },
                                    onArchive = { archiveChat(r) },
                                    onMute = { until -> muteChat(r, until) },
                                    onSnooze = { at -> SnoozeStore.snooze(context, r.id, r.name, at) },
                                    onUnsnooze = { SnoozeStore.unsnooze(context, r.id) },
                                    onToggleLowPriority = { FolderStore.setLowPriority(context, r.id, r.id !in lowPriority) },
                                    onFolders = { folderDialogRoom = r },
                                    onRename = { renameDialogRoom = r },
                                )
                            },
                        )
                    }
                    else -> {
                        val chips = chipsFor(app)
                        val accounts = logins[app].orEmpty()
                        // A folder shows all its chats, whatever the list of all chats leaves out.
                        val pool = if (app == "") all.orEmpty() else inApp
                        val folderRooms = remember(selectedFolder, folderVer, pool) { selectedFolder?.let { f -> FolderStore.members(context, f, pool).map { it.id }.toSet() } }
                        val apart = remember(folderVer, inApp, app) { if (app == "") FolderStore.apart(context, inApp) else emptySet() }
                        val rawShown = when {
                            selectedFolder != null -> pool.filter { !it.request && it.id in folderRooms.orEmpty() }
                            chip == Chip.SNOOZED -> snoozedInApp
                            chip == Chip.LOW_PRIORITY -> lowInApp
                            else -> inApp.filter { !it.request && it.id !in snoozed && it.id !in lowPriority && it.id !in apart && chip.keeps(it) }
                        }
                        val shownList = remember(rawShown, inboxSort) {
                            when (inboxSort) {
                                "unread_first" -> rawShown.sortedWith(
                                    compareByDescending<Room> { it.pinned }
                                        .thenByDescending { it.hasUnread }
                                        .thenByDescending { it.lastTs },
                                )
                                "network" -> rawShown.sortedWith(
                                    compareByDescending<Room> { it.pinned }
                                        .thenBy { it.network }
                                        .thenByDescending { it.lastTs },
                                )
                                else -> rawShown.sortedWith(
                                    compareByDescending<Room> { it.pinned }
                                        .thenByDescending { it.lastTs },
                                )
                            }
                        }
                        val entries = if (app == "discord") inboxEntries(shownList.filter { it.server.isEmpty() }) + inboxEntries(shownList.filter { it.server.isNotEmpty() })
                            else inboxEntries(shownList)
                        val stories = when (app) {
                            "instagram" -> igStories
                            "whatsapp" -> statuses
                            "snapchat" -> snapStories
                            else -> emptyList()
                        }.sortedWith(compareBy<StatusGroup> { it.allSeen }.thenByDescending { it.latestTs })
                        LazyColumn(Modifier.fillMaxSize(), state = listState, contentPadding = androidx.compose.foundation.layout.PaddingValues(bottom = listBottom)) {
                            item(key = "search-line") { searchLine() }
                            // Instagram and WhatsApp keep the row for its "+" even with no stories to watch.
                            val canPost = repo.rustEngine && (app == "instagram" || app == "whatsapp")
                            if ((stories.isNotEmpty() || canPost) && !(when (app) { "whatsapp" -> hideStatuses; "snapchat" -> hideSnapStories; else -> hideStories })) {
                                if (app == "whatsapp") item(key = "status-title") { SectionTitle(tr("Status")) }
                                item(key = "stories") {
                                    // Another Instagram or Snapchat account's stories: a cross-fade, the row's height eased.
                                    AnimatedContent(
                                        (when (app) { "instagram" -> igShown; "snapchat" -> "snapchat:$snapShown"; else -> app }) to stories,
                                        contentKey = { it.first },
                                        transitionSpec = { accountSwap() },
                                        modifier = Modifier.animateItem(),
                                        label = "stories",
                                    ) { (_, shown) -> StoriesRow(repo, shown, add = if (canPost) ({ composing = app }) else null, bigAdd = app == "instagram") { viewing = shown to it } }
                                }
                            }
                            if (app == "instagram" && !hideNotes) {
                                item(key = "ig-notes") {
                                    AnimatedContent(
                                        Triple(igShown, igNotes, igMyPic to igFollowRequests.size),
                                        contentKey = { it.first },
                                        transitionSpec = { accountSwap() },
                                        modifier = Modifier.animateItem(),
                                        label = "notes",
                                    ) { (_, notes, me) ->
                                        NotesRow(repo, notes, myPic = me.first, followRequests = me.second, openFollowRequests = { showFollowRequests = true }) {
                                            scope.launch {
                                                val account = repo.igAccount
                                                runCatching { repo.igNotes() }.onSuccess { n -> igPut(account) { it.copy(notes = n) } }
                                            }
                                        }
                                    }
                                }
                            }
                            if (app != "" && accounts.size > 1) {
                                item(key = "accounts") {
                                    Row(
                                        Modifier.animateItem().horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 4.dp),
                                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    ) {
                                        SkinChip(tr("All accounts"), appAccount == "") { appAccount = "" }
                                        // The default account first (chosen on the Accounts screen); two
                                        // accounts of the same name told apart, each picked by its ID.
                                        val ordered = accounts.sortedByDescending { it.isDefault }
                                        val names = accountChipLabels(ordered)
                                        ordered.forEach { l -> SkinChip(names[l.id].orEmpty(), appAccount == l.id) { appAccount = l.id } }
                                    }
                                }
                            }
                            if (!appleMode && app != "" && (chips.size > 1 || snoozedInApp.isNotEmpty() || lowInApp.isNotEmpty())) {
                                item(key = "chips") {
                                    Row(
                                        Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 6.dp),
                                        horizontalArrangement = Arrangement.spacedBy(7.dp),
                                    ) {
                                        chips.forEach { c ->
                                            if (skin.list == ListStyle.SNAPCHAT) SnapChip(
                                                tr(c.label), selectedFolder == null && chip == c,
                                                if (c == Chip.UNREAD) inApp.count { !it.request && it.id !in snoozed && it.hasUnread } else 0,
                                            ) { selectedFolder = null; chip = if (chip == c) Chip.ALL else c }
                                            else SkinChip(c.label, selectedFolder == null && chip == c) { selectedFolder = null; chip = c }
                                        }
                                        if (lowInApp.isNotEmpty()) {
                                            SkinChip(tr("Low priority (%1\$s)", lowInApp.size), selectedFolder == null && chip == Chip.LOW_PRIORITY) {
                                                selectedFolder = null; chip = Chip.LOW_PRIORITY
                                            }
                                        }
                                        if (snoozedInApp.isNotEmpty()) {
                                            SkinChip(tr("Snoozed (%1\$s)", snoozedInApp.size), selectedFolder == null && chip == Chip.SNOOZED) {
                                                selectedFolder = null; chip = Chip.SNOOZED
                                            }
                                        }
                                    }
                                }
                            }
                            if (entries.isEmpty()) item(key = "empty") {
                                val filtered = chip != Chip.ALL || selectedFolder != null
                                EmptyState(
                                    icon = if (filtered) Icons.Default.FilterList else Icons.Default.Inbox,
                                    text = if (!filtered) tr("No chats") else tr("Nothing here"),
                                    action = if (filtered) tr("Show all") else "",
                                    onAction = if (filtered) ({ chip = Chip.ALL; selectedFolder = null }) else null,
                                )
                            }
                            var serversTitled = false
                            // Servers in a row at the top, unread first: one tap shows their channels
                            // (they otherwise only come after every direct message).
                            if (app == "discord") {
                                val servers = entries.filterIsInstance<InboxEntry.Community>().filter { it.id.startsWith("discord:") }
                                if (servers.isNotEmpty()) item(key = "server-strip") {
                                    DiscordServerStrip(repo, servers, openRoom) { r -> scope.launch { runCatching { repo.markRead(r.id) } } }
                                }
                            }
                            if (app == "discord" && entries.firstOrNull() is InboxEntry.Chat) item(key = "dm-title") { SectionTitle(tr("Direct messages")) }
                            entries.forEachIndexed { entryIdx, entry ->
                                if (app == "discord" && !serversTitled && entry is InboxEntry.Community && entry.id.startsWith("discord:")) {
                                    serversTitled = true
                                    item(key = "servers-title") { SectionTitle(tr("Servers")) }
                                }
                                when (entry) {
                                    is InboxEntry.Chat -> item(key = entry.room.id) {
                                        val r = entry.room
                                        // Two panes: the chat open on the right is marked in the list.
                                        val open = LocalOpenChat.current == r.id
                                        Box(Modifier.animateItem().then(if (open) Modifier.background(skin.accent.copy(alpha = 0.12f)) else Modifier)) {
                                            RoomRow(
                                                repo, r, showNetwork = app == "",
                                                onClick = { if (selected.isEmpty()) openRoom(r.id) else selected = if (r.id in selected) selected - r.id else selected + r.id },
                                                picked = if (selected.isEmpty()) null else r.id in selected,
                                                onSelect = { selected = selected + r.id },
                                                account = accountLabel(logins, r, appAccount),
                                                draft = drafts[r.id].orEmpty(),
                                                snoozedUntil = snoozed[r.id]?.wakeAtMs,
                                                lowPriority = r.id in lowPriority,
                                                showDivider = appleMode && entryIdx < entries.lastIndex,
                                                onPin = { pinChat(r) },
                                                onArchive = { archiveChat(r) },
                                                onMute = { until -> muteChat(r, until) },
                                                onSnooze = { at -> SnoozeStore.snooze(context, r.id, r.name, at) },
                                                onUnsnooze = { SnoozeStore.unsnooze(context, r.id) },
                                                onToggleLowPriority = { FolderStore.setLowPriority(context, r.id, r.id !in lowPriority) },
                                                onFolders = { folderDialogRoom = r },
                                                onRename = { renameDialogRoom = r },
                                            )
                                        }
                                    }
                                    is InboxEntry.Community -> {
                                        val open = expanded[entry.id] == true
                                        item(key = "community:" + entry.id) {
                                            Box(Modifier.animateItem()) {
                                                CommunityRow(repo, entry, open, picking = selected.isNotEmpty(), markAllRead = { scope.launch { entry.groups.forEach { runCatching { repo.markRead(it.id) } } } }) { expanded[entry.id] = !open }
                                            }
                                        }
                                        if (open && entry.id.startsWith("discord:")) item(key = "channels:" + entry.id) {
                                            DiscordChannelList(entry.groups, markRead = { r -> scope.launch { runCatching { repo.markRead(r.id) } } }) { openRoom(it.id) }
                                        }
                                        else if (open) items(entry.groups, key = { it.id }) { room ->
                                            Box(Modifier.padding(start = 28.dp)) {
                                                RoomRow(
                                                    repo, room, showNetwork = app == "", onClick = { openRoom(room.id) },
                                                    account = accountLabel(logins, room, appAccount),
                                                    onPin = { pinChat(room) },
                                                    onArchive = { archiveChat(room) },
                                                    onMute = { until -> muteChat(room, until) },
                                                    showCommunity = false,
                                                    onRename = { renameDialogRoom = room },
                                                )
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                }
                }

                if (railMode) Column(
                    Modifier.align(Alignment.TopStart).fillMaxHeight().width(72.dp).navigationBarsPadding()
                        .padding(top = 6.dp, bottom = 10.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    if (showComposeBtn) {
                        LiquidGlassCircleButton(onClick = { newChat(app) }, size = 52.dp, dark = skin.dark) {
                            Icon(Icons.Default.Edit, contentDescription = tr("New chat"), tint = skin.accent, modifier = Modifier.size(22.dp))
                        }
                    }
                    AppDock(
                        apps = apps,
                        current = app,
                        rooms = all.orEmpty(),
                        showSnapsInAll = showSnapsInAll,
                        hiddenFromAll = hiddenFromAll,
                        vertical = true,
                        modifier = Modifier.weight(1f, fill = false),
                    ) { picked ->
                        if (picked != app) {
                            app = picked; chip = Chip.ALL; selectedFolder = null
                            showRequests = false; showFollowRequests = false; viewing = null
                            scope.launch { listState.scrollToItem(0) }
                        } else {
                            scope.launch { listState.animateScrollToItem(0) }
                        }
                    }
                }
                if (selected.isNotEmpty()) SelectionBar(
                    Modifier.align(Alignment.BottomCenter), selected.size,
                    read = {
                        val ids = selected; selected = emptySet()
                        scope.launch {
                            val done = ids.filter { runCatching { repo.markRead(it) }.isSuccess }
                            if (done.isNotEmpty()) Banner.done(tr("Marked as read"), undo = { undoScope.launch { done.forEach { runCatching { repo.setMarkedUnread(it, true) } } } })
                        }
                    },
                    archive = {
                        val ids = selected; selected = emptySet()
                        scope.launch {
                            val done = ids.filter { runCatching { repo.setArchived(it, true) }.isSuccess }
                            if (done.isNotEmpty()) Banner.done(
                                if (done.size == 1) tr("Chat archived") else tr("%1\$s chats archived", done.size),
                                undo = { undoScope.launch { done.forEach { runCatching { repo.setArchived(it, false) } } } },
                            )
                        }
                    },
                    mute = {
                        val chosen = all.orEmpty().filter { it.id in selected }
                        val unmute = chosen.isNotEmpty() && chosen.all { it.muted }
                        selected = emptySet()
                        scope.launch {
                            val done = chosen.filter { runCatching { repo.setMuted(it.id, if (unmute) 0 else -1) }.isSuccess }
                            if (done.isNotEmpty()) {
                                if (unmute) Banner.done(tr("Chat unmuted"))
                                else Banner.done(tr("Chat muted"), undo = { undoScope.launch { done.forEach { runCatching { repo.setMuted(it.id, 0) } } } })
                            }
                        }
                    },
                    folder = { folderPick = true },
                    message = { Upsell.gate(Upsell.Perk.BROADCAST) { val ids = selected.toList(); selected = emptySet(); openBroadcast(ids) } },
                    close = { selected = emptySet() },
                )
                // Apple A · iOS 26 Floating Liquid Glass Bottom Network Spacebar + detached circular Compose button
                else if (showBottomDock && !railMode) {
                    Row(
                        Modifier.align(Alignment.BottomCenter)
                            .fillMaxWidth()
                            .navigationBarsPadding()
                            .padding(start = 14.dp, end = 14.dp, top = 6.dp, bottom = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        AppDock(
                            apps = apps,
                            current = app,
                            rooms = all.orEmpty(),
                            showSnapsInAll = showSnapsInAll,
                            hiddenFromAll = hiddenFromAll,
                            modifier = Modifier.weight(1f),
                        ) { picked ->
                            if (picked != app) {
                                app = picked; chip = Chip.ALL; selectedFolder = null
                                showRequests = false; showFollowRequests = false; viewing = null
                                scope.launch { listState.scrollToItem(0) }
                            } else {
                                scope.launch { listState.animateScrollToItem(0) }
                            }
                        }
                        if (showComposeBtn) {
                            LiquidGlassCircleButton(onClick = { newChat(app) }, size = 56.dp, dark = skin.dark) {
                                Icon(Icons.Default.Edit, contentDescription = tr("New chat"), tint = skin.accent, modifier = Modifier.size(22.dp))
                            }
                        }
                    }
                }
            }
        }
        if (showFilterSheet) {
            InboxFilterSheet(
                apps = apps,
                currentChip = chip,
                selectedFolder = selectedFolder,
                folders = folders,
                snoozedCount = snoozedInApp.size,
                lowPriorityCount = lowInApp.size,
                inboxSort = inboxSort,
                hiddenFromAll = hiddenFromAll,
                showSnapsInAll = showSnapsInAll,
                onSelectChip = { selectedFolder = null; chip = it },
                onSelectFolder = { selectedFolder = it; chip = Chip.ALL },
                onNewFolder = { newFolderDialog = true },
                onManageFolders = { showFilterSheet = false; openFolders() },
                onSelectSort = { Prefs.setInboxSort(context, it) },
                onToggleHiddenNetwork = { net, hidden -> Prefs.setHiddenFromAll(context, net, hidden) },
                onToggleSnapsInAll = { Prefs.setShowSnapsInAll(context, it) },
                onDismiss = { showFilterSheet = false },
            )
        }
        if (showRequests) InstagramRequestsDialog(repo, igRequests, close = { showRequests = false }) {
            scope.launch {
                val account = repo.igAccount
                runCatching { repo.igRequests() }.onSuccess { r -> igPut(account) { it.copy(requests = r) } }
            }
        }
        if (publishing) IgPublishDialog(repo) { publishing = false }
        reelsFeed?.let { f -> ReelsViewer(repo, f, f.posts.firstOrNull() ?: igPostOfLink("reel", "", "")) { reelsFeed = null } }
        if (ttFeed) TikTokFeedViewer(repo) { ttFeed = false }
        if (showFollowRequests) FollowRequestsDialog(repo, igFollowRequests, close = { showFollowRequests = false }) {
            scope.launch {
                val account = repo.igAccount
                runCatching { repo.igFollowRequests() }.onSuccess { r -> igPut(account) { it.copy(followRequests = r) } }
            }
        }
        composing?.let { net -> StoryComposer(repo, net) { composing = null } }
        viewing?.let { (list, start) ->
            StoryViewer(repo, list, start) {
                viewing = null
                scope.launch { statuses = runCatching { repo.statuses() }.getOrDefault(statuses) }
                if (list.any { it.network == "snapchat" }) scope.launch { loadSnapStories() }
                // Instagram's rings change at once from what was watched here; Instagram itself is
                // asked a little later (it takes the "seen" in meanwhile), and only what differs changes.
                if (list.any { it.network == "instagram" }) {
                    val account = repo.igAccount
                    igPut(account) { it.copy(stories = repo.igSeenHere(it.stories)) }
                    scope.launch {
                        delay(4000)
                        if (viewing != null) return@launch
                        val fresh = runCatching { repo.igStories() }.getOrNull() ?: return@launch
                        val kept = igPut(account) { v ->
                            v.copy(stories = fresh.map { g -> if (!g.allSeen && v.stories.any { it.sender == g.sender && it.allSeen && it.latestTs >= g.latestTs }) g.copy(allSeen = true) else g })
                        }
                        if (kept) InboxMemory.igReadAt = android.os.SystemClock.elapsedRealtime()
                    }
                }
            }
        }
        if (showUpdateDialog) updateRelease?.let { rel ->
            UpdateDialog(rel) { showUpdateDialog = false }
        }
        if (newFolderDialog) FolderEditor(null, done = { newFolderDialog = false; selectedFolder = it; chip = Chip.ALL }) { newFolderDialog = false }
        folderDialogRoom?.let { r -> ChatFoldersSheet(listOf(r)) { folderDialogRoom = null } }
        if (folderPick) ChatFoldersSheet(all.orEmpty().filter { it.id in selected }) { folderPick = false; selected = emptySet() }
        renameDialogRoom?.let { targetRoom ->
            var alias by remember(targetRoom.id) { mutableStateOf(Prefs.customChatName(context, targetRoom.id).ifEmpty { targetRoom.name }) }
            fun save() {
                val clean = alias.trim()
                Prefs.setCustomChatName(context, targetRoom.id, if (clean == targetRoom.name) "" else clean)
            }
            MosaikSheet(title = tr("Set custom name"), onDismiss = { renameDialogRoom = null }) { sheet ->
                SheetCard {
                    SheetField(alias, { alias = it }, tr("Custom name (local only)"), onDone = { sheet.close { save() } })
                }
                SheetButton(tr("Save"), onClick = { sheet.close { save() } })
                // As before: this button also clears the custom name.
                SheetButton(tr("Cancel"), onClick = { sheet.close { Prefs.setCustomChatName(context, targetRoom.id, "") } }, primary = false)
            }
        }
    }
}

/** Filters above the chat list, as WhatsApp, Telegram and Beeper have them. */
private enum class Chip(val label: String) {
    ALL("All"), UNREAD("Unread"), UNANSWERED("Unanswered"), FAVOURITES("Favourites"), GROUPS("Groups"), PERSONAL("Personal"), LOW_PRIORITY("Low priority"), SNOOZED("Snoozed");

    fun keeps(r: Room): Boolean = when (this) {
        ALL -> true
        UNREAD -> r.hasUnread
        UNANSWERED -> !r.previewMine && r.lastTs > 0 && !isSnapNotice(r.preview)
        FAVOURITES -> r.pinned
        GROUPS -> !r.isDm
        PERSONAL -> r.isDm
        LOW_PRIORITY, SNOOZED -> true
    }
}

private fun chipsFor(app: String): List<Chip> = when (app) {
    "whatsapp" -> listOf(Chip.ALL, Chip.UNREAD, Chip.FAVOURITES, Chip.GROUPS)
    "telegram" -> listOf(Chip.ALL, Chip.UNREAD, Chip.PERSONAL, Chip.GROUPS)
    "" -> listOf(Chip.ALL, Chip.UNREAD, Chip.UNANSWERED, Chip.PERSONAL, Chip.GROUPS)
    "snapchat" -> listOf(Chip.UNREAD, Chip.GROUPS)
    else -> emptyList()
}

@Composable
private fun SkinChip(label: String, selected: Boolean, onClick: () -> Unit) {
    val skin = LocalSkin.current
    val apple = skin.id.isEmpty()
    Box(
        Modifier.clip(RoundedCornerShape(50))
            .background(
                when {
                    apple && selected -> skin.accent
                    apple -> AppleColors.card(skin.dark)
                    selected -> skin.accent.copy(alpha = 0.22f)
                    else -> androidx.compose.ui.graphics.Color.Transparent
                },
            )
            .then(
                if (apple) Modifier
                else Modifier.border(1.dp, if (selected) androidx.compose.ui.graphics.Color.Transparent else skin.surfaceHigh, RoundedCornerShape(50))
            )
            .clickable(onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 7.dp),
    ) {
        Text(
            tr(label),
            color = when {
                apple && selected -> skin.onAccent
                selected -> skin.accent
                else -> skin.textDim
            },
            fontWeight = FontWeight.SemiBold,
            style = MaterialTheme.typography.labelLarge,
        )
    }
}

@Composable
private fun SectionTitle(text: String) {
    Text(
        text, fontWeight = FontWeight.Bold, style = MaterialTheme.typography.titleSmall,
        modifier = Modifier.padding(start = 16.dp, top = 8.dp),
    )
}

/** A round button of the title bar or the search line: one size, one look. */
@Composable
private fun HeaderButton(
    onClick: () -> Unit,
    active: Boolean = false,
    activeColor: Color = Color.Unspecified,
    content: @Composable androidx.compose.foundation.layout.BoxScope.() -> Unit,
) {
    val skin = LocalSkin.current
    val on = active && activeColor != Color.Unspecified
    Box(
        Modifier.size(34.dp).clip(CircleShape)
            .background(if (on) activeColor.copy(alpha = 0.18f) else AppleColors.card(skin.dark))
            .border(0.5.dp, if (on) activeColor.copy(alpha = 0.45f) else AppleColors.separator(skin.dark), CircleShape)
            .clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
        content = content,
    )
}

/** Apple iOS-style rounded search bar (or classic pill on native skins). */
@Composable
private fun SearchPill(
    placeholder: String,
    appleStyle: Boolean = true,
    trailing: (@Composable () -> Unit)? = null,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) {
    val skin = LocalSkin.current
    Row(
        modifier
            .clip(RoundedCornerShape(if (appleStyle) 12.dp else 50.dp))
            .background(if (appleStyle) AppleColors.searchFill(skin.dark) else skin.surfaceHigh)
            .clickable(onClick = onClick)
            .padding(start = 12.dp, end = if (trailing != null) 8.dp else 14.dp, top = 7.dp, bottom = 7.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Default.Search, contentDescription = null, tint = skin.textDim, modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(8.dp))
        Text(placeholder, color = skin.textDim, maxLines = 1, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
        if (trailing != null) {
            Spacer(Modifier.width(8.dp))
            trailing()
        }
    }
}

@Composable
private fun ActiveFilterPill(label: String, onClear: () -> Unit) {
    val skin = LocalSkin.current
    Row(
        Modifier.height(26.dp)
            .clip(CircleShape)
            .background(skin.accent.copy(alpha = 0.14f))
            .border(0.5.dp, skin.accent.copy(alpha = 0.35f), CircleShape)
            .clickable(onClick = onClear)
            .padding(start = 10.dp, end = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text(
            label,
            color = skin.accent,
            style = MaterialTheme.typography.labelMedium,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
        )
        Icon(
            Icons.Default.Close,
            contentDescription = tr("Clear"),
            tint = skin.accent,
            modifier = Modifier.size(13.dp),
        )
    }
}

/**
 * Apple A · iOS 26 Floating Liquid Glass Network Spacebar at the bottom of the screen.
 * Icons-only floating dock with animated active highlight circle, subtle haptic tick and compact unread badges.
 */
@Composable
private fun AppDock(
    apps: List<String>,
    current: String,
    rooms: List<Room>,
    showSnapsInAll: Boolean,
    hiddenFromAll: Set<String> = emptySet(),
    /** A rail on the side (wide list pane) instead of a bar at the bottom. */
    vertical: Boolean = false,
    modifier: Modifier = Modifier,
    pick: (String) -> Unit,
) {
    val skin = LocalSkin.current
    val haptic = LocalHapticFeedback.current
    val dockItems = remember(apps) { listOf("") + apps }
    val scrollEnabled = dockItems.size > 6
    val item: @Composable (String) -> Unit = { id ->
        val selected = id == current
        val unread = rooms.count {
            if (id == "") it.network !in hiddenFromAll && it.shownInAll(showSnapsInAll) && it.unreadInAll(showSnapsInAll) && !it.muted && !it.request
            else it.network == id && it.hasUnread && !it.muted && !it.request
        }
        val activeBg by animateColorAsState(
            targetValue = when {
                selected && skin.dark -> Color.White.copy(alpha = 0.16f)
                selected -> Color.Black.copy(alpha = 0.09f)
                else -> Color.Transparent
            },
            animationSpec = tween(180),
            label = "dockBg",
        )
        val iconScale by animateFloatAsState(
            targetValue = if (selected) 1.08f else 0.94f,
            animationSpec = spring(dampingRatio = 0.72f, stiffness = 520f),
            label = "dockScale",
        )
        val interaction = remember { MutableInteractionSource() }
        Box(
            Modifier
                .size(44.dp)
                .clip(CircleShape)
                .background(activeBg)
                .clickable(interactionSource = interaction, indication = null) {
                    haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    pick(if (selected) "" else id)
                },
            contentAlignment = Alignment.Center,
        ) {
            Box(Modifier.graphicsLayer { scaleX = iconScale; scaleY = iconScale }) {
                NetworkIcon(id, 28.dp)
                if (unread > 0) {
                    Box(
                        Modifier.align(Alignment.TopEnd).offset(x = 5.dp, y = (-4).dp)
                            .clip(CircleShape)
                            .background(AppleColors.iosRed(skin.dark))
                            .border(1.dp, AppleColors.glassFill(skin.dark), CircleShape)
                            .padding(horizontal = 4.dp, vertical = 0.5.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            if (unread > 99) "99+" else unread.toString(),
                            color = Color.White,
                            fontSize = 9.dp.fixedSp(),
                            lineHeight = 11.dp.fixedSp(),
                            fontWeight = FontWeight.Bold,
                        )
                    }
                }
            }
        }
    }
    LiquidGlassCapsule(
        modifier = if (vertical) modifier.width(56.dp) else modifier.height(56.dp),
        dark = skin.dark,
    ) {
        if (vertical) {
            Column(
                Modifier.verticalScroll(rememberScrollState()).padding(vertical = 6.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) { dockItems.forEach { item(it) } }
        } else {
            Row(
                Modifier.fillMaxSize()
                    .then(if (scrollEnabled) Modifier.horizontalScroll(rememberScrollState()) else Modifier)
                    .padding(horizontal = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = if (scrollEnabled) Arrangement.spacedBy(4.dp) else Arrangement.SpaceEvenly,
            ) { dockItems.forEach { item(it) } }
        }
    }
}

/** Beeper-style Apple ModalBottomSheet for filtering, sorting, and controlling "All" inbox visibility. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun InboxFilterSheet(
    apps: List<String>,
    currentChip: Chip,
    selectedFolder: String?,
    folders: List<String>,
    snoozedCount: Int,
    lowPriorityCount: Int,
    inboxSort: String,
    hiddenFromAll: Set<String>,
    showSnapsInAll: Boolean,
    onSelectChip: (Chip) -> Unit,
    onSelectFolder: (String?) -> Unit,
    onNewFolder: () -> Unit,
    onManageFolders: () -> Unit,
    onSelectSort: (String) -> Unit,
    onToggleHiddenNetwork: (String, Boolean) -> Unit,
    onToggleSnapsInAll: (Boolean) -> Unit,
    onDismiss: () -> Unit,
) {
    val skin = LocalSkin.current
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = AppleColors.groupedBg(skin.dark),
    ) {
        Column(
            Modifier.fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .navigationBarsPadding()
                .padding(horizontal = 16.dp)
                .padding(bottom = 20.dp),
        ) {
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 2.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    tr("Sort & Filter"),
                    style = MaterialTheme.typography.titleLarge,
                    fontWeight = FontWeight.Bold,
                    color = skin.text,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    tr("Done"),
                    style = MaterialTheme.typography.bodyLarge,
                    fontWeight = FontWeight.SemiBold,
                    color = skin.accent,
                    modifier = Modifier.clip(RoundedCornerShape(8.dp))
                        .clickable(onClick = onDismiss)
                        .padding(horizontal = 8.dp, vertical = 4.dp),
                )
            }

            IosSectionHeader(tr("Filter"))
            val filterOptions = listOf(
                Triple(Chip.ALL, "All", Icons.Default.Inbox to skin.accent),
                Triple(Chip.PERSONAL, "DMs only", Icons.Default.Person to AppleColors.iosGreen(skin.dark)),
                Triple(Chip.GROUPS, "Groups only", Icons.Default.Groups to AppleColors.iosIndigo(skin.dark)),
                Triple(Chip.UNREAD, "Unread", Icons.Default.MarkChatUnread to AppleColors.iosOrange(skin.dark)),
                Triple(Chip.UNANSWERED, "Unanswered", Icons.AutoMirrored.Filled.Reply to AppleColors.iosPurple(skin.dark)),
            )
            IosGroupedCard(dark = skin.dark) {
                filterOptions.forEachIndexed { idx, (option, label, iconPair) ->
                    val selected = selectedFolder == null && currentChip == option
                    IosSettingsRow(
                        title = tr(label),
                        icon = iconPair.first,
                        iconColor = iconPair.second,
                        showChevron = false,
                        trailing = if (selected) ({
                            Icon(Icons.Default.Check, contentDescription = null, tint = skin.accent, modifier = Modifier.size(20.dp))
                        }) else null,
                        onClick = { onSelectChip(option) },
                    )
                    if (idx < filterOptions.lastIndex) IosInsetDivider(startIndent = 56.dp, dark = skin.dark)
                }
            }

            IosSectionHeader(tr("Folders & views"))
            IosGroupedCard(dark = skin.dark) {
                var hasRow = false
                if (snoozedCount > 0) {
                    val selected = selectedFolder == null && currentChip == Chip.SNOOZED
                    IosSettingsRow(
                        title = tr("Snoozed (%1\$s)", snoozedCount),
                        icon = Icons.Default.Schedule,
                        iconColor = AppleColors.iosOrange(skin.dark),
                        showChevron = false,
                        trailing = if (selected) ({
                            Icon(Icons.Default.Check, contentDescription = null, tint = skin.accent, modifier = Modifier.size(20.dp))
                        }) else null,
                        onClick = { onSelectChip(if (selected) Chip.ALL else Chip.SNOOZED); onDismiss() },
                    )
                    hasRow = true
                }
                if (lowPriorityCount > 0) {
                    if (hasRow) IosInsetDivider(startIndent = 56.dp, dark = skin.dark)
                    val selected = selectedFolder == null && currentChip == Chip.LOW_PRIORITY
                    IosSettingsRow(
                        title = tr("Low priority (%1\$s)", lowPriorityCount),
                        icon = Icons.Default.LowPriority,
                        iconColor = skin.textDim,
                        showChevron = false,
                        trailing = if (selected) ({
                            Icon(Icons.Default.Check, contentDescription = null, tint = skin.accent, modifier = Modifier.size(20.dp))
                        }) else null,
                        onClick = { onSelectChip(if (selected) Chip.ALL else Chip.LOW_PRIORITY); onDismiss() },
                    )
                    hasRow = true
                }
                folders.forEach { f ->
                    if (hasRow) IosInsetDivider(startIndent = 56.dp, dark = skin.dark)
                    val selected = selectedFolder == f
                    val ctx = LocalContext.current
                    IosSettingsRow(
                        title = f,
                        leading = { FolderBadge(FolderStore.info(ctx, f), 29.dp) },
                        showChevron = false,
                        trailing = if (selected) ({
                            Icon(Icons.Default.Check, contentDescription = null, tint = skin.accent, modifier = Modifier.size(20.dp))
                        }) else null,
                        onClick = { onSelectFolder(if (selected) null else f); onDismiss() },
                    )
                    hasRow = true
                }
                if (hasRow) IosInsetDivider(startIndent = 56.dp, dark = skin.dark)
                IosSettingsRow(
                    title = tr("New folder"),
                    icon = Icons.Default.Add,
                    iconColor = skin.accent,
                    showChevron = false,
                    onClick = { onDismiss(); onNewFolder() },
                )
                IosInsetDivider(startIndent = 56.dp, dark = skin.dark)
                IosSettingsRow(
                    title = tr("Manage folders"),
                    subtitle = tr("Order, rules, one message to a whole folder"),
                    icon = Icons.Default.Folder,
                    iconColor = AppleColors.iosIndigo(skin.dark),
                    onClick = onManageFolders,
                )
            }

            IosSectionHeader(tr("Sort order"))
            val sortOptions = listOf(
                Triple("recent", "Most recent", Icons.Default.Schedule to skin.accent),
                Triple("unread_first", "Unread first", Icons.Default.MarkChatUnread to AppleColors.iosRed(skin.dark)),
                Triple("network", "By network", Icons.AutoMirrored.Filled.ViewList to AppleColors.iosIndigo(skin.dark)),
            )
            IosGroupedCard(dark = skin.dark) {
                sortOptions.forEachIndexed { idx, (mode, label, iconPair) ->
                    val selected = inboxSort == mode
                    IosSettingsRow(
                        title = tr(label),
                        icon = iconPair.first,
                        iconColor = iconPair.second,
                        showChevron = false,
                        trailing = if (selected) ({
                            Icon(Icons.Default.Check, contentDescription = null, tint = skin.accent, modifier = Modifier.size(20.dp))
                        }) else null,
                        onClick = { onSelectSort(mode) },
                    )
                    if (idx < sortOptions.lastIndex) IosInsetDivider(startIndent = 56.dp, dark = skin.dark)
                }
            }

            if (apps.isNotEmpty()) {
                IosSectionHeader(tr("Inbox visibility"))
                IosGroupedCard(dark = skin.dark) {
                    apps.forEachIndexed { idx, net ->
                        val visibleInAll = net !in hiddenFromAll
                        IosSettingsRow(
                            title = Networks.name(net),
                            leading = { NetworkIcon(net, 28.dp) },
                            showChevron = false,
                            trailing = {
                                IosSwitch(
                                    checked = visibleInAll,
                                    onCheckedChange = { show -> onToggleHiddenNetwork(net, !show) },
                                    dark = skin.dark,
                                )
                            },
                            onClick = { onToggleHiddenNetwork(net, visibleInAll) },
                        )
                        if (idx < apps.lastIndex || "snapchat" in apps) {
                            IosInsetDivider(startIndent = 56.dp, dark = skin.dark)
                        }
                    }
                    if ("snapchat" in apps) {
                        IosSettingsRow(
                            title = tr("Show Snaps in All"),
                            subtitle = tr("Hidden by default to keep your main inbox clean"),
                            icon = Icons.Outlined.PhotoCamera,
                            iconColor = AppleColors.iosYellow(skin.dark),
                            showChevron = false,
                            trailing = {
                                IosSwitch(
                                    checked = showSnapsInAll,
                                    onCheckedChange = onToggleSnapsInAll,
                                    dark = skin.dark,
                                )
                            },
                            onClick = { onToggleSnapsInAll(!showSnapsInAll) },
                        )
                    }
                }
            }
        }
    }
}

/** One line of the inbox: a chat, or a community holding its groups (shown when opened). */
private sealed interface InboxEntry {
    data class Chat(val room: Room) : InboxEntry
    data class Community(val id: String, val name: String, val avatar: String, val network: String, val groups: List<Room>) : InboxEntry
}

/** Groups of a community are gathered under it, at the place of its most recent group. */
private fun inboxEntries(rooms: List<Room>): List<InboxEntry> {
    val byCommunity = rooms.filter { it.communityId.isNotEmpty() }.groupBy { it.communityId }
    val placed = mutableSetOf<String>()
    return rooms.mapNotNull { r ->
        when {
            r.communityId.isEmpty() -> InboxEntry.Chat(r)
            placed.add(r.communityId) -> {
                // Announcements first, as WhatsApp lists a community's groups.
                val groups = byCommunity.getValue(r.communityId).sortedByDescending { it.communityRole == "announcement" }
                InboxEntry.Community(r.communityId, r.community.ifEmpty { "Community" }, r.communityAvatar, r.network, groups)
            }
            else -> null
        }
    }
}

/** Discord servers in a row (unread and mentions first, then the most recent): a tap opens the
 *  server's channels in a sheet. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun DiscordServerStrip(repo: Repo, servers: List<InboxEntry.Community>, openRoom: (String) -> Unit, markRead: (Room) -> Unit) {
    val skin = LocalSkin.current
    var open by remember { mutableStateOf<String?>(null) }
    val ordered = remember(servers) {
        servers.sortedWith(
            compareByDescending<InboxEntry.Community> { c -> c.groups.sumOf { it.mentionUnread } > 0 }
                .thenByDescending { c -> c.groups.any { serverChannelUnread(it) } }
                .thenByDescending { c -> c.groups.maxOf { it.lastTs } },
        )
    }
    androidx.compose.foundation.lazy.LazyRow(
        Modifier.fillMaxWidth().padding(top = 2.dp, bottom = 6.dp),
        contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        items(ordered, key = { it.id }) { c ->
            val mentions = c.groups.sumOf { it.mentionUnread }
            val unread = mentions > 0 || c.groups.any { serverChannelUnread(it) }
            Column(
                Modifier.width(68.dp).clip(RoundedCornerShape(12.dp)).clickable { open = c.id }.padding(vertical = 4.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Box {
                    // Already in the Discord tab: no network badge on the icon.
                    Avatar(repo, c.name, c.avatar, "", 52.dp)
                    if (mentions > 0) Box(
                        Modifier.align(Alignment.TopEnd).offset(x = 5.dp, y = (-4).dp).clip(CircleShape)
                            .background(Color(0xFFF23F43)).padding(horizontal = 5.dp),
                    ) { Text(if (mentions > 99) "99+" else "$mentions", color = Color.White, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.Bold) }
                    else if (unread) Box(Modifier.align(Alignment.TopEnd).offset(x = 3.dp, y = (-3).dp).size(12.dp).clip(CircleShape).background(skin.accent))
                }
                Text(
                    c.name, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.labelSmall,
                    color = if (unread) skin.text else skin.textDim, fontWeight = if (unread) FontWeight.SemiBold else FontWeight.Normal,
                    modifier = Modifier.padding(top = 4.dp),
                )
            }
        }
    }
    val shown = ordered.firstOrNull { it.id == open }
    if (shown != null) ModalBottomSheet(
        onDismissRequest = { open = null },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = false),
        containerColor = skin.surface,
    ) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = 24.dp)) {
            Text(shown.name, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, color = skin.text, modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp))
            DiscordChannelList(shown.groups, markRead) { open = null; openRoom(it.id) }
        }
    }
}

/** Unread as the server rail shows it: a muted channel doesn't count (its mentions do). */
private fun serverChannelUnread(r: Room): Boolean = r.markedUnread || (!r.muted && (r.hasNew || r.unread > 0))

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun CommunityRow(repo: Repo, c: InboxEntry.Community, open: Boolean, picking: Boolean = false, markAllRead: () -> Unit, toggle: () -> Unit) {
    val latest = c.groups.maxBy { it.lastTs }
    val unread = c.groups.sumOf { it.unread }
    val bold = unread > 0 || c.groups.any { it.markedUnread || it.hasNew }
    val discord = c.id.startsWith("discord:")
    var menu by remember { mutableStateOf(false) }
    val haptics = rememberHaptics()
    // A long press reads all its chats (on the network too).
    DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
        DropdownMenuItem(text = { Text(tr("Mark all as read")) }, onClick = { menu = false; markAllRead() })
    }
    // Same margins, dot column and picture size as a chat's row, so both line up in the list.
    val skin = LocalSkin.current
    val appleRow = skin.id.isEmpty()
    // Snapchat's list has its own row (SnapRoomRow): its margins and picture size here too.
    val snap = skin.list == ListStyle.SNAPCHAT
    val tight = skin.list == ListStyle.INSTAGRAM || appleRow || snap
    Row(
        Modifier.fillMaxWidth().combinedClickable(onClick = toggle, hapticFeedbackEnabled = false, onLongClick = { haptics.longPress(); menu = true }).padding(
            start = if (appleRow) 6.dp else if (skin.list == ListStyle.DISCORD || snap) 14.dp else 16.dp,
            end = if (snap) 10.dp else 14.dp, top = if (tight) 9.dp else 11.dp, bottom = if (tight) 9.dp else 11.dp,
        ),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        // While chats are being chosen, their rows hold a wider tick column.
        if (appleRow) Box(Modifier.width(if (picking) 34.dp else 18.dp), contentAlignment = Alignment.Center) {
            if (bold && !picking) Box(Modifier.size(9.dp).clip(CircleShape).background(skin.accent))
        }
        // A community's picture is a rounded square, as in WhatsApp (a server's too, as in Discord).
        Avatar(repo, c.name, c.avatar, c.network, if (snap) 54.dp else rowAvatarSize(skin), shape = RoundedCornerShape(14.dp))
        Spacer(Modifier.width(if (snap) 14.dp else 12.dp))
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    c.name, fontWeight = if (bold) FontWeight.Bold else FontWeight.Normal,
                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                )
                Text(formatTime(latest.lastTs), style = MaterialTheme.typography.labelSmall, modifier = Modifier.padding(start = 8.dp))
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                val from = when {
                    latest.previewMine -> tr("You: ")
                    latest.previewFrom.isNotEmpty() -> tr("%1\$s: ", latest.previewFrom)
                    else -> ""
                }
                Text(
                    if (open) tr(if (discord) "%1\$s channels" else "%1\$s groups", c.groups.size)
                    else tr("%1\$s · %2\$s%3\$s", if (latest.communityRole == "announcement") tr("Announcements") else latest.name, from, latest.shownPreview),
                    style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                )
                if (unread > 0) {
                    Box(
                        Modifier.padding(start = 8.dp).clip(CircleShape).background(MaterialTheme.colorScheme.primary)
                            .padding(horizontal = 7.dp, vertical = 1.dp),
                    ) {
                        Text(tr("%1\$s", unread), color = MaterialTheme.colorScheme.onPrimary, style = MaterialTheme.typography.labelSmall)
                    }
                }
                val chevronRot by androidx.compose.animation.core.animateFloatAsState(
                    targetValue = if (open) 180f else 0f,
                    animationSpec = androidx.compose.animation.core.tween(200),
                    label = "commChevron",
                )
                Icon(
                    Icons.Default.ExpandMore,
                    contentDescription = if (open) tr("Hide groups") else tr("Show groups"),
                    modifier = Modifier.padding(start = 4.dp).graphicsLayer { rotationZ = chevronRot },
                )
            }
        }
    }
}

private const val HOUR_MS = 3_600_000L

/** The picture size of a row in the chat list, for this look. */
private fun rowAvatarSize(skin: Skin) = when {
    skin.id.isEmpty() -> 52.dp
    skin.list == ListStyle.INSTAGRAM -> 58.dp
    skin.list == ListStyle.DISCORD -> 46.dp
    else -> 55.dp
}

@Composable
private fun QuickSheetPill(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    label: String,
    active: Boolean,
    dark: Boolean,
    accent: Color,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) {
    val skin = LocalSkin.current
    Column(
        modifier = modifier
            .clip(RoundedCornerShape(14.dp))
            .background(if (active) accent.copy(alpha = 0.16f) else AppleColors.card(dark))
            .clickable(onClick = onClick)
            .padding(vertical = 12.dp, horizontal = 8.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        Icon(
            icon,
            contentDescription = label,
            tint = if (active) accent else skin.text,
            modifier = Modifier.size(21.dp),
        )
        Text(
            label,
            style = MaterialTheme.typography.labelMedium,
            fontWeight = FontWeight.SemiBold,
            color = if (active) accent else skin.text,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@OptIn(ExperimentalFoundationApi::class, ExperimentalMaterial3Api::class)
@Composable
private fun RoomRow(
    repo: Repo, room: Room, onClick: () -> Unit, onPin: () -> Unit, onArchive: () -> Unit,
    onMute: (Long) -> Unit = {}, showCommunity: Boolean = true, showNetwork: Boolean = true,
    /** The account the chat is on, shown when its network has several ("" otherwise). */
    account: String = "",
    draft: String = "",
    snoozedUntil: Long? = null,
    lowPriority: Boolean = false,
    showDivider: Boolean = false,
    onSnooze: (Long) -> Unit = {},
    onUnsnooze: () -> Unit = {},
    onToggleLowPriority: () -> Unit = {},
    onFolders: () -> Unit = {},
    onRename: () -> Unit = {},
    /** Choosing several chats: chosen or not (null: not choosing). */
    picked: Boolean? = null,
    onSelect: (() -> Unit)? = null,
) {
    val skin = LocalSkin.current
    val appleRow = skin.id.isEmpty()
    val unread = room.hasUnread
    var menu by remember { mutableStateOf(false) }
    var showMutePicker by remember { mutableStateOf(false) }
    var confirmAction by remember { mutableStateOf<String?>(null) }
    val rowScope = rememberCoroutineScope()
    val rowContext = LocalContext.current
    val haptics = rememberHaptics()
    val customName = remember(room.id, Prefs.uiVersion.collectAsState().value) {
        Prefs.customChatName(rowContext, room.id)
    }
    // Under its community, the announcements group is "Announcements" (its name is the community's).
    val displayName = customName.ifEmpty {
        if (!showCommunity && room.communityRole == "announcement") tr("Announcements") else room.name.ifEmpty { tr("Unnamed chat") }
    }
    if (menu) {
        val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
        val dismissSheet: () -> Unit = { menu = false; showMutePicker = false }
        ModalBottomSheet(
            onDismissRequest = dismissSheet,
            sheetState = sheetState,
            containerColor = AppleColors.groupedBg(skin.dark),
        ) {
            Column(
                Modifier.fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .navigationBarsPadding()
                    .padding(horizontal = 16.dp)
                    .padding(bottom = 20.dp),
            ) {
                // Header: Avatar + display name + network badge
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Avatar(repo, displayName, room.avatar, room.network, 48.dp)
                    Spacer(Modifier.width(12.dp))
                    Column(Modifier.weight(1f)) {
                        Text(
                            displayName,
                            style = MaterialTheme.typography.titleMedium,
                            fontWeight = FontWeight.Bold,
                            color = skin.text,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Spacer(Modifier.height(3.dp))
                        Row(
                            Modifier.clip(CircleShape)
                                .background(AppleColors.card(skin.dark))
                                .padding(horizontal = 8.dp, vertical = 2.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(5.dp),
                        ) {
                            NetworkIcon(room.network, 13.dp)
                            Text(
                                Networks.name(room.network),
                                style = MaterialTheme.typography.labelSmall,
                                fontWeight = FontWeight.Medium,
                                color = skin.textDim,
                            )
                        }
                    }
                }

                Spacer(Modifier.height(14.dp))

                // 3 Quick Pill Buttons: Pin / Mute / Archive
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    QuickSheetPill(
                        icon = Icons.Default.PushPin,
                        label = if (room.pinned) tr("Unpin") else tr("Pin"),
                        active = room.pinned,
                        dark = skin.dark,
                        accent = skin.accent,
                        modifier = Modifier.weight(1f),
                    ) { dismissSheet(); onPin() }
                    QuickSheetPill(
                        icon = if (room.muted) Icons.Default.NotificationsActive else Icons.Default.NotificationsOff,
                        label = if (room.muted) tr("Unmute") else tr("Mute"),
                        active = room.muted || showMutePicker,
                        dark = skin.dark,
                        accent = AppleColors.iosOrange(skin.dark),
                        modifier = Modifier.weight(1f),
                    ) {
                        if (room.muted) { dismissSheet(); onMute(0) }
                        else showMutePicker = !showMutePicker
                    }
                    QuickSheetPill(
                        icon = if (room.archived) Icons.Default.Unarchive else Icons.Default.Archive,
                        label = if (room.archived) tr("Unarchive") else tr("Archive"),
                        active = room.archived,
                        dark = skin.dark,
                        accent = AppleColors.iosIndigo(skin.dark),
                        modifier = Modifier.weight(1f),
                    ) { dismissSheet(); onArchive() }
                }

                // Inline Mute duration chips (zero nested dropdowns!)
                AnimatedVisibility(visible = showMutePicker && !room.muted) {
                    Row(
                        Modifier.fillMaxWidth().padding(top = 10.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        app.omnichat.ChatMute.choices.forEach { (label, span) ->
                            Box(
                                Modifier.weight(1f)
                                    .clip(RoundedCornerShape(12.dp))
                                    .background(AppleColors.card(skin.dark))
                                    .border(0.5.dp, AppleColors.separator(skin.dark), RoundedCornerShape(12.dp))
                                    .clickable {
                                        dismissSheet()
                                        onMute(app.omnichat.ChatMute.until(span, System.currentTimeMillis()))
                                    }
                                    .padding(vertical = 10.dp, horizontal = 6.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(
                                    tr(label),
                                    style = MaterialTheme.typography.labelMedium,
                                    fontWeight = FontWeight.SemiBold,
                                    color = skin.text,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                }

                Spacer(Modifier.height(14.dp))

                // Grouped iOS Actions Card
                IosGroupedCard(dark = skin.dark) {
                    if (onSelect != null && appleRow) {
                        IosSettingsRow(
                            title = tr("Select several"),
                            icon = Icons.Default.Check,
                            iconColor = skin.accent,
                            showChevron = false,
                            onClick = { dismissSheet(); onSelect() },
                        )
                        IosInsetDivider(startIndent = 56.dp, dark = skin.dark)
                    }
                    if (room.network == "snapchat" && room.snapsNew > 0) {
                        IosSettingsRow(
                            title = tr("Mark all Snaps as viewed"),
                            icon = Icons.Default.DoneAll,
                            iconColor = AppleColors.iosYellow(skin.dark),
                            showChevron = false,
                            onClick = {
                                dismissSheet()
                                rowScope.launch {
                                    runCatching { repo.snapViewAll(room.id) }
                                        .onSuccess { n -> if (n > 0) Banner.done(if (n == 1) tr("1 Snap marked as viewed") else tr("%1\$s Snaps marked as viewed", n)) }
                                        .onFailure { Banner.error(it.shown ?: "") }
                                }
                            },
                        )
                        IosInsetDivider(startIndent = 56.dp, dark = skin.dark)
                    }
                    // Read on purpose (also in ghost mode, where opening the chat leaves it unread).
                    if (room.hasUnread && room.network != "discord") {
                        IosSettingsRow(
                            title = tr("Mark as read on %1\$s", Networks.name(room.network)),
                            icon = Icons.Default.MarkChatRead,
                            iconColor = AppleColors.iosGreen(skin.dark),
                            showChevron = false,
                            onClick = {
                                dismissSheet()
                                rowScope.launch {
                                    runCatching { repo.markReadNetwork(room.id) }.onSuccess {
                                        Banner.done(tr("Marked as read"), undo = { OmniApp.instance.scope.launch { runCatching { repo.setMarkedUnread(room.id, true) } } })
                                    }
                                }
                            },
                        )
                        IosInsetDivider(startIndent = 56.dp, dark = skin.dark)
                    }
                    val toggleGhost: () -> Unit = {
                        if (room.ghost) {
                            dismissSheet()
                            rowScope.launch { runCatching { repo.setRoomGhost(room.id, false) } }
                        } else {
                            dismissSheet()
                            Upsell.gate(Upsell.Perk.GHOST_READ) {
                                rowScope.launch {
                                    runCatching { repo.setRoomGhost(room.id, true) }
                                        .onFailure { Banner.error(it.shown ?: "") }
                                }
                            }
                        }
                    }
                    IosSettingsRow(
                        title = if (room.ghost) tr("Turn off ghost mode in this chat") else tr("Ghost mode in this chat"),
                        icon = Icons.Default.VisibilityOff,
                        iconColor = AppleColors.iosPurple(skin.dark),
                        showChevron = false,
                        trailing = { IosSwitch(checked = room.ghost, onCheckedChange = { toggleGhost() }, dark = skin.dark) },
                        onClick = toggleGhost,
                    )
                    IosInsetDivider(startIndent = 56.dp, dark = skin.dark)
                    IosSettingsRow(
                        title = tr("Set custom name"),
                        valueText = customName,
                        icon = Icons.Default.Edit,
                        iconColor = skin.accent,
                        onClick = { dismissSheet(); onRename() },
                    )
                    IosInsetDivider(startIndent = 56.dp, dark = skin.dark)
                    if (snoozedUntil != null) {
                        IosSettingsRow(
                            title = tr("Unsnooze"),
                            subtitle = tr("Snoozed until %1\$s", formatTime(snoozedUntil)),
                            icon = Icons.Default.Schedule,
                            iconColor = AppleColors.iosOrange(skin.dark),
                            showChevron = false,
                            onClick = { dismissSheet(); onUnsnooze() },
                        )
                    } else {
                        Column(Modifier.fillMaxWidth()) {
                            IosSettingsRow(
                                title = tr("Snooze…"),
                                icon = Icons.Default.Schedule,
                                iconColor = AppleColors.iosOrange(skin.dark),
                                showChevron = false,
                                onClick = null,
                            )
                            Row(
                                Modifier.fillMaxWidth()
                                    .horizontalScroll(rememberScrollState())
                                    .padding(start = 56.dp, end = 14.dp, bottom = 12.dp),
                                horizontalArrangement = Arrangement.spacedBy(7.dp),
                            ) {
                                SnoozeStore.presets().forEach { (label, at) ->
                                    Box(
                                        Modifier.clip(CircleShape)
                                            .background(AppleColors.cardSecondary(skin.dark))
                                            .clickable { dismissSheet(); onSnooze(at) }
                                            .padding(horizontal = 11.dp, vertical = 6.dp),
                                    ) {
                                        Text(
                                            label,
                                            style = MaterialTheme.typography.labelMedium,
                                            fontWeight = FontWeight.Medium,
                                            color = skin.text,
                                        )
                                    }
                                }
                            }
                        }
                    }
                    IosInsetDivider(startIndent = 56.dp, dark = skin.dark)
                    IosSettingsRow(
                        title = tr("Folders…"),
                        icon = Icons.Default.Folder,
                        iconColor = AppleColors.iosIndigo(skin.dark),
                        onClick = { dismissSheet(); onFolders() },
                    )
                    IosInsetDivider(startIndent = 56.dp, dark = skin.dark)
                    IosSettingsRow(
                        title = if (lowPriority) tr("Move to inbox") else tr("Low priority"),
                        icon = Icons.Default.LowPriority,
                        iconColor = skin.textDim,
                        showChevron = false,
                        onClick = { dismissSheet(); onToggleLowPriority() },
                    )
                    // A read chat back to unread, as a reminder: kept low and plain on purpose.
                    if (!room.hasUnread) {
                        IosInsetDivider(startIndent = 56.dp, dark = skin.dark)
                        IosSettingsRow(
                            title = tr("Mark as unread"),
                            icon = Icons.Default.MarkChatUnread,
                            iconColor = skin.textDim,
                            showChevron = false,
                            onClick = {
                                dismissSheet()
                                rowScope.launch {
                                    runCatching { repo.setMarkedUnread(room.id, true) }
                                        .onSuccess { Banner.done(tr("Marked as unread"), undo = { OmniApp.instance.scope.launch { runCatching { repo.setMarkedUnread(room.id, false) } } }) }
                                        .onFailure { Banner.error(it.shown ?: tr("It didn't work")) }
                                }
                            },
                        )
                    }
                }
                Spacer(Modifier.height(14.dp))
                // Leave a group (on the network) and delete the chat (here), each after a confirmation.
                IosGroupedCard(dark = skin.dark) {
                    if (!room.isDm && room.network in setOf("whatsapp", "telegram", "discord")) {
                        IosSettingsRow(
                            title = tr("Leave group"),
                            icon = Icons.AutoMirrored.Filled.ExitToApp,
                            iconColor = AppleColors.iosRed(skin.dark),
                            showChevron = false,
                            onClick = { dismissSheet(); confirmAction = "leave" },
                        )
                        IosInsetDivider(startIndent = 56.dp, dark = skin.dark)
                    }
                    IosSettingsRow(
                        title = tr("Delete chat"),
                        icon = Icons.Default.Delete,
                        iconColor = AppleColors.iosRed(skin.dark),
                        showChevron = false,
                        onClick = { dismissSheet(); confirmAction = "delete" },
                    )
                }
            }
        }
    }
    confirmAction?.let { action ->
        // Neither can be undone here: no engine call brings a left group or a deleted chat back.
        ConfirmSheet(
            title = if (action == "leave") tr("Leave %1\$s?", displayName) else tr("Delete this chat?"),
            message = if (action == "leave") tr("You leave the group on %1\$s: its members see it.", Networks.name(room.network))
                else tr("The chat and its messages are removed from Mosaik. %1\$s keeps its own copy.", Networks.name(room.network)),
            confirm = if (action == "leave") tr("Leave") else tr("Delete"),
            onConfirm = {
                rowScope.launch {
                    runCatching { if (action == "leave") repo.setMembership(room.id, "", "leave") else repo.deleteChat(room.id, false) }
                        .onFailure { Banner.error(it.shown ?: tr("It didn't work")) }
                }
            },
            onDismiss = { confirmAction = null },
        )
    }
    // A Discord channel's name already says its server ("#général · Server"): not twice.
    val community = if (showCommunity && !(room.server.isNotEmpty() && room.name.endsWith(room.server))) room.community else ""
    // The last message's ticks: WhatsApp's look, and Mosaik's for the chats of WhatsApp and Signal.
    val waMineTick = (skin.id == "whatsapp" || skin.id.isEmpty() && room.network in setOf("whatsapp", "signal")) &&
        room.previewMine && room.previewStatus.isNotEmpty() && draft.isBlank()
    // Snapchat's notices (a screenshot, a missed call) are nobody's message: one neutral sentence.
    val notice = room.network == "snapchat" && isSnapNotice(room.preview)
    // Extra Privacy: a locked chat keeps its last message to itself.
    val hiddenChat = app.omnichat.Shield.isLocked(LocalContext.current, room.id)
    // A group's system line (someone added, a call): one sentence naming who did it.
    val sysNotice = room.previewNotice.takeIf { it.isNotEmpty() }?.let { runCatching { org.json.JSONObject(it) }.getOrNull() }
    val preview = when {
        hiddenChat -> "🔒 " + tr("Locked chat")
        notice -> snapNoticeText(room.preview, room.previewMine, room.previewFrom.ifEmpty { room.name })
        sysNotice != null -> app.omnichat.noticeSentence(sysNotice, room.previewMine, room.previewFrom.ifEmpty { if (room.isDm) room.name else "" })
        else -> room.shownPreview
    }
    val prefix = when {
        notice || hiddenChat || sysNotice != null -> ""
        community.isNotEmpty() && room.previewMine -> tr("%1\$s · You: ", community)
        community.isNotEmpty() && room.previewFrom.isNotEmpty() -> tr("%1\$s · %2\$s: ", community, room.previewFrom)
        community.isNotEmpty() -> tr("%1\$s · ", community)
        waMineTick -> ""
        room.previewMine -> tr("You: ")
        room.previewFrom.isNotEmpty() && !room.isDm -> tr("%1\$s: ", room.previewFrom)
        else -> ""
    }
    // The inbox of all networks: one's own last message still on its way, or not sent, a small
    // mark before it (WhatsApp's look has its own ticks).
    val sendState = room.previewStatus.takeIf {
        showNetwork && (it == "pending" || it == "failed") && room.previewMine && !waMineTick &&
            !hiddenChat && !notice && sysNotice == null && draft.isBlank()
    }
    // Snapchat in the other looks: "New Snap" in red, and a button that plays them all.
    val newSnaps = if (room.network == "snapchat" && !hiddenChat && draft.isBlank()) newSnapsLabel(room) else null
    var loadingSnaps by remember(room.id) { mutableStateOf(false) }
    // The oldest new Snap downloads as the row shows, so the button plays it at once.
    LaunchedEffect(room.id, room.snapsNew) {
        if (room.network != "snapchat" || room.snapsNew <= 0 || skin.list == ListStyle.SNAPCHAT) return@LaunchedEffect
        kotlinx.coroutines.delay(400)
        val first = unopenedSnaps(runCatching { repo.timeline(room.id, 0, 300) }.getOrDefault(emptyList())).firstOrNull()
        if (first != null) runCatching { repo.mediaPath(first.mediaUrl) }
    }
    if (skin.list == ListStyle.SNAPCHAT) {
        SnapRoomRow(repo, room, showNetwork, account, draft = draft, onClick = onClick) { menu = true }
        return
    }
    val avatarSize = rowAvatarSize(skin)
    val isDiscordPing = room.network == "discord" && room.server.isNotEmpty() && room.mentionUnread > 0
    Column(Modifier.fillMaxWidth()) {
        val touch = remember { MutableInteractionSource() }
        LaunchedEffect(touch, room.id) {
            touch.interactions.collect { if (it is androidx.compose.foundation.interaction.PressInteraction.Press) Preloader.touch(repo, room) }
        }
        Row(
            Modifier.fillMaxWidth()
                // A Snap opens at once, full screen: a row lit up behind it looked like a flash.
                .combinedClickable(interactionSource = touch, indication = if (room.network == "snapchat") null else androidx.compose.foundation.LocalIndication.current, onClick = onClick, hapticFeedbackEnabled = false, onLongClick = { if (picked == null) { haptics.longPress(); menu = true } })
                .padding(
                    start = if (appleRow) 6.dp else if (skin.list == ListStyle.DISCORD) 14.dp else 16.dp,
                    end = 14.dp,
                    top = if (skin.list == ListStyle.INSTAGRAM || appleRow) 9.dp else 11.dp,
                    bottom = if (skin.list == ListStyle.INSTAGRAM || appleRow) 9.dp else 11.dp,
                ),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (appleRow) {
                Box(Modifier.width(if (picked != null) 34.dp else 18.dp), contentAlignment = Alignment.Center) {
                    if (picked != null) Icon(
                        if (picked) Icons.Default.CheckCircle else Icons.Outlined.RadioButtonUnchecked, null,
                        tint = if (picked) skin.accent else skin.textDim.copy(alpha = 0.5f), modifier = Modifier.size(23.dp),
                    )
                    else if (unread && !room.muted) {
                        val dotColor = when {
                            isDiscordPing -> androidx.compose.ui.graphics.Color(0xFF5865F2)
                            room.network == "snapchat" && room.snapsNew > 0 -> SnapRed
                            else -> skin.accent
                        }
                        Box(Modifier.size(9.dp).clip(CircleShape).background(dotColor))
                    }
                }
            }
            Box {
                Avatar(repo, displayName, room.avatar, if (showNetwork) room.network else "", avatarSize)
                if (room.online) Box(
                    Modifier.align(if (showNetwork) Alignment.TopEnd else Alignment.BottomEnd).size(14.dp).clip(CircleShape)
                        .background(skin.background).padding(2.dp)
                        .clip(CircleShape).background(AppleColors.iosGreen(skin.dark)),
                )
            }
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            displayName,
                            fontWeight = if (unread || appleRow) FontWeight.SemiBold else if (skin.list == ListStyle.INSTAGRAM) FontWeight.Normal else FontWeight.SemiBold,
                            style = MaterialTheme.typography.titleMedium,
                            maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                        )
                        if (room.muted) Icon(Icons.Default.NotificationsOff, contentDescription = tr("Muted"), Modifier.padding(start = 4.dp).size(15.dp), tint = skin.textDim)
                        if (room.ghost) Text("👻", fontSize = androidx.compose.ui.unit.TextUnit(13f, androidx.compose.ui.unit.TextUnitType.Sp), modifier = Modifier.padding(start = 4.dp))
                        if (account.isNotEmpty()) Text(
                            account, style = MaterialTheme.typography.labelSmall, color = skin.textDim, maxLines = 1,
                            modifier = Modifier.padding(start = 6.dp).clip(RoundedCornerShape(6.dp)).background(skin.textDim.copy(alpha = 0.12f)).padding(horizontal = 5.dp, vertical = 1.dp),
                        )
                    }
                    if (skin.list == ListStyle.CLASSIC || skin.list == ListStyle.DISCORD) {
                        if (room.pinned) Icon(Icons.Default.PushPin, contentDescription = tr("Pinned"), Modifier.padding(end = 4.dp).size(13.dp), tint = skin.textDim)
                        Text(
                            if (skin.list == ListStyle.DISCORD) shortAgo(room.lastTs) else formatTime(room.lastTs),
                            style = MaterialTheme.typography.labelMedium,
                            color = if (!appleRow && room.unread > 0 && !room.muted && skin.list != ListStyle.DISCORD) skin.badge else skin.textDim,
                            modifier = Modifier.padding(start = 8.dp),
                        )
                        if (appleRow) {
                            Icon(
                                Icons.AutoMirrored.Filled.KeyboardArrowRight,
                                contentDescription = null,
                                tint = skin.textDim.copy(alpha = 0.45f),
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                }
                Row(Modifier.padding(top = 2.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (isDiscordPing) {
                        Box(
                            Modifier.padding(end = 6.dp).clip(RoundedCornerShape(5.dp))
                                .background(androidx.compose.ui.graphics.Color(0xFF5865F2))
                                .padding(horizontal = 5.dp, vertical = 1.dp),
                        ) {
                            Text(tr("@ping"), color = androidx.compose.ui.graphics.Color.White, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.Bold)
                        }
                    }
                    // A locked chat's unsent text stays out of the list, as its messages do.
                    if (draft.isNotBlank() && !hiddenChat) {
                        Text(
                            tr("Draft: %1\$s", draft),
                            style = MaterialTheme.typography.bodyMedium,
                            color = AppleColors.iosRed(skin.dark),
                            fontWeight = FontWeight.Medium,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    } else if (snoozedUntil != null) {
                        Text(
                            tr("Snoozed until %1\$s", formatTime(snoozedUntil)),
                            style = MaterialTheme.typography.bodyMedium,
                            color = skin.accent,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    } else if (skin.list == ListStyle.INSTAGRAM && newSnaps == null) {
                        Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                            sendState?.let { SendStateMark(it) }
                            Text(
                                prefix + preview, style = MaterialTheme.typography.bodyMedium,
                                color = if (unread) skin.text else skin.textDim, fontWeight = if (unread) FontWeight.SemiBold else FontWeight.Normal,
                                maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                            )
                            if (room.lastTs > 0) Text(" · " + shortAgo(room.lastTs), style = MaterialTheme.typography.bodyMedium, color = skin.textDim, maxLines = 1)
                        }
                    } else if (newSnaps != null) {
                        // As in Snapchat: "New Snap" in red rather than the last message.
                        Box(Modifier.size(11.dp).clip(RoundedCornerShape(2.dp)).background(newSnapsColor(room)))
                        Text(
                            if (loadingSnaps) tr("Loading…") else newSnaps, style = MaterialTheme.typography.bodyMedium,
                            color = newSnapsColor(room), fontWeight = FontWeight.SemiBold,
                            maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(start = 6.dp).weight(1f),
                        )
                    } else {
                        if (waMineTick) {
                            DeliveryMark(if (skin.id.isEmpty()) room.network else "whatsapp", room.previewStatus, room.previewRead, skin.textDim, skin.readTick, Modifier.padding(end = 4.dp))
                        }
                        sendState?.let { SendStateMark(it) }
                        Text(
                            prefix + preview, style = MaterialTheme.typography.bodyMedium,
                            color = if (unread && skin.list == ListStyle.DISCORD) skin.text else skin.textDim,
                            maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                        )
                    }
                    when {
                        appleRow && room.unread > 1 -> Box(
                            Modifier.padding(start = 8.dp).clip(CircleShape)
                                .background(if (room.muted) skin.textDim.copy(alpha = 0.35f) else skin.accent.copy(alpha = 0.16f))
                                .padding(horizontal = 7.dp, vertical = 1.dp),
                        ) {
                            Text(tr("%1\$s", room.unread), color = if (room.muted) skin.textDim else skin.accent, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.Bold)
                        }
                        !appleRow && skin.list == ListStyle.INSTAGRAM && unread -> Box(Modifier.padding(start = 8.dp).size(9.dp).clip(CircleShape).background(skin.badge))
                        !appleRow && room.unread > 0 -> Box(
                            Modifier.padding(start = 8.dp).clip(CircleShape)
                                .background(if (room.muted) skin.textDim.copy(alpha = 0.6f) else skin.badge)
                                .padding(horizontal = 7.dp, vertical = 1.dp),
                        ) {
                            Text(tr("%1\$s", room.unread), color = skin.onBadge, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.Bold)
                        }
                        !appleRow && room.markedUnread -> Box(Modifier.padding(start = 8.dp).size(10.dp).clip(CircleShape).background(skin.badge))
                    }
                }
            }
            if (room.network == "snapchat" && room.snapsNew > 0 && !hiddenChat && picked == null) {
                // Watch them all in a row, without opening the chat (the row itself opens the chat).
                val snapColor = newSnapsColor(room)
                Row(
                    Modifier.padding(start = 10.dp).clip(RoundedCornerShape(12.dp)).background(snapColor.copy(alpha = 0.14f))
                        .clickable(enabled = !loadingSnaps) {
                            loadingSnaps = true
                            rowScope.launch {
                                val played = playSnaps(repo, room)
                                loadingSnaps = false
                                if (!played) onClick()
                            }
                        }
                        .padding(horizontal = 10.dp, vertical = 7.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (loadingSnaps) androidx.compose.material3.CircularProgressIndicator(Modifier.size(16.dp), color = snapColor, strokeWidth = 2.dp)
                    else Icon(Icons.Default.PlayArrow, contentDescription = tr("Watch the Snaps"), tint = snapColor, modifier = Modifier.size(18.dp))
                    Text(tr("%1\$s", room.snapsNew), color = snapColor, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Bold, modifier = Modifier.padding(start = 3.dp))
                }
            }
            if (skin.list == ListStyle.INSTAGRAM) {
                Spacer(Modifier.width(10.dp))
                Icon(Icons.Outlined.PhotoCamera, contentDescription = null, tint = skin.textDim.copy(alpha = 0.7f), modifier = Modifier.size(22.dp))
            }
        }
        if (showDivider) IosInsetDivider(startIndent = 88.dp, dark = skin.dark)
    }
}

/** One's own last message in the list: a clock while it is being sent, a red mark when it wasn't. */
@Composable
private fun SendStateMark(state: String) {
    val skin = LocalSkin.current
    val failed = state == "failed"
    Icon(
        if (failed) Icons.Default.ErrorOutline else Icons.Default.Schedule,
        contentDescription = if (failed) tr("Not sent") else tr("Sending…"),
        tint = if (failed) AppleColors.iosRed(skin.dark) else skin.textDim,
        modifier = Modifier.padding(end = 4.dp).size(14.dp),
    )
}

/** The account a chat is on, when its network has several and the view shows them all. */
private fun accountLabel(logins: Map<String, List<app.omnichat.Login>>, room: Room, shown: String): String {
    val list = logins[room.network].orEmpty()
    if (list.size < 2 || shown.isNotEmpty()) return ""
    // An account not (or no longer) listed: no name rather than another account's.
    if (list.none { it.id == room.loginId }) return ""
    // Named as in the account chips (two accounts of the same name told apart).
    return accountChipLabels(list.sortedByDescending { it.isDefault })[room.loginId].orEmpty()
}

/** Each account's label by its ID: its name (or ID), numbered when another account has the same. */
private fun accountChipLabels(accounts: List<app.omnichat.Login>): Map<String, String> {
    val base = accounts.map { it.id to it.name.ifEmpty { it.id } }
    val counts = base.groupingBy { it.second }.eachCount()
    val seen = HashMap<String, Int>()
    return base.associate { (id, name) ->
        if ((counts[name] ?: 0) < 2) id to name
        else {
            val n = (seen[name] ?: 0) + 1
            seen[name] = n
            id to "$name ($n)"
        }
    }
}

/** "now", "5 min", "3 h", "2 d", "4 w": how Instagram dates its chats. */
private fun shortAgo(ts: Long): String {
    if (ts <= 0) return ""
    val min = (System.currentTimeMillis() - ts) / 60_000
    return when {
        min < 1 -> tr("now")
        min < 60 -> tr("%1\$s min", min)
        min < 24 * 60 -> tr("%1\$s h", min / 60)
        min < 7 * 24 * 60 -> tr("%1\$s d", min / (24 * 60))
        else -> tr("%1\$s w", min / (7 * 24 * 60))
    }
}

/** The note about a WhatsApp account's quiet phone, once closed, stays closed until the phone
 *  is seen and goes quiet again (its key holds when it was last seen). */
internal object PhoneNote {
    private fun prefs(context: android.content.Context) = context.getSharedPreferences("phone_note", android.content.Context.MODE_PRIVATE)
    fun key(l: app.omnichat.Login) = "${l.id}@${l.phoneSeen}"
    fun closed(context: android.content.Context): Set<String> = prefs(context).getStringSet("closed", emptySet()).orEmpty().toSet()
    fun close(context: android.content.Context, logins: List<app.omnichat.Login>): Set<String> {
        val all = closed(context) + logins.map(::key)
        prefs(context).edit().putStringSet("closed", all.toList().takeLast(20).toSet()).apply()
        return all
    }
}

/** Accounts that need the user: signed out by the network, or failing to connect. */
private fun accountProblems(nets: List<app.omnichat.NetworkInfo>): List<Pair<String, String>> =
    nets.flatMap { n ->
        // An Instagram account to reconnect as the app has its own card (IgReconnectCard).
        n.logins.filter { !it.reconnect }.mapNotNull { l ->
            when (l.state) {
                "BAD_CREDENTIALS", "LOGGED_OUT" -> n.id to tr("signed out, log in again")
                "UNKNOWN_ERROR" -> n.id to tr("can't connect")
                else -> if (l.warning == "open_elsewhere") n.id to tr("open elsewhere, new messages can't be read here") else null
            }
        }
    }.distinct()


/** An Instagram account on instagram.com's web client, invited to log in again as the app: what
 *  it brings and from when it is needed, a Reconnect button, and a close one ([onDismiss], back
 *  in 24 h). Once that day has passed ([app.omnichat.Login.reconnect]): signed out, to reconnect,
 *  no close button. */
@Composable
private fun IgReconnectCard(l: app.omnichat.Login, several: Boolean, onReconnect: () -> Unit, onDismiss: (() -> Unit)?) {
    val skin = LocalSkin.current
    val context = LocalContext.current
    val forced = l.reconnect
    // Shown: the deadline counts from the first time, on this phone.
    val deadline = remember(l.id, forced) { if (forced) 0L else IgReconnect.deadline(IgReconnect.shown(context, l.id), System.currentTimeMillis()) }
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp).clip(RoundedCornerShape(14.dp))
            .background(if (forced) AppleColors.iosRed(skin.dark).copy(alpha = 0.15f) else skin.accent.copy(alpha = 0.12f))
            .clickable(onClick = onReconnect)
            .padding(horizontal = 14.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (forced) {
            Icon(Icons.Default.ErrorOutline, contentDescription = null, tint = AppleColors.iosRed(skin.dark))
            Spacer(Modifier.width(10.dp))
        }
        Column(Modifier.weight(1f)) {
            val text = if (forced) tr("Instagram needs you to reconnect. Your chats stay.") else tr("Reconnect Instagram to get polls, calls and more — your chats stay.")
            Text(if (several) tr("%1\$s: %2\$s", l.name.ifEmpty { l.id }, text) else text, style = MaterialTheme.typography.bodyMedium)
            if (!forced) Text(
                tr("From %1\$s, Instagram will need you to reconnect.", java.text.DateFormat.getDateInstance(java.text.DateFormat.MEDIUM).format(java.util.Date(deadline))),
                style = MaterialTheme.typography.bodySmall, color = skin.textDim,
            )
        }
        Spacer(Modifier.width(8.dp))
        Text(
            tr("Reconnect"), color = skin.accent, fontWeight = FontWeight.SemiBold,
            modifier = Modifier.clip(CircleShape).clickable(onClick = onReconnect).padding(horizontal = 6.dp, vertical = 4.dp),
        )
        if (onDismiss != null) Icon(
            Icons.Default.Close, contentDescription = tr("Dismiss"), tint = skin.textDim,
            modifier = Modifier.padding(start = 4.dp).size(18.dp).clickable(onClick = onDismiss),
        )
    }
}

/** The chats kept out of the inbox, each kind on its own screen. */
enum class ChatList { ARCHIVED, REQUESTS }

/** Archived chats, or message requests: a screen like the others (it slides in, and back drags it away). */
@OptIn(FlowPreview::class)
@Composable
fun ChatListScreen(repo: Repo, kind: ChatList, network: String, account: String, back: () -> Unit, openRoom: (String) -> Unit) {
    val skin = LocalSkin.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val requests = kind == ChatList.REQUESTS
    var archived by InboxMemory.archived
    var inbox by InboxMemory.rooms
    val logins by InboxMemory.logins
    val uiVer by Prefs.uiVersion.collectAsState()
    val draftVer by Drafts.version.collectAsState()
    val drafts = remember(draftVer) { Drafts.all(context) }
    suspend fun load() {
        if (requests) inbox = runCatching { repo.rooms(archived = false) }.getOrDefault(inbox.orEmpty())
        else archived = runCatching { repo.rooms(archived = true) }.getOrDefault(archived.orEmpty())
    }
    LaunchedEffect(Unit) {
        // Once the screen is in place: a list changing under the slide makes it stutter.
        if ((if (requests) inbox else archived) != null) delay(320)
        load()
        app.omnichat.OmniApp.instance.changes.batched().collect { load(); delay(600) }
    }
    val shown = remember(inbox, archived, uiVer) {
        val hidden = Prefs.hiddenFromAll(context)
        (if (requests) inbox else archived)?.filter {
            it.request == requests &&
                if (network == "") it.network !in hidden else it.network == network && (account == "" || it.loginId == account)
        }?.sortedByDescending { it.lastTs }
    }
    Column(Modifier.fillMaxSize().background(skin.background)) {
        IosNavHeader(title = if (requests) tr("Message requests") else tr("Archived"), backLabel = tr("Messages"), onBack = back)
        when {
            shown == null -> Unit
            shown.isEmpty() -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Text(if (requests) tr("No requests.") else tr("No archived chats"), color = skin.textDim)
            }
            else -> LazyColumn(Modifier.fillMaxSize()) {
                itemsIndexed(shown, key = { _, r -> r.id }) { i, r ->
                    Box(Modifier.animateItem()) {
                        RoomRow(
                            repo, r, showNetwork = network == "", onClick = { openRoom(r.id) },
                            account = accountLabel(logins, r, account),
                            draft = drafts[r.id].orEmpty(),
                            showDivider = skin.id.isEmpty() && i < shown.lastIndex,
                            onPin = { scope.launch { runCatching { repo.setPinned(r.id, !r.pinned) } } },
                            onArchive = { scope.launch { runCatching { repo.setArchived(r.id, !r.archived) }; load() } },
                            onMute = { until -> scope.launch { runCatching { repo.setMuted(r.id, until) } } },
                        )
                    }
                }
                item { Spacer(Modifier.navigationBarsPadding().height(16.dp)) }
            }
        }
    }
}

/** What to do with the chosen chats, in place of the dock. */
@Composable
private fun SelectionBar(
    modifier: Modifier, count: Int, read: () -> Unit, archive: () -> Unit, mute: () -> Unit, folder: () -> Unit, message: () -> Unit, close: () -> Unit,
) {
    val skin = LocalSkin.current
    LiquidGlassCapsule(modifier.navigationBarsPadding().padding(horizontal = 14.dp, vertical = 6.dp).fillMaxWidth().height(60.dp), dark = skin.dark) {
        Row(Modifier.fillMaxSize().padding(horizontal = 10.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
            Row(Modifier.clip(CircleShape).clickable(onClick = close).padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(Icons.Default.Close, contentDescription = tr("Cancel"), tint = skin.text, modifier = Modifier.size(20.dp))
                Text("$count", color = skin.text, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(start = 8.dp))
            }
            listOf(
                Triple(Icons.Default.DoneAll, tr("Mark all as read"), read),
                Triple(Icons.Default.Archive, tr("Archive"), archive),
                Triple(Icons.Default.NotificationsOff, tr("Mute"), mute),
                Triple(Icons.Default.Folder, tr("Folders"), folder),
                Triple(Icons.Default.Campaign, tr("New group message"), message),
            ).forEach { (icon, label, go) ->
                Icon(icon, contentDescription = label, tint = skin.accent, modifier = Modifier.clip(CircleShape).clickable(onClick = go).padding(10.dp).size(22.dp))
            }
        }
    }
}

/**
 * The inbox's title ("Messages", the network's name): when the filter changes, the old name
 * fades away first and the new one rises into place a beat later (a short slide towards the side
 * of the new filter in the dock, a light scale), so the two never cross over each other. The
 * shown text is the state itself: Instagram's username arriving a moment later changes it the
 * same soft way instead of a jump. The title's width never animates, so nothing around it moves.
 */
@Composable
private fun InboxTitle(app: String, order: List<String>, igUsername: String, openFeed: (() -> Unit)?, color: androidx.compose.ui.graphics.Color, modifier: Modifier) {
    val place = { a: String -> if (a == "") -1 else order.indexOf(a).let { if (it < 0) order.size else it } }
    val label = when {
        app == "" -> tr("Messages")
        app == "snapchat" -> tr("Chat")
        app == "instagram" && igUsername.isNotEmpty() -> igUsername
        else -> Networks.name(app)
    }
    AnimatedContent(
        app to label,
        modifier = modifier,
        contentKey = { it.second },
        contentAlignment = Alignment.CenterStart,
        transitionSpec = {
            val dir = when {
                targetState.first == initialState.first -> 0
                place(targetState.first) >= place(initialState.first) -> 1
                else -> -1
            }
            val ease = CubicBezierEasing(0.32f, 0.72f, 0f, 1f)
            val enter = androidx.compose.animation.slideInHorizontally(tween(320, delayMillis = 70, easing = ease)) { dir * it / 14 } +
                fadeIn(tween(220, delayMillis = 90)) +
                androidx.compose.animation.scaleIn(tween(320, delayMillis = 70, easing = ease), initialScale = 0.96f, transformOrigin = androidx.compose.ui.graphics.TransformOrigin(0f, 0.5f))
            val exit = androidx.compose.animation.slideOutHorizontally(tween(160, easing = FastOutLinearInEasing)) { -dir * it / 20 } +
                fadeOut(tween(110)) +
                androidx.compose.animation.scaleOut(tween(160), targetScale = 0.97f, transformOrigin = androidx.compose.ui.graphics.TransformOrigin(0f, 0.5f))
            enter togetherWith exit using androidx.compose.animation.SizeTransform(clip = false) { _, _ -> androidx.compose.animation.core.snap() }
        },
        label = "inboxTitle",
    ) { (_, text) ->
        Text(
            modifier = Modifier.pointerInput(openFeed) { detectTapGestures(onLongPress = { openFeed?.invoke() }) },
            text = text,
            fontWeight = FontWeight.Bold,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            style = MaterialTheme.typography.headlineSmall,
            color = color,
        )
    }
}

/** One account's rows giving way to another's: a short cross-fade, the height eased (no jump). */
private fun androidx.compose.animation.AnimatedContentTransitionScope<*>.accountSwap(): androidx.compose.animation.ContentTransform =
    fadeIn(tween(220, delayMillis = 60)) togetherWith fadeOut(tween(140)) using
        androidx.compose.animation.SizeTransform(clip = false) { _, _ -> tween(260, easing = FastOutSlowInEasing) }
