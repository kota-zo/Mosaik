package app.omnichat.ui

import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.FiberManualRecord
import app.omnichat.shown
import app.omnichat.tr
import android.content.Context
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.material.icons.filled.Alarm
import androidx.compose.material.icons.filled.AutoAwesome
import androidx.compose.material.icons.filled.BatteryChargingFull
import androidx.compose.material.icons.filled.Bookmark
import androidx.compose.material.icons.filled.BugReport
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.Storage
import androidx.compose.material.icons.filled.Work
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.GraphicEq
import androidx.compose.material.icons.filled.Language
import androidx.compose.material.icons.filled.Lightbulb
import androidx.compose.material.icons.filled.Forum
import androidx.compose.material.icons.filled.Shield
import androidx.compose.material.icons.filled.Link
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.Palette
import androidx.compose.material.icons.filled.PhotoCamera
import androidx.compose.material.icons.filled.Slideshow
import androidx.compose.material.icons.filled.ScheduleSend
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material.icons.filled.Wallpaper
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.Videocam
import androidx.compose.material.icons.filled.WorkspacePremium
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.DatePicker
import androidx.compose.material3.DatePickerDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TimePicker
import androidx.compose.material3.rememberDatePickerState
import androidx.compose.material3.rememberTimePickerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.omnichat.Networks
import app.omnichat.OmniApp
import app.omnichat.Premium
import app.omnichat.Prefs
import app.omnichat.Repo
import app.omnichat.Room
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.text.DateFormat
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material.icons.filled.WbTwilight
import androidx.compose.material.icons.filled.WbSunny
import androidx.compose.material.icons.filled.CalendarMonth
import androidx.compose.material.icons.filled.EditCalendar
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.rememberModalBottomSheetState
import java.text.SimpleDateFormat
import java.util.Locale
import java.util.Calendar
import java.util.Date

