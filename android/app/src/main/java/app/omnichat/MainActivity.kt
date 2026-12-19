package app.omnichat

import kotlinx.coroutines.launch
import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.PredictiveBackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedContentTransitionScope
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.ContentTransform
import androidx.compose.animation.Crossfade
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.SeekableTransitionState
import androidx.compose.animation.core.rememberTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.unit.IntOffset
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.animation.core.animateFloat
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.draw.drawBehind
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.animation.fadeIn
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.unit.dp
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import app.omnichat.ui.AboutScreen
import app.omnichat.ui.AccountsScreen
import app.omnichat.ui.GalleryScreen
import app.omnichat.ui.ProfileScreen
import app.omnichat.ui.ScheduledScreen
import app.omnichat.ui.StarredScreen
import app.omnichat.ui.ChatInfoScreen
import app.omnichat.ui.ChatScreen
import app.omnichat.ui.NewChatScreen
import app.omnichat.ui.InboxScreen
import app.omnichat.ui.LoginScreen

sealed interface Screen {
    data object Inbox : Screen
    data class Chat(val roomId: String) : Screen
    data class Accounts(val from: Screen = Settings) : Screen
    /** Archived chats or message requests, of one network or of all ("" ). */
    data class ChatList(val kind: app.omnichat.ui.ChatList, val network: String, val account: String) : Screen
    data class About(val from: Screen) : Screen
    data class Info(val roomId: String, val from: Screen) : Screen
    data class NewChat(val network: String = "") : Screen
    data class Login(val network: String, val flow: String, val from: Screen, val firstAccount: Boolean) : Screen
    data object Settings : Screen
    /** A page of the settings ([app.omnichat.ui.settings.SettingsPages]). */
    data class SettingsPage(val id: String, /** Opened from elsewhere than the settings (Labs from Accounts): back goes there. */ val from: Screen? = null) : Screen
    data class Profile(val network: String, val loginId: String = "") : Screen
    data object Scheduled : Screen
    data class Starred(val roomId: String, val from: Screen) : Screen
    data class Gallery(val roomId: String, val from: Screen) : Screen
    /** The plans; back leads to where they were opened from. */
    data class Premium(val from: Screen = Settings) : Screen
    data class Invite(val from: Screen = Inbox) : Screen
    data object Ghost : Screen
    data object Shield : Screen
    data class Folders(val from: Screen = Settings) : Screen
    data class Folder(val name: String, val from: Screen) : Screen
    data class Broadcast(val folder: String, val ids: List<String>, val from: Screen) : Screen
    data class Broadcasts(val from: Screen) : Screen
    data object Work : Screen
    data object QuickReplies : Screen
    data object FollowUps : Screen
    data object Cards : Screen
    data object Away : Screen
    data object Stats : Screen
    data object Audience : Screen
}

class MainActivity : ComponentActivity() {
    private val screen = mutableStateOf<Screen>(Screen.Inbox)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Clear system bars, without the grey band Android adds behind the buttons: the top and
        // bottom of the screen are the app's own colour, like WhatsApp and Instagram.
        enableEdgeToEdge(
            statusBarStyle = androidx.activity.SystemBarStyle.auto(android.graphics.Color.TRANSPARENT, android.graphics.Color.TRANSPARENT),
            navigationBarStyle = androidx.activity.SystemBarStyle.auto(android.graphics.Color.TRANSPARENT, android.graphics.Color.TRANSPARENT),
        )
        if (android.os.Build.VERSION.SDK_INT >= 29) window.isNavigationBarContrastEnforced = false
        AppLock.applySecure(this)
        Prefs.firstSeen(this)
        EngineService.start(this)
        handleIntent(intent)
        setContent {
            OmniTheme {
                // The banner (in place of toasts) shows over every screen.
                androidx.compose.foundation.layout.Box(Modifier.fillMaxSize()) { Root(); app.omnichat.ui.BannerHost() }
            }
        }
    }

    private val locked = mutableStateOf(false)

    override fun onStart() {
        super.onStart()
        if (AppLock.needed(this)) locked.value = true
        // Welcome Premium and referrals: the server's daily call (days of use, once a day).
        Referral.appOpened(this)
        val newInstall = !Prefs.welcomed(this)
        OmniApp.instance.scope.launch {
            // The engine loads the paid plan before becoming ready.
            if (runCatching { OmniApp.instance.core() }.isSuccess) Analytics.foreground(newInstall)
        }
    }

    override fun onResume() {
        super.onResume()
        AppLock.applySecure(this)
        // The prompt opens once the screen is really in front (from onStart it may be refused).
        if (locked.value) unlock()
        // A paired computer that lost this phone gets it back as soon as the app is opened.
        OmniApp.instance.scope.launch { runCatching { (OmniApp.instance.core() as? app.omnichat.engine.RustEngine)?.engine?.linkWake() } }
    }

    override fun onPause() {
        AppLock.leavingScreen(this)
        super.onPause()
    }

    override fun onStop() {
        // Left the app (home, another app, the screen off): the private space closes at once. A
        // picker opened from a private chat keeps it, within its delay without a touch (and the
        // screen going off still closes it).
        if (!AppLock.justSteppedAway()) PrivateSpace.close()
        super.onStop()
    }

    private fun unlock() = AppLock.prompt(this) { ok -> if (ok) locked.value = false }

    // Pickers, camera, sharing: Omnichat sent the user there, so coming back doesn't lock.
    @Deprecated("Deprecated in Java")
    override fun startActivityForResult(intent: Intent, requestCode: Int, options: Bundle?) {
        AppLock.stepAway()
        @Suppress("DEPRECATION") super.startActivityForResult(intent, requestCode, options)
    }

    private fun askNotifications() {
        val prefs = getPreferences(MODE_PRIVATE)
        if (prefs.getBoolean("askedAfterLogin", false)) return
        if (Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            prefs.edit().putBoolean("askedAfterLogin", true).apply()
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleIntent(intent)
    }

    private fun handleIntent(intent: Intent?) {
        intent?.getStringExtra(EXTRA_ROOM)?.let { screen.value = Screen.Chat(it) }
        // Back from a change of language: the activity was recreated, Settings shows again.
        if (intent?.getBooleanExtra(EXTRA_SETTINGS, false) == true) {
            val page = intent.getStringExtra(EXTRA_SETTINGS_PAGE)
            intent.removeExtra(EXTRA_SETTINGS); intent.removeExtra(EXTRA_SETTINGS_PAGE)
            screen.value = page?.let { Screen.SettingsPage(it) } ?: Screen.Settings
        }
        // "sms:+41…" from another app: that number's chat (made if new).
        val data = intent?.data
        if (BuildConfig.SMS && data?.scheme in setOf("sms", "smsto", "mms", "mmsto")) {
            val numbers = data!!.schemeSpecificPart.substringBefore('?').split(',', ';').map { it.trim() }.filter { it.isNotEmpty() }
            val body = intent.getStringExtra("sms_body") ?: data.getQueryParameter("body")
            if (numbers.isNotEmpty()) OmniApp.instance.scope.launch(kotlinx.coroutines.Dispatchers.Main) {
                SmsBridge.openChat(this@MainActivity, numbers)?.let { room ->
                    if (!body.isNullOrBlank()) kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { runCatching { OmniApp.instance.core().setDraft(room, body) } }
                    screen.value = Screen.Chat(room)
                }
            }
            return
        }
        // An invitation link's page: mosaik://invite?code=ABCD2345&t=<ticket>. Any page or
        // message can open it, so nothing is sent before the person accepts (InviteLinkHost).
        if (data?.scheme == "mosaik" && data.host == "invite") {
            val code = data.getQueryParameter("code").orEmpty().uppercase().filter { it.isLetterOrDigit() }
            if (code.length in 4..16) Referral.offerFromLink(this, code, data.getQueryParameter("t").orEmpty())
            return
        }
        // Back from the payment page: omnichat://premium?session=cs_…
        if (data?.scheme == "omnichat" && data.host == "premium") {
            data.getQueryParameter("session")?.takeIf { it.startsWith("cs_") }?.let { app.omnichat.ui.PremiumReturn.session.value = it }
            // A beta link: the free trial's code, filled in.
            data.getQueryParameter("trial")?.takeIf { it.length in 3..40 }?.let { app.omnichat.ui.PremiumReturn.trial.value = it }
            if (data.getQueryParameter("refresh") == "1") Prefs.setPendingRefresh(this, true)
            screen.value = Screen.Premium()
        }
    }

    @Composable
    private fun Root() {
        var repo by remember { mutableStateOf<Repo?>(null) }
        var error by remember { mutableStateOf<String?>(null) }
        LaunchedEffect(Unit) {
            try {
                repo = Repo(OmniApp.instance.core())
            } catch (e: Throwable) {
                error = e.shown ?: e.toString()
            }
        }
        val r = repo
        val privateStage by PrivateSpace.stage.collectAsState()
        // An install that already has accounts (updated from an older version) skips the welcome.
        var welcomed by remember {
            mutableStateOf(
                Prefs.welcomed(this) || (java.io.File(filesDir, "core").list()?.any { it.startsWith("net-") && it.endsWith(".db") } == true)
                    .also { if (it) Prefs.setWelcomed(this) },
            )
        }
        var replayWelcome by remember { mutableStateOf(false) }
        var crash by remember { mutableStateOf(CrashReports.pending(this)) }
        // The window's size class and fold, for the two-pane layouts (and the dialogs over them).
        val windowLayout = app.omnichat.ui.rememberWindowLayout()
        androidx.compose.runtime.CompositionLocalProvider(app.omnichat.ui.LocalWindowLayout provides windowLayout) {
        Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
            val stage = when {
                !welcomed || replayWelcome -> "welcome"
                error != null -> "error"
                r == null -> "loading"
                else -> "ready"
            }
            // Welcome, start-up and the inbox fade into each other instead of cutting.
            if (privateStage != PrivateSpace.Stage.CLOSED && r != null) {
                LaunchedEffect(privateStage) {
                    if (privateStage == PrivateSpace.Stage.OPEN) screen.value = Screen.Inbox
                }
                app.omnichat.ui.PrivateSpaceHost(r)
            } else Crossfade(stage, animationSpec = tween(220), label = "stage") { st ->
                when (st) {
                    "welcome" -> app.omnichat.ui.WelcomeScreen { connect ->
                        Prefs.setWelcomed(this@MainActivity)
                        welcomed = true
                        replayWelcome = false
                        if (connect) screen.value = Screen.Accounts(Screen.Inbox)
                    }
                    "error" -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                        // The data on the phone is encrypted and the Keystore can't give its key
                        // now (DataKey): nothing was removed, a restart usually fixes it.
                        if (error.orEmpty().contains("storage locked")) Text(tr("Mosaik can't unlock its data on this phone right now. Nothing was deleted. Restart the phone, then open Mosaik again."), Modifier.padding(24.dp))
                        else Text(tr("The engine failed to start:\n%1\$s", error.orEmpty()))
                    }
                    // The engine starting: the grey outline of the chat list, where the list will show.
                    "loading" -> Box(Modifier.fillMaxSize().statusBarsPadding().padding(top = 96.dp)) { app.omnichat.ui.SkeletonRows(rows = 9) }
                    else -> repo?.let { Screens(it, openWelcome = { replayWelcome = true }) }
                }
            }
            // Over the screens (not instead of them), so what was open is kept as it was.
            // It shows at once (nothing may show through), and fades away once unlocked.
            AnimatedVisibility(locked.value, enter = EnterTransition.None, exit = fadeOut(tween(200))) {
                Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
                    app.omnichat.ui.LockScreen { unlock() }
                }
            }
        }
        if (privateStage != PrivateSpace.Stage.CLOSED) return@CompositionLocalProvider
        // What incoming calls need from Android, asked at once (again at the next start if refused).
        if (r != null && welcomed && !replayWelcome && crash == null && !locked.value) app.omnichat.ui.CallReadiness(r)
        crash?.let { file ->
            app.omnichat.ui.CrashDialog(
                file,
                share = {
                    crash = null
                    runCatching { app.omnichat.ui.shareFile(this, file, "text/plain") }
                    // Cleared later: the share sheet still needs to read the file.
                    OmniApp.instance.scope.launch { kotlinx.coroutines.delay(10 * 60_000L); CrashReports.clear(this@MainActivity) }
                },
                dismiss = { crash = null; CrashReports.clear(this) },
            )
        }
        }
    }

    @Composable
    private fun Screens(repo: Repo, openWelcome: () -> Unit = {}) {
        val current = screen.value
        // Extra Privacy: the plan is known a moment after the window opens.
        val plan by Premium.state.collectAsState()
        val shield by Shield.version.collectAsState()
        LaunchedEffect(plan.christmas, plan.expires) {
            if (!plan.christmas) return@LaunchedEffect
            val end = java.time.Instant.ofEpochSecond(plan.expires)
            val remaining = end.toEpochMilli() - System.currentTimeMillis()
            val prefs = getSharedPreferences("offers", MODE_PRIVATE)
            if (remaining > 0 && !prefs.getBoolean("christmas_2026", false)) {
                val date = java.time.format.DateTimeFormatter.ofPattern("dd MMM yyyy HH:mm z")
                    .withZone(java.time.ZoneId.of("Europe/Paris")).format(end)
                app.omnichat.ui.Banner.show(tr("Christmas gift · Extra Privacy until %1\$s. Your analytics setting stays the same.", date), long = true)
                prefs.edit().putBoolean("christmas_2026", true).apply()
            }
            kotlinx.coroutines.delay(remaining.coerceAtLeast(0))
            repo.premiumRefresh()
            Referral.appOpened(this@MainActivity)
        }
        LaunchedEffect(plan.level, plan.christmas, shield) {
            AppLock.applySecure(this@MainActivity)
            Shield.purgeIfDue(this@MainActivity, repo)
            Shield.eraseCollected(this@MainActivity, repo)
        }
        // The screens animate as a seekable transition, so the back gesture can drag the
        // previous screen in (predictive back) and let go or cancel half way.
        val nav = remember { SeekableTransitionState(current) }
        val transition = rememberTransition(nav, label = "screens")
        val scope = rememberCoroutineScope()
        LaunchedEffect(current) {
            // A back by button or code: Snapchat's chat leaves its usual way (to the left).
            SnapPop.toRight = false
            if (nav.currentState != current || nav.targetState != current) {
                // The new screen is built first, out of sight: building it takes longer than a frame,
                // and a slide started in that same frame was over before it was ever drawn.
                if (nav.currentState == nav.targetState) {
                    nav.seekTo(0f, current)
                    androidx.compose.runtime.withFrameNanos { }
                    androidx.compose.runtime.withFrameNanos { }
                }
                nav.animateTo(current)
            }
        }
        val back = backOf(current)
        // The slide that ends a back gesture, and where it leads (null once there, or cancelled).
        var glide by remember { mutableStateOf<kotlinx.coroutines.Job?>(null) }
        var leadsTo by remember { mutableStateOf<Screen?>(null) }
        // Puts the screens where the last move was leading, at once: a new gesture starts from there
        // (it used to undo the one still ending).
        suspend fun arrive() {
            glide?.cancel()
            glide = null
            leadsTo?.let { screen.value = it }
            leadsTo = null
            val here = screen.value
            if (nav.currentState != here || nav.targetState != here) nav.snapTo(here)
        }
        PredictiveBackHandler(enabled = back != null) { progress ->
            var here = screen.value
            var target: Screen? = null
            var last = 0f
            // Where the finger started: the screen then moves exactly as far as the finger.
            var startX = Float.NaN
            val width = resources.displayMetrics.widthPixels.toFloat().coerceAtLeast(1f)
            try {
                progress.collect { e ->
                    if (startX.isNaN()) startX = e.touchX
                    if (target == null) {
                        arrive()
                        here = screen.value
                        target = backOf(here)
                        // Snapchat's chat leaves the way the finger goes (from the left edge: to the right).
                        SnapPop.toRight = e.swipeEdge == androidx.activity.BackEventCompat.EDGE_LEFT
                    }
                    // The finger's own distance (Android's progress is shaped and stops short).
                    last = if (e.touchX > 0f || e.touchY > 0f) (kotlin.math.abs(e.touchX - startX) / width).coerceIn(0f, 1f) else e.progress
                    target?.let { nav.seekTo(timeForPosition(last), it) }
                }
                // Back by its button gives no progress: the usual slide.
                val to = target ?: run { arrive(); backOf(screen.value)?.let { screen.value = it }; return@PredictiveBackHandler }
                // Let go: the slide goes on from where the finger left it. In its own job, so that a
                // gesture starting meanwhile ends it instead of undoing it.
                leadsTo = to
                glide = scope.launch {
                    glideSeek(nav, to, last, 1f)
                    nav.snapTo(to)
                    screen.value = to
                    leadsTo = null
                }
            } catch (e: kotlinx.coroutines.CancellationException) {
                // Gesture cancelled: the screen slides back from where it is, never past it.
                target?.let { to ->
                    glide = scope.launch { glideSeek(nav, to, last, 0f); nav.snapTo(here) }
                }
                throw e
            }
        }
        // Swipes inside a screen (Snapchat's row swipe, Discord's swipe back) drive the same
        // transition, so the next screen follows the finger instead of starting at the end.
        val seek = remember(nav) {
            NavSeek(scope, nav, here = { screen.value }, commit = { screen.value = it }, stopGlide = { glide?.cancel() })
        }
        // The inbox and the settings keep their state (tab, filter, scroll) while another
        // screen is on top; the others start fresh each time, as before.
        val saved = rememberSaveableStateHolder()
        val seen = remember { mutableSetOf<String>() }
        val settled = transition.currentState == transition.targetState
        LaunchedEffect(settled, transition.currentState) {
            if (!settled) return@LaunchedEffect
            // Also every screen back leads to (a chat under its profile), so going back
            // finds it scrolled where it was.
            val keep = mutableSetOf(keyOf(Screen.Inbox), keyOf(Screen.Settings))
            var s: Screen? = transition.currentState
            while (s != null && keep.add(keyOf(s))) s = backOf(s)
            seen.filter { it !in keep }.forEach { saved.removeState(it); seen.remove(it) }
        }
        // Tablets and unfolded foldables: the list (inbox or settings) stays on the left and what
        // it opens shows on the right. Phones, even turned sideways, keep one screen at a time.
        val window = app.omnichat.ui.LocalWindowLayout.current
        val density = androidx.compose.ui.platform.LocalDensity.current
        val panes = window?.panes(density)
        val twoPane = androidx.compose.runtime.rememberUpdatedState(panes != null)
        val root = rootOf(current)
        // The inbox and the settings move between the left pane and the whole screen when the
        // phone is folded, unfolded or turned: as movable content, they keep their state (tab,
        // filter, scroll) on the way.
        val inboxContent = remember(repo) { androidx.compose.runtime.movableContentOf { RootContent(repo, Screen.Inbox, saved, seek, openWelcome) } }
        val settingsContent = remember(repo) { androidx.compose.runtime.movableContentOf { RootContent(repo, Screen.Settings, saved, seek, openWelcome) } }
        androidx.compose.foundation.layout.Row(Modifier.fillMaxSize()) {
            if (panes != null) {
                Box(
                    Modifier.width(panes.list).fillMaxHeight()
                        .consumeWindowInsets(WindowInsets.safeDrawing.only(WindowInsetsSides.End)),
                ) {
                    // While something is open on the right, back closes it: the list's own back
                    // steps (leaving a search, a network's tab) wait until then.
                    val backOwner = if (current == root) this@MainActivity else inertBack
                    androidx.compose.runtime.CompositionLocalProvider(
                        androidx.activity.compose.LocalOnBackPressedDispatcherOwner provides backOwner,
                        app.omnichat.ui.LocalListPane provides panes.list,
                        app.omnichat.ui.LocalOpenChat provides openChatOf(current),
                    ) {
                        Crossfade(root, animationSpec = tween(180), label = "listPane") { r ->
                            Box(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
                                if (r == Screen.Settings) settingsContent() else inboxContent()
                            }
                        }
                    }
                }
                // The fold (nothing is drawn under it), or a thin line between the panes.
                Box(
                    Modifier.width(if (panes.gap > 1.dp) panes.gap else 1.dp).fillMaxHeight()
                        .background(if (panes.gap > 1.dp) androidx.compose.ui.graphics.Color.Black else MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f)),
                )
            }
            Box(
                Modifier.weight(1f).fillMaxHeight().then(
                    if (panes != null) Modifier.clipToBounds().consumeWindowInsets(WindowInsets.safeDrawing.only(WindowInsetsSides.Start)) else Modifier,
                ),
            ) {
                transition.AnimatedContent(
                    transitionSpec = {
                        if (twoPane.value && isPaneSwitch(initialState, targetState)) fadeIn(tween(160)) togetherWith fadeOut(tween(120))
                        else screenTransition(repo, initialState, targetState)
                    },
                ) { s ->
                    val key = keyOf(s)
                    // As on iOS: the screen underneath darkens a little as it is covered, and the one
                    // sliding over it casts a soft shadow from its leading edge. Both follow the slide
                    // (and the finger, since the gesture seeks this same transition).
                    val moving = transition.currentState != transition.targetState
                    val pop = moving && isBackTo(transition.currentState, transition.targetState)
                    val under = moving && !twoPane.value && (if (pop) s == transition.targetState else s == transition.currentState)
                    val over = moving && !twoPane.value && !under
                    val cover by this@AnimatedContent.transition.animateFloat(
                        transitionSpec = { tween(NAV_MS, easing = NavEase) }, label = "cover",
                    ) { st -> if (st == androidx.compose.animation.EnterExitState.Visible) 0f else 1f }
                    val dark = app.omnichat.ui.LocalSkin.current.dark
                    val edge = with(androidx.compose.ui.platform.LocalDensity.current) { 18.dp.toPx() }
                    val rtl = androidx.compose.ui.platform.LocalLayoutDirection.current == androidx.compose.ui.unit.LayoutDirection.Rtl
                    // Every screen paints its own background, so a sliding screen never shows through.
                    Box(
                        Modifier.fillMaxSize()
                            .then(
                                if (over) Modifier.drawBehind {
                                    // The shadow just outside the leading edge, fading out as the screen lands.
                                    val a = (if (dark) 0.45f else 0.16f) * (1f - cover * 0.3f)
                                    val x0 = if (rtl) size.width else 0f
                                    val x1 = if (rtl) size.width + edge else -edge
                                    drawRect(
                                        androidx.compose.ui.graphics.Brush.horizontalGradient(
                                            listOf(androidx.compose.ui.graphics.Color.Black.copy(alpha = a), androidx.compose.ui.graphics.Color.Transparent),
                                            startX = x0, endX = x1,
                                        ),
                                        topLeft = androidx.compose.ui.geometry.Offset(minOf(x0, x1), 0f),
                                        size = androidx.compose.ui.geometry.Size(edge, size.height),
                                    )
                                } else Modifier,
                            )
                            .background(MaterialTheme.colorScheme.background)
                            .then(
                                if (under) Modifier.drawWithContent {
                                    drawContent()
                                    drawRect(androidx.compose.ui.graphics.Color.Black.copy(alpha = (if (dark) 0.45f else 0.22f) * cover))
                                } else Modifier,
                            ),
                    ) {
                        when {
                            // The list is on the left: nothing is open on the right yet.
                            twoPane.value && isRoot(s) -> app.omnichat.ui.EmptyDetail(settings = s == Screen.Settings)
                            s == Screen.Inbox -> inboxContent()
                            s == Screen.Settings -> settingsContent()
                            else -> {
                                seen += key
                                saved.SaveableStateProvider(key) {
                                    androidx.compose.runtime.CompositionLocalProvider(LocalNavSeek provides seek) { ScreenContent(repo, s, openWelcome) }
                                }
                            }
                        }
                    }
                }
            }
        }
        // A locked feature's sheet, over whatever screen it was touched on; its button opens
        // the plans, and back from them returns here.
        app.omnichat.ui.UpsellHost(
            onInbox = current == Screen.Inbox,
            hasAccount = { runCatching { repo.networks().any { it.logins.isNotEmpty() } }.getOrDefault(false) },
            openPlans = { val here = screen.value; if (here !is Screen.Premium) screen.value = Screen.Premium(here) },
            openInvite = { val here = screen.value; if (here !is Screen.Invite) screen.value = Screen.Invite(here) },
        )
        // An invitation link that opened Mosaik: accepted or not by the person first.
        app.omnichat.ui.InviteLinkHost(openInvite = { val here = screen.value; if (here !is Screen.Invite) screen.value = Screen.Invite(here) })
        // What's new in this version, once after an update.
        app.omnichat.ui.WhatsNewHost(ready = current == Screen.Inbox)
        // A popup chosen on the licence server (a message, sharing, a free Premium trial).
        app.omnichat.ui.ServerPopupHost(
            repo,
            onInbox = current == Screen.Inbox,
            openPlans = { val here = screen.value; if (here !is Screen.Premium) screen.value = Screen.Premium(here) },
            openInvite = { val here = screen.value; if (here !is Screen.Invite) screen.value = Screen.Invite(here) },
        )
    }

    /** The inbox or the settings, with the state they keep (see [Screens]). */
    @Composable
    private fun RootContent(repo: Repo, root: Screen, saved: androidx.compose.runtime.saveable.SaveableStateHolder, seek: NavSeek, openWelcome: () -> Unit) {
        saved.SaveableStateProvider(keyOf(root)) {
            androidx.compose.runtime.CompositionLocalProvider(LocalNavSeek provides seek) { ScreenContent(repo, root, openWelcome) }
        }
    }

    /** Takes the back steps of a list shown beside an open screen, so they never run (see [Screens]). */
    private val inertBack = object : androidx.activity.OnBackPressedDispatcherOwner {
        override val onBackPressedDispatcher = androidx.activity.OnBackPressedDispatcher()
        override val lifecycle: androidx.lifecycle.Lifecycle get() = this@MainActivity.lifecycle
    }

    /** Where the settings lead from [here]: each screen opened there comes back to it. */
    private fun settingsNav(here: Screen, openWelcome: () -> Unit) = app.omnichat.ui.settings.SettingsNav(
        back = { screen.value = backOf(here) ?: Screen.Inbox },
        openPage = { screen.value = Screen.SettingsPage(it) },
        openAccounts = { screen.value = Screen.Accounts(here) },
        openProfile = { net, login -> screen.value = Screen.Profile(net, login) },
        openScheduled = { screen.value = Screen.Scheduled },
        openStarred = { screen.value = Screen.Starred("", here) },
        openAbout = { screen.value = Screen.About(here) },
        openPremium = { app.omnichat.ui.Upsell.focus = ""; screen.value = Screen.Premium(here) },
        openShield = { screen.value = Screen.Shield },
        openFolders = { screen.value = Screen.Folders(here) },
        openWork = { screen.value = Screen.Work },
        openWelcome = openWelcome,
        openInvite = { screen.value = Screen.Invite(here) },
        backLabel = if (here is Screen.SettingsPage && here.from is Screen.Accounts) tr("Accounts") else "",
    )

    @Composable
    private fun ScreenContent(repo: Repo, current: Screen, openWelcome: () -> Unit = {}) {
        when (current) {
            Screen.Inbox -> InboxScreen(
                repo,
                openInvite = { screen.value = Screen.Invite(Screen.Inbox) },
                openRoom = { chatFrom.remove(it); screen.value = Screen.Chat(it) },
                openSettings = { screen.value = Screen.Settings },
                openAccounts = { screen.value = Screen.Accounts(Screen.Inbox) },
                newChat = { screen.value = Screen.NewChat(it) },
                openList = { kind, network, account -> screen.value = Screen.ChatList(kind, network, account) },
                openFolders = { screen.value = Screen.Folders(Screen.Inbox) },
                openBroadcast = { ids -> screen.value = Screen.Broadcast("", ids, Screen.Inbox) },
                reconnect = { net, flow -> screen.value = Screen.Login(net, flow, Screen.Inbox, firstAccount = false) },
            )
            is Screen.ChatList -> app.omnichat.ui.SkinTheme(current.network) { app.omnichat.ui.ChatListScreen(
                repo, current.kind, current.network, current.account, back = { screen.value = Screen.Inbox },
                openRoom = { chatFrom[it] = current; screen.value = Screen.Chat(it) },
            ) }
            is Screen.Chat -> ChatScreen(
                repo, current.roomId, back = { screen.value = backOf(current) ?: Screen.Inbox },
                openInfo = { screen.value = Screen.Info(current.roomId, current) },
                openRoom = { screen.value = Screen.Chat(it) },
            )
            is Screen.Info -> app.omnichat.ui.SkinTheme(repo.knownNetwork(current.roomId).orEmpty()) { androidx.compose.material3.MaterialTheme(androidx.compose.material3.MaterialTheme.colorScheme.let { it.copy(surface = it.background) }) { ChatInfoScreen(
                repo, current.roomId, back = { screen.value = current.from },
                openGallery = { screen.value = Screen.Gallery(current.roomId, current) },
                openStarred = { screen.value = Screen.Starred(current.roomId, current) },
                openRoom = { screen.value = Screen.Chat(it) },
                openInfo = { screen.value = Screen.Info(it, current) },
            ) } }
            is Screen.NewChat -> NewChatScreen(
                repo, fixedNetwork = current.network, back = { screen.value = Screen.Inbox }, openRoom = { screen.value = Screen.Chat(it) },
                openAccounts = { screen.value = Screen.Accounts(current) },
            )
            Screen.Settings -> app.omnichat.ui.settings.SettingsScreen(repo, settingsNav(current, openWelcome))
            is Screen.SettingsPage -> app.omnichat.ui.settings.SettingsPageScreen(repo, current.id, settingsNav(current, openWelcome))
            is Screen.Premium -> app.omnichat.ui.PremiumScreen(repo, back = { screen.value = current.from }, openInvite = { screen.value = Screen.Invite(current) })
            is Screen.Invite -> app.omnichat.ui.InviteScreen(repo, back = { screen.value = current.from })
            // Ghost mode is part of the privacy page now.
            Screen.Ghost -> app.omnichat.ui.settings.SettingsPageScreen(repo, app.omnichat.ui.settings.SettingsPages.PRIVACY, settingsNav(current, openWelcome))
            is Screen.Folders -> app.omnichat.ui.FoldersScreen(
                repo, openFolder = { screen.value = Screen.Folder(it, current) },
                openBroadcasts = { screen.value = Screen.Broadcasts(current) }, back = { screen.value = current.from },
            )
            is Screen.Folder -> app.omnichat.ui.FolderScreen(
                repo, current.name, openRoom = { chatFrom[it] = current; screen.value = Screen.Chat(it) },
                openBroadcast = { screen.value = Screen.Broadcast(current.name, emptyList(), current) },
                renamed = { screen.value = current.copy(name = it) }, back = { screen.value = current.from },
            )
            is Screen.Broadcast -> app.omnichat.ui.BroadcastScreen(
                repo, current.folder, current.ids, sent = { screen.value = Screen.Broadcasts(current.from) }, back = { screen.value = current.from },
            )
            is Screen.Broadcasts -> app.omnichat.ui.BroadcastsScreen(
                repo, openRoom = { chatFrom[it] = current; screen.value = Screen.Chat(it) },
                compose = { screen.value = Screen.Broadcast("", emptyList(), current) }, back = { screen.value = current.from },
            )
            Screen.Work -> app.omnichat.ui.ProScreen(
                openFolders = { screen.value = Screen.Folders(Screen.Work) },
                openBroadcast = { screen.value = Screen.Broadcast("", emptyList(), Screen.Work) },
                openBroadcasts = { screen.value = Screen.Broadcasts(Screen.Work) },
                openReplies = { screen.value = Screen.QuickReplies },
                openScheduled = { screen.value = Screen.Scheduled },
                openFollowUps = { screen.value = Screen.FollowUps },
                openCards = { screen.value = Screen.Cards },
                openAway = { screen.value = Screen.Away },
                openStats = { screen.value = Screen.Stats },
                openAudience = { screen.value = Screen.Audience },
                back = { screen.value = backOf(current) ?: Screen.Settings },
            )
            Screen.QuickReplies -> app.omnichat.ui.QuickRepliesScreen(back = { screen.value = Screen.Work })
            Screen.FollowUps -> app.omnichat.ui.FollowUpsScreen(
                repo, openRoom = { chatFrom[it] = current; screen.value = Screen.Chat(it) },
                writeTo = { screen.value = Screen.Broadcast("", it, Screen.FollowUps) }, back = { screen.value = Screen.Work },
            )
            Screen.Audience -> app.omnichat.ui.AudienceScreen(repo, back = { screen.value = Screen.Work })
            Screen.Cards -> app.omnichat.ui.CardsScreen(repo, openRoom = { chatFrom[it] = current; screen.value = Screen.Chat(it) }, back = { screen.value = Screen.Work })
            Screen.Away -> app.omnichat.ui.AwayScreen(back = { screen.value = Screen.Work })
            Screen.Stats -> app.omnichat.ui.StatsScreen(repo, openRoom = { chatFrom[it] = current; screen.value = Screen.Chat(it) }, back = { screen.value = Screen.Work })
            Screen.Shield -> app.omnichat.ui.ShieldScreen(repo, openRoom = { screen.value = Screen.Chat(it) }, back = { screen.value = backOf(current) ?: Screen.Settings })
            is Screen.Profile -> ProfileScreen(repo, current.network, current.loginId, back = { screen.value = backOf(current) ?: Screen.Settings })
            Screen.Scheduled -> ScheduledScreen(repo, back = { screen.value = backOf(current) ?: Screen.Settings }, openRoom = { screen.value = Screen.Chat(it) })
            is Screen.Starred -> StarredScreen(repo, current.roomId, back = { screen.value = current.from }, openRoom = { screen.value = Screen.Chat(it) })
            is Screen.Gallery -> GalleryScreen(repo, current.roomId, back = { screen.value = current.from })
            is Screen.Accounts -> AccountsScreen(
                repo,
                back = { screen.value = current.from },
                backLabel = if (current.from == Screen.Inbox) tr("Messages") else tr("Settings"),
                login = { net, flow, first -> screen.value = Screen.Login(net, flow, current.from, first) },
                about = { screen.value = Screen.About(current) },
                invite = { screen.value = Screen.Invite(current) },
                openLabs = { screen.value = Screen.SettingsPage(app.omnichat.ui.settings.SettingsPages.LABS, from = current) },
            )
            is Screen.About -> AboutScreen(back = { screen.value = current.from })
            is Screen.Login -> LoginScreen(
                repo, current.network, current.flow,
                cancel = { if (screen.value == current) screen.value = Screen.Accounts(current.from) },
                done = {
                    // A login can still finish while its screen is sliding out after Back.
                    if (screen.value == current) {
                        screen.value = if (current.firstAccount && current.from == Screen.Inbox) Screen.Inbox
                            else Screen.Accounts(current.from)
                        if (current.network != "sms") askNotifications()
                    }
                },
            )
        }
    }

    companion object {
        const val EXTRA_ROOM = "room_id"
        const val EXTRA_SETTINGS = "open_settings"
        /** With [EXTRA_SETTINGS]: the settings page to show again (after a change of language). */
        const val EXTRA_SETTINGS_PAGE = "open_settings_page"
    }
}