// --- Your profile on a network ---

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ProfileScreen(repo: Repo, network: String, loginId: String = "", back: () -> Unit) {
    // TikTok: the user's profile as TikTok shows it (its videos; it is changed in TikTok).
    if (network == "tiktok" && repo.rustEngine) return TikTokProfilePage(repo, "", close = back)
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var profile by remember { mutableStateOf<JSONObject?>(null) }
    var name by remember { mutableStateOf("") }
    var about by remember { mutableStateOf("") }
    var photo by remember { mutableStateOf<ImageBitmap?>(null) }
    var busy by remember { mutableStateOf(false) }
    var message by remember { mutableStateOf<String?>(null) }
    suspend fun load() {
        val p = runCatching { repo.myProfile(network, loginId) }.onFailure { message = if (network == "snapchat") tr("Your Snapchat profile can't be shown or changed here yet.") else it.shown }.getOrNull() ?: return
        profile = p
        name = p.optString("name")
        about = p.optString("about")
        val file = p.optString("avatar_file").ifEmpty { p.optString("avatar").takeIf { it.isNotEmpty() }?.let { repo.mediaPath(it) }.orEmpty() }
        photo = if (file.isNotEmpty()) loadBitmap(file, 600) else null
    }
    LaunchedEffect(network) { load() }
    // The chosen photo is framed first (round window, move and zoom), as the apps do.
    var cropping by remember { mutableStateOf<android.net.Uri?>(null) }
    val pickPhoto = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri -> cropping = uri }
    cropping?.let { uri ->
        AvatarCropDialog(uri, close = { cropping = null }) { path ->
            cropping = null
            scope.launch {
                busy = true
                runCatching { repo.setMyAvatar(network, path, loginId) }
                    .onSuccess { message = tr("Photo changed"); load() }.onFailure { message = it.shown }
                busy = false
            }
        }
    }
    SkinTheme(network) {
        LargeTitlePage(title = tr("Your %1\$s profile", Networks.name(network)), back = back, grouped = false) { item(key = "profile") {
            val p = profile
            Column(Modifier.fillMaxWidth().padding(16.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                if (p == null) {
                    val m = message
                    if (m == null) SkeletonProfile() else Text(m)
                    return@Column
                }
                val editable = p.optBoolean("can_edit")
                val photoEditable = editable && network != "instagram"
                Box(Modifier.size(132.dp).clip(CircleShape).background(MaterialTheme.colorScheme.surfaceVariant), contentAlignment = Alignment.Center) {
                    val bmp = photo
                    if (bmp != null) Image(bmp, contentDescription = tr("Profile photo"), modifier = Modifier.size(132.dp), contentScale = ContentScale.Crop)
                    else Text(name.take(1).uppercase(), style = MaterialTheme.typography.displaySmall)
                }
                if (photoEditable) Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(top = 8.dp)) {
                    TextButton(enabled = !busy, onClick = { pickPhoto.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) }) {
                        Icon(Icons.Default.Edit, contentDescription = null); Text(tr(" Change photo"))
                    }
                    if (photo != null) TextButton(enabled = !busy, onClick = {
                        scope.launch {
                            busy = true
                            runCatching { repo.setMyAvatar(network, "", loginId) }.onSuccess { photo = null; message = tr("Photo removed") }.onFailure { message = it.shown }
                            busy = false
                        }
                    }) { Icon(Icons.Default.Delete, contentDescription = null); Text(tr(" Remove")) }
                }
                listOf(p.optString("username").takeIf { it.isNotEmpty() }?.let { "@$it" }, p.optString("phone").takeIf { it.isNotEmpty() })
                    .filterNotNull().forEach { Text(it, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp)) }
                OutlinedTextField(
                    name, { name = it }, label = { Text(tr("Name")) }, singleLine = true, enabled = editable && !busy,
                    modifier = Modifier.fillMaxWidth().padding(top = 16.dp),
                )
                OutlinedTextField(
                    about, { about = it }, label = { Text(if (network == "whatsapp") tr("About") else tr("Bio")) }, enabled = editable && !busy,
                    modifier = Modifier.fillMaxWidth().padding(top = 8.dp), minLines = 2,
                )
                if (!editable) Text(
                    tr("Changing your profile isn't possible from here on %1\$s yet.", Networks.name(network)),
                    style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(top = 8.dp),
                )
                if (editable) Button(
                    enabled = !busy, modifier = Modifier.padding(top = 16.dp),
                    onClick = {
                        scope.launch {
                            busy = true
                            val errors = mutableListOf<String>()
                            if (name.trim() != p.optString("name")) runCatching { repo.setMyName(network, name.trim(), loginId) }.onFailure { errors += it.shown.orEmpty() }
                            if (about != p.optString("about")) runCatching { repo.setMyAbout(network, about, loginId) }.onFailure { errors += it.shown.orEmpty() }
                            message = if (errors.isEmpty()) tr("Saved") else errors.joinToString("\n")
                            if (errors.isEmpty()) load()
                            busy = false
                        }
                    },
                ) { Text(tr("Save")) }
                message?.let { Text(it, modifier = Modifier.padding(top = 12.dp), style = MaterialTheme.typography.bodySmall) }
            }
        } }
    }
}