@Composable
fun OmniTheme(content: @Composable () -> Unit) {
    // Keep system bar icon contrast in sync when dark/light mode changes dynamically.
    val dark = app.omnichat.ui.resolvedDarkTheme()
    val view = androidx.compose.ui.platform.LocalView.current
    if (!view.isInEditMode) {
        androidx.compose.runtime.SideEffect {
            val window = (view.context as? android.app.Activity)?.window ?: return@SideEffect
            val insets = androidx.core.view.WindowCompat.getInsetsController(window, view)
            insets.isAppearanceLightStatusBars = !dark
            insets.isAppearanceLightNavigationBars = !dark
        }
    }
    // Omnichat's own look on every screen; each network's screens switch to its skin unless unified.
    // Links tapped anywhere open only as web, mail, phone or map addresses (ui/Links.kt).
    val context = LocalContext.current
    val links = remember(context) { app.omnichat.ui.SafeUriHandler(context) }
    androidx.compose.runtime.CompositionLocalProvider(androidx.compose.ui.platform.LocalUriHandler provides links) {
        app.omnichat.ui.SkinTheme("", content)
    }
}


/** The list a chat was opened from, when it isn't the inbox (back returns there). */
private val chatFrom = java.util.concurrent.ConcurrentHashMap<String, Screen>()

/** Where back goes from a screen (null: the inbox, where back leaves the app). */
private fun backOf(s: Screen): Screen? = when (s) {
    Screen.Inbox -> null
    is Screen.Login -> Screen.Accounts(s.from)
    is Screen.Accounts -> s.from
    // The focus modes are a page of Notifications & calls.
    is Screen.SettingsPage -> if (s.from != null) s.from else if (s.id == app.omnichat.ui.settings.SettingsPages.FOCUS) Screen.SettingsPage(app.omnichat.ui.settings.SettingsPages.NOTIFICATIONS) else Screen.Settings
    Screen.Ghost -> Screen.Settings
    // Each screen opened from a settings page goes back to that page.
    is Screen.About -> s.from
    is Screen.Profile -> Screen.SettingsPage(app.omnichat.ui.settings.SettingsPages.network(s.network))
    Screen.Scheduled, Screen.Work -> Screen.SettingsPage(app.omnichat.ui.settings.SettingsPages.MESSAGES)
    Screen.Shield -> Screen.SettingsPage(app.omnichat.ui.settings.SettingsPages.PRIVACY)
    Screen.QuickReplies, Screen.FollowUps, Screen.Cards, Screen.Away, Screen.Stats, Screen.Audience -> Screen.Work
    is Screen.Premium -> s.from
    is Screen.Invite -> s.from
    is Screen.Folders -> s.from
    is Screen.Folder -> s.from
    is Screen.Broadcast -> s.from
    is Screen.Broadcasts -> s.from
    is Screen.Info -> s.from
    is Screen.Chat -> chatFrom[s.roomId] ?: Screen.Inbox
    is Screen.Starred -> s.from
    is Screen.Gallery -> s.from
    else -> Screen.Inbox
}