// --- Scheduled and starred messages ---

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ScheduledScreen(repo: Repo, back: () -> Unit, openRoom: (String) -> Unit) {
    val skin = LocalSkin.current
    var list by remember { mutableStateOf<List<Repo.ScheduledMessage>?>(null) }
    var rooms by remember { mutableStateOf<Map<String, Room>>(emptyMap()) }
    var editing by remember { mutableStateOf<Repo.ScheduledMessage?>(null) }
    LaunchedEffect(Unit) {
        rooms = runCatching { repo.rooms() }.getOrDefault(emptyList()).associateBy { it.id }
        list = runCatching { repo.scheduled() }.getOrDefault(emptyList())
        OmniApp.instance.changes.filter { it.kind == "scheduled" }.collect { list = runCatching { repo.scheduled() }.getOrDefault(list.orEmpty()) }
    }
    LargeTitlePage(title = tr("Scheduled messages"), back = back, grouped = false) {
        val l = list
        when {
            l == null -> item(key = "loading") { SkeletonRows(rows = 4, avatar = 40.dp) }
            l.isEmpty() -> item(key = "empty") {
                EmptyState(Icons.Default.ScheduleSend, tr("Nothing scheduled. In a chat, hold the send button to send a message later."))
            }
            else -> l.sortedBy { it.sendAt }.groupBy { dayStart(it.sendAt) }.forEach { (day, ofDay) ->
                item(key = "day-$day") {
                    Text(
                        dayTitle(day), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = skin.textDim,
                        modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 18.dp, bottom = 4.dp),
                    )
                }
                items(ofDay, key = { it.id }) { s ->
                    val swipe = rememberSwipeToDismissBoxState()
                    SwipeToDismissBox(
                        state = swipe,
                        enableDismissFromStartToEnd = false,
                        onDismiss = {
                            list = list?.filterNot { it.id == s.id }
                            deleteScheduled(repo, s)
                        },
                        backgroundContent = {
                            Box(
                                Modifier.fillMaxSize().background(AppleColors.iosRed(skin.dark)).padding(end = 24.dp),
                                contentAlignment = Alignment.CenterEnd,
                            ) { Icon(Icons.Default.Delete, contentDescription = tr("Delete"), tint = Color.White) }
                        },
                    ) {
                        Box(Modifier.fillMaxWidth().background(skin.background)) {
                            ScheduledRow(s, rooms[s.roomId]?.name.orEmpty(), { openRoom(s.roomId) }, { editing = s }, repo = repo, room = rooms[s.roomId])
                        }
                    }
                }
            }
        }
    }
    editing?.let { s -> EditScheduledDialog(repo, s, open = { openRoom(s.roomId) }) { editing = null } }
}

/** Midnight of the day of [ts], in the phone's time zone. */
private fun dayStart(ts: Long): Long = Calendar.getInstance().apply {
    timeInMillis = ts; set(Calendar.HOUR_OF_DAY, 0); set(Calendar.MINUTE, 0); set(Calendar.SECOND, 0); set(Calendar.MILLISECOND, 0)
}.timeInMillis

/** "Today", "Tomorrow", the weekday within a week, else the date. */
private fun dayTitle(day: Long): String {
    val days = Math.round((day - dayStart(System.currentTimeMillis())) / 86_400_000.0)
    return when {
        days == 0L -> tr("Today")
        days == 1L -> tr("Tomorrow")
        days in 2L..6L -> SimpleDateFormat("EEEE", Locale.getDefault()).format(Date(day)).replaceFirstChar { it.titlecase() }
        else -> DateFormat.getDateInstance(DateFormat.LONG).format(Date(day))
    }
}

/**
 * Cancels a scheduled message, with an Undo in the banner that schedules it again for the same time
 * (while that time is still ahead).
 */
internal fun deleteScheduled(repo: Repo, s: Repo.ScheduledMessage) {
    OmniApp.instance.scope.launch {
        runCatching { repo.cancelScheduled(s.id) }
            .onSuccess {
                val undo: (() -> Unit)? = if (s.state != "failed" && s.sendAt > System.currentTimeMillis()) {
                    {
                        OmniApp.instance.scope.launch {
                            runCatching { repo.scheduleMessage(s.roomId, s.body, s.sendAt, s.path) }
                                .onFailure { Banner.error(it.shown ?: tr("It didn't work")) }
                        }
                    }
                } else null
                Banner.done(tr("Deleted"), undo)
            }
            .onFailure { Banner.error(it.shown ?: tr("It didn't work")) }
    }
}

/** A small icon before a line of text, in place of an emoji. */
@Composable
internal fun IconText(
    icon: androidx.compose.ui.graphics.vector.ImageVector?,
    text: String,
    color: Color,
    modifier: Modifier = Modifier,
    style: androidx.compose.ui.text.TextStyle = MaterialTheme.typography.bodyMedium,
    maxLines: Int = 1,
    fontWeight: FontWeight? = null,
) {
    Row(modifier, verticalAlignment = Alignment.CenterVertically) {
        if (icon != null) {
            Icon(icon, contentDescription = null, tint = color, modifier = Modifier.size(16.dp))
            Spacer(Modifier.width(5.dp))
        }
        Text(text, color = color, style = style, maxLines = maxLines, overflow = TextOverflow.Ellipsis, fontWeight = fontWeight)
    }
}