/** The two lists the panes are built around: the inbox and the settings. */
private fun isRoot(s: Screen) = s == Screen.Inbox || s == Screen.Settings

/** The list a screen belongs to: the settings for what is opened from them, else the inbox. */
private fun rootOf(s: Screen): Screen {
    var at: Screen? = s
    var n = 0
    while (at != null && n < 20) {
        if (at == Screen.Settings) return Screen.Settings
        at = backOf(at)
        n++
    }
    return Screen.Inbox
}

/** The chat a screen was opened from (the chat itself, its profile, its media), if any. */
private fun openChatOf(s: Screen): String? {
    var at: Screen? = s
    var n = 0
    while (at != null && n < 20) {
        if (at is Screen.Chat) return at.roomId
        at = backOf(at)
        n++
    }
    return null
}

/**
 * In two panes, a move that only changes what the right pane shows (opening a chat from the
 * list, another chat, closing it): a quick fade instead of a slide.
 */
private fun isPaneSwitch(from: Screen, to: Screen): Boolean {
    fun top(s: Screen) = isRoot(s) || backOf(s)?.let(::isRoot) == true
    return top(from) && top(to)
}

/** How many backs lead from a screen to the inbox. */
private fun depthOf(s: Screen): Int {
    var n = 0
    var at = backOf(s)
    while (at != null && n < 20) { n++; at = backOf(at) }
    return n
}

/** A key for the screen's saved state (it must fit in a Bundle). */
private fun keyOf(s: Screen): String = s.toString()

/**
 * Moves a seeking transition from one fraction to another, frame by frame, so the screens
 * keep exactly the place the gesture gave them (animateTo would start a new animation).
 */
private suspend fun <S> glideSeek(nav: SeekableTransitionState<S>, target: S, from: Float, to: Float) {
    // [from] and [to] are positions (0..1 of the width); the screen decelerates to the end, in a
    // time that shrinks with the distance left, as a released iOS screen does.
    val ms = (kotlin.math.abs(to - from) * 340f).coerceAtLeast(110f)
    val start = androidx.compose.runtime.withFrameNanos { it }
    while (true) {
        val t = ((androidx.compose.runtime.withFrameNanos { it } - start) / 1_000_000f / ms).coerceAtMost(1f)
        val eased = 1f - (1f - t) * (1f - t) * (1f - t)
        nav.seekTo(timeForPosition(from + (to - from) * eased), target)
        if (t >= 1f) break
    }
}

/** The curve of the screens' slide: quick off the mark, long gentle landing (iOS's push). */
internal val NavEase = androidx.compose.animation.core.CubicBezierEasing(0.32f, 0.72f, 0f, 1f)
internal const val NAV_MS = 420