/**
 * A scheduled message: the chat's photo and name (when [roomName] is given), the time, and the
 * message in a bubble of the user's colour. A tap on the photo or name opens the chat ([open]), a
 * tap elsewhere changes it ([edit]).
 */
@Composable
internal fun ScheduledRow(
    s: Repo.ScheduledMessage,
    roomName: String,
    open: () -> Unit,
    edit: () -> Unit,
    repo: Repo? = null,
    room: Room? = null,
) {
    val skin = LocalSkin.current
    val failed = s.state == "failed"
    val time = DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(s.sendAt))
    Row(Modifier.fillMaxWidth().clickable(onClick = edit).padding(horizontal = 16.dp, vertical = 8.dp)) {
        if (roomName.isNotEmpty() && repo != null) {
            Box(Modifier.clip(CircleShape).clickable(onClick = open)) { Avatar(repo, roomName, room?.avatar.orEmpty(), room?.network.orEmpty(), 40.dp) }
            Spacer(Modifier.width(12.dp))
        }
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (roomName.isNotEmpty()) Text(
                    roomName, fontWeight = FontWeight.SemiBold, color = skin.text, maxLines = 1, overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f).clickable(onClick = open),
                ) else Spacer(Modifier.weight(1f))
                IconText(
                    if (failed) Icons.Default.ErrorOutline else Icons.Default.Schedule,
                    if (failed) tr("Not sent: %1\$s", s.error) else time,
                    if (failed) AppleColors.iosRed(skin.dark) else skin.textDim,
                    style = MaterialTheme.typography.labelMedium,
                    modifier = Modifier.padding(start = 8.dp).widthIn(max = 220.dp),
                )
            }
            Box(Modifier.fillMaxWidth().padding(start = 32.dp, top = 6.dp), contentAlignment = Alignment.CenterEnd) {
                Row(
                    Modifier.clip(RoundedCornerShape(18.dp)).background(skin.mineBrush).padding(horizontal = 14.dp, vertical = 9.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (s.kind == "file") {
                        Icon(Icons.Default.AttachFile, contentDescription = null, tint = skin.onMine, modifier = Modifier.size(16.dp))
                        Spacer(Modifier.width(5.dp))
                    }
                    Text(s.body.ifEmpty { tr("File") }, color = skin.onMine, maxLines = 4, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }
}

/** Changes a scheduled message in a sheet: its text and its time; or deletes it. [open] adds a row to open its chat. */
@Composable
internal fun EditScheduledDialog(repo: Repo, s: Repo.ScheduledMessage, open: (() -> Unit)? = null, close: () -> Unit) {
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    var text by remember { mutableStateOf(s.body) }
    var at by remember { mutableStateOf(s.sendAt) }
    var picking by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    MosaikSheet(title = tr("Scheduled message"), onDismiss = close) { sheet ->
        SheetCard { SheetField(text, { text = it }, singleLine = false) }
        SheetCard {
            IosSettingsRow(
                title = whenText(at), icon = Icons.Default.Schedule, iconColor = AppleColors.iosBlue(skin.dark),
                onClick = { picking = true },
            )
            if (open != null) {
                IosInsetDivider(startIndent = 55.dp)
                IosSettingsRow(
                    title = tr("Open the chat"), icon = Icons.Default.Forum, iconColor = AppleColors.iosGreen(skin.dark),
                    onClick = { sheet.close(open) },
                )
            }
        }
        error?.let { Text(it, color = AppleColors.iosRed(skin.dark), style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 10.dp)) }
        SheetButton(tr("Save"), onClick = {
            scope.launch {
                runCatching { repo.editScheduled(s.id, text, if (at != s.sendAt) at else 0) }.onSuccess { sheet.close() }.onFailure { error = it.shown }
            }
        })
        SheetButton(tr("Delete"), destructive = true, primary = false, onClick = { sheet.close { deleteScheduled(repo, s) } })
    }
    if (picking) SchedulePicker(close = { picking = false }, preview = text) { at = it; picking = false }
}

/** "Today at 18:00", "Tomorrow at 09:00", or the date. */
internal fun whenText(ts: Long): String {
    val then = Calendar.getInstance().apply { timeInMillis = ts }
    val now = Calendar.getInstance()
    val time = DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(ts))
    val days = then.get(Calendar.DAY_OF_YEAR) - now.get(Calendar.DAY_OF_YEAR) + 365 * (then.get(Calendar.YEAR) - now.get(Calendar.YEAR))
    return when (days) {
        0 -> tr("Today at %1\$s", time)
        1 -> tr("Tomorrow at %1\$s", time)
        else -> tr("%1\$s at %2\$s", DateFormat.getDateInstance(DateFormat.MEDIUM).format(Date(ts)), time)
    }
}