/** The point of the slide's time where the screen stands at [position] (inverts [NavEase]). */
internal fun timeForPosition(position: Float): Float {
    val p = position.coerceIn(0f, 1f)
    var lo = 0f
    var hi = 1f
    repeat(20) {
        val mid = (lo + hi) / 2
        if (NavEase.transform(mid) < p) lo = mid else hi = mid
    }
    return (lo + hi) / 2
}

/** Which way Snapchat's chat leaves on the next back (set by the gesture that starts it). */
object SnapPop {
    @Volatile var toRight = false
}

/** The swipes that move between screens live; null outside the app's screens (previews). */
val LocalNavSeek = androidx.compose.runtime.staticCompositionLocalOf<NavSeek?> { null }

/**
 * Lets a gesture inside a screen move the screens with the finger: [drag] with how far the
 * finger went (0..1 of the screen width), then [release] to finish the move or cancel it.
 */
class NavSeek internal constructor(
    private val scope: kotlinx.coroutines.CoroutineScope,
    private val nav: SeekableTransitionState<Screen>,
    private val here: () -> Screen,
    private val commit: (Screen) -> Unit,
    private val stopGlide: () -> Unit,
) {
    private val wanted = kotlinx.coroutines.flow.MutableStateFlow<Pair<Screen, Float>?>(null)
    private var follower: kotlinx.coroutines.Job? = null
    private var glide: kotlinx.coroutines.Job? = null
    private var from: Screen? = null

    /** The screen being pulled in and not yet open (a chat shown this way is not read yet). */
    var peeking by mutableStateOf<Screen?>(null)
        private set

    /** True while a gesture is moving the screens (another gesture should not start). */
    val active get() = follower?.isActive == true || glide?.isActive == true

    fun drag(target: Screen, progress: Float) {
        if (target == here()) return
        stopGlide()
        glide?.cancel()
        if (from == null) from = here()
        peeking = target
        // The slide is eased; the time that puts the screen right under the finger.
        wanted.value = target to progress.coerceIn(0f, 1f)
        if (follower?.isActive != true) follower = scope.launch {
            wanted.collect { p -> if (p != null) nav.seekTo(timeForPosition(p.second), p.first) }
        }
    }

    /** Ends the gesture: [open] finishes the move to [target], otherwise it slides back. */
    fun release(target: Screen, open: Boolean) {
        follower?.cancel()
        follower = null
        val at = wanted.value?.second ?: 0f
        wanted.value = null
        val start = from ?: here()
        from = null
        glide = scope.launch {
            try {
                if (open) {
                    glideSeek(nav, target, at, 1f)
                    nav.snapTo(target)
                    commit(target)
                } else {
                    glideSeek(nav, target, at, 0f)
                    nav.snapTo(start)
                }
            } finally {
                peeking = null
            }
        }
    }

}

/** Going to a screen that back leads to: the reverse animation. */
private fun isBackTo(from: Screen, to: Screen): Boolean {
    var s: Screen? = backOf(from)
    while (s != null) {
        if (s == to) return true
        s = backOf(s)
    }
    return false
}

/** The network whose look a screen has ("" for Omnichat's own screens). */
private fun networkOf(repo: Repo, s: Screen): String = when (s) {
    is Screen.Chat -> repo.knownNetwork(s.roomId).orEmpty()
    is Screen.Info -> repo.knownNetwork(s.roomId).orEmpty()
    is Screen.Gallery -> repo.knownNetwork(s.roomId).orEmpty()
    is Screen.NewChat -> s.network
    else -> ""
}

/**
 * Snappy iOS-style parallax push/pop transition for all screens, with zero artificial delay.
 * Incoming slides from 100% -> 0% while outgoing subtly parallax-slides 0% -> -24% (reversed on pop).
 * Snapchat chats preserve their left-side slide direction.
 */
private fun AnimatedContentTransitionScope<Screen>.screenTransition(repo: Repo, from: Screen, to: Screen): ContentTransform {
    val pop = isBackTo(from, to)
    val top = if (pop) from else to
    val net = networkOf(repo, top)
    val spec = tween<IntOffset>(NAV_MS, easing = NavEase)
    // Snapchat's chat comes in from the left, pulled by a swipe right on the friend's row;
    // it leaves to the left (pushed back) unless a back gesture from the left edge pulls it right.
    val snapChat = net == "snapchat" && top is Screen.Chat
    val side = if (snapChat && !(pop && SnapPop.toRight)) -1 else 1
    // Drawn by depth: the deeper screen always over the one it came from. (A fixed "below" for every
    // back tied the two screens of a second back in a row, and the arriving one covered the leaving one.)
    return if (!pop) {
        (slideInHorizontally(spec) { side * it } togetherWith slideOutHorizontally(spec) { -side * (it * 30 / 100) })
            .apply { targetContentZIndex = maxOf(depthOf(to), depthOf(from) + 1).toFloat() }
    } else {
        (slideInHorizontally(spec) { -side * (it * 30 / 100) } togetherWith slideOutHorizontally(spec) { side * it })
            .apply { targetContentZIndex = minOf(depthOf(to), depthOf(from) - 1).toFloat() }
    }
}