/**
 * When to send: a sheet of quick choices (in 1 hour, tonight, tomorrow morning, Monday) in the
 * grouped-settings style, the message shown above them; or a date and time.
 * [to] names the chat ("" leaves the line out), [preview] is the message to send ("" for none).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SchedulePicker(title: String = tr("Send later"), close: () -> Unit, to: String = "", preview: String = "", pick: (Long) -> Unit) {
    var step by remember { mutableStateOf("quick") }
    val dateState = rememberDatePickerState(initialSelectedDateMillis = System.currentTimeMillis())
    val timeState = rememberTimePickerState(initialHour = (Calendar.getInstance().get(Calendar.HOUR_OF_DAY) + 1) % 24, initialMinute = 0)
    fun at(daysAhead: Int, hour: Int): Long = Calendar.getInstance().apply {
        add(Calendar.DAY_OF_YEAR, daysAhead); set(Calendar.HOUR_OF_DAY, hour); set(Calendar.MINUTE, 0); set(Calendar.SECOND, 0); set(Calendar.MILLISECOND, 0)
    }.timeInMillis
    when (step) {
        "quick" -> {
            val skin = LocalSkin.current
            val scope = rememberCoroutineScope()
            val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
            var chosen by remember { mutableStateOf(-1) }
            val now = remember { System.currentTimeMillis() }
            // Next Monday at 9:00, unless that is already tomorrow morning.
            val mondayIn = remember { ((Calendar.MONDAY - Calendar.getInstance().get(Calendar.DAY_OF_WEEK) + 7) % 7).let { if (it == 0) 7 else it } }
            val options = remember {
                listOfNotNull(
                    QuickWhen(tr("In 1 hour"), Icons.Default.Schedule, Color(0xFF0A84FF), now + 3_600_000),
                    at(0, 20).takeIf { it > now + 60_000 }?.let { QuickWhen(tr("Tonight"), Icons.Default.WbTwilight, Color(0xFFFF9F0A), it) },
                    QuickWhen(tr("Tomorrow morning"), Icons.Default.WbSunny, Color(0xFF30D158), at(1, 9)),
                    if (mondayIn > 1) at(mondayIn, 9).let { QuickWhen(SimpleDateFormat("EEEE", Locale.getDefault()).format(Date(it)).replaceFirstChar { c -> c.titlecase() }, Icons.Default.CalendarMonth, Color(0xFF5E5CE6), it) } else null,
                )
            }
            fun dismiss(then: () -> Unit) { scope.launch { sheet.hide() }.invokeOnCompletion { then() } }
            ModalBottomSheet(onDismissRequest = close, sheetState = sheet, containerColor = AppleColors.groupedBg(skin.dark)) {
                Column(Modifier.fillMaxWidth().navigationBarsPadding().padding(bottom = 16.dp)) {
                    Row(Modifier.padding(start = 22.dp, end = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(title, style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold, color = skin.text, modifier = Modifier.weight(1f))
                        Box(
                            Modifier.size(32.dp).clip(CircleShape).background(AppleColors.cardSecondary(skin.dark)).clickable { dismiss(close) },
                            contentAlignment = Alignment.Center,
                        ) { Icon(Icons.Default.Close, contentDescription = tr("Cancel"), tint = skin.textDim, modifier = Modifier.size(18.dp)) }
                    }
                    if (to.isNotEmpty()) Text(
                        tr("To %1\$s", to), style = MaterialTheme.typography.bodyMedium, color = skin.textDim, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 2.dp),
                    )
                    if (preview.isNotBlank()) Box(Modifier.fillMaxWidth().padding(start = 64.dp, end = 16.dp, top = 14.dp), contentAlignment = Alignment.CenterEnd) {
                        Text(
                            preview.trim(), color = skin.onMine, maxLines = 4, overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.clip(RoundedCornerShape(18.dp)).background(skin.mineBrush).padding(horizontal = 14.dp, vertical = 9.dp),
                        )
                    }
                    IosGroupedCard(Modifier.padding(start = 16.dp, end = 16.dp, top = 16.dp)) {
                        options.forEachIndexed { i, o ->
                            val time = DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(o.at))
                            IosSettingsRow(
                                title = o.label, icon = o.icon, iconColor = o.color, showChevron = false,
                                trailing = {
                                    androidx.compose.animation.Crossfade(chosen == i, label = "chosen") { on ->
                                        if (on) Icon(Icons.Default.CheckCircle, contentDescription = null, tint = AppleColors.iosBlue(skin.dark), modifier = Modifier.size(22.dp))
                                        else Text(time, style = MaterialTheme.typography.bodyMedium, color = skin.textDim)
                                    }
                                },
                                onClick = {
                                    if (chosen < 0) {
                                        chosen = i
                                        // The tick shows a moment, then the sheet goes down.
                                        scope.launch { kotlinx.coroutines.delay(220); sheet.hide() }.invokeOnCompletion { pick(o.at) }
                                    }
                                },
                            )
                            IosInsetDivider(startIndent = 55.dp)
                        }
                        IosSettingsRow(
                            title = tr("Pick a date and time…"), icon = Icons.Default.EditCalendar, iconColor = Color(0xFF8E8E93),
                            onClick = { dismiss { step = "date" } },
                        )
                    }
                }
            }
        }
        "date" -> DatePickerDialog(
            onDismissRequest = close,
            confirmButton = { TextButton(onClick = { step = "time" }) { Text(tr("Next")) } },
            dismissButton = { TextButton(onClick = close) { Text(tr("Cancel")) } },
        ) { DatePicker(dateState) }
        else -> AlertDialog(
            onDismissRequest = close,
            title = { Text(tr("Time")) },
            text = { TimePicker(timeState) },
            confirmButton = {
                TextButton(onClick = {
                    // The date picker gives UTC midnight of the chosen day.
                    val day = Calendar.getInstance(java.util.TimeZone.getTimeZone("UTC")).apply { timeInMillis = dateState.selectedDateMillis ?: System.currentTimeMillis() }
                    val ts = Calendar.getInstance().apply {
                        set(day.get(Calendar.YEAR), day.get(Calendar.MONTH), day.get(Calendar.DAY_OF_MONTH), timeState.hour, timeState.minute, 0)
                        set(Calendar.MILLISECOND, 0)
                    }.timeInMillis
                    pick(ts)
                }) { Text(tr("OK")) }
            },
            dismissButton = { TextButton(onClick = close) { Text(tr("Cancel")) } },
        )
    }
}

private class QuickWhen(val label: String, val icon: androidx.compose.ui.graphics.vector.ImageVector, val color: Color, val at: Long)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun StarredScreen(repo: Repo, roomId: String = "", back: () -> Unit, openRoom: (String) -> Unit) {
    val skin = LocalSkin.current
    var list by remember { mutableStateOf<List<JSONObject>?>(null) }
    var rooms by remember { mutableStateOf<Map<String, Room>>(emptyMap()) }
    LaunchedEffect(Unit) {
        rooms = runCatching { repo.rooms() }.getOrDefault(emptyList()).associateBy { it.id }
        list = runCatching { repo.starred(roomId) }.getOrDefault(emptyList())
        OmniApp.instance.changes.filter { it.kind == "starred" || it.kind == "hidden" }.collect {
            list = runCatching { repo.starred(roomId) }.getOrDefault(list.orEmpty())
        }
    }
    LargeTitlePage(title = tr("Starred messages"), back = back, grouped = false) {
        val l = list
        when {
            l == null -> item(key = "loading") { SkeletonRows(rows = 5, avatar = 44.dp) }
            l.isEmpty() -> item(key = "empty") {
                EmptyState(Icons.Default.Star, tr("No starred messages. Hold a message and choose Star to keep it here."))
            }
            else -> items(l, key = { it.getString("id") }) { m ->
                val c = m.optJSONObject("content") ?: JSONObject()
                val room = rooms[m.optString("room_id")]
                val roomName = m.optString("room_name").ifEmpty { room?.name.orEmpty() }
                Row(
                    Modifier.fillMaxWidth().clickable { openRoom(m.getString("room_id")) }.padding(horizontal = 16.dp, vertical = 10.dp),
                ) {
                    Avatar(repo, roomName, room?.avatar.orEmpty(), room?.network.orEmpty(), 44.dp)
                    Spacer(Modifier.width(12.dp))
                    Column(Modifier.weight(1f)) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text(
                                (if (m.optBoolean("mine")) tr("You") else m.optString("sender_name")) +
                                    if (roomId.isEmpty()) " · " + m.optString("room_name") else "",
                                fontWeight = FontWeight.SemiBold, color = skin.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                            )
                            Icon(Icons.Default.Star, contentDescription = null, tint = AppleColors.iosOrange(skin.dark), modifier = Modifier.padding(start = 6.dp).size(14.dp))
                            Text(formatTime(m.optLong("ts")), style = MaterialTheme.typography.labelSmall, color = skin.textDim, modifier = Modifier.padding(start = 4.dp))
                        }
                        val (icon, text) = when (c.optString("msgtype")) {
                            "m.image" -> Icons.Default.PhotoCamera to tr("Photo")
                            "m.video" -> Icons.Default.Videocam to tr("Video")
                            "m.audio" -> Icons.Default.Mic to tr("Voice message")
                            "m.file" -> Icons.Default.AttachFile to c.optString("body")
                            else -> null to c.optString("body")
                        }
                        IconText(icon, text, skin.textDim, modifier = Modifier.padding(top = 2.dp), maxLines = 4)
                    }
                }
                IosInsetDivider(startIndent = 72.dp)
            }
        }
    }
}

/** Shares a file through Android's share sheet (export of a chat, a saved file...). */
fun shareFile(context: Context, file: java.io.File, mime: String) {
    val uri = androidx.core.content.FileProvider.getUriForFile(context, context.packageName + ".files", file)
    val send = android.content.Intent(android.content.Intent.ACTION_SEND).apply {
        type = mime
        putExtra(android.content.Intent.EXTRA_STREAM, uri)
        // Also as ClipData, so the share sheet itself may read it (for its preview).
        clipData = android.content.ClipData.newRawUri(file.name, uri)
        addFlags(android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }
    context.startActivity(android.content.Intent.createChooser(send, null).addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK))
}

@Composable
internal fun RemindersDialog(close: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    var list by remember { mutableStateOf(emptyList<app.omnichat.Reminders.Reminder>()) }
    LaunchedEffect(Unit) { list = runCatching { app.omnichat.Reminders.list(context) }.getOrDefault(emptyList()) }
    MosaikSheet(title = tr("Reminders"), onDismiss = close) {
        if (list.isEmpty()) EmptyState(Icons.Default.Alarm, tr("No reminders. Hold a message and choose \"Remind me\"."))
        else SheetCard(Modifier.heightIn(max = 520.dp)) {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                list.forEachIndexed { i, r ->
                    IosSettingsRow(
                        title = r.roomName,
                        subtitle = whenText(r.at) + "\n" + r.text,
                        icon = Icons.Default.Alarm, iconColor = AppleColors.iosOrange(skin.dark),
                        showChevron = false, titleMaxLines = 1, subtitleMaxLines = 3,
                        trailing = {
                            IconButton(onClick = {
                                scope.launch {
                                    runCatching { app.omnichat.Reminders.remove(context, r.id) }
                                    list = runCatching { app.omnichat.Reminders.list(context) }.getOrDefault(list)
                                }
                            }) {
                                Icon(Icons.Default.Delete, contentDescription = tr("Delete"), tint = AppleColors.iosRed(skin.dark))
                            }
                        },
                    )
                    if (i < list.lastIndex) IosInsetDivider(startIndent = 55.dp)
                }
            }
        }
    }
}
