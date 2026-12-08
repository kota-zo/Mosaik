package app.omnichat.ui

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.border
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.DoneAll
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.outlined.Campaign
import androidx.compose.material.icons.outlined.Forum
import androidx.compose.material.icons.outlined.MarkunreadMailbox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.key
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.omnichat.Repo
import app.omnichat.Room
import app.omnichat.tr

/** Persistent Discord navigation state kept when returning from a channel or DM. */
object DiscordNav {
    /** "" = Direct Messages; otherwise the selected guild's communityId. */
    val selectedServer = mutableStateOf("")
    /** Last Discord room opened, so swiping right-to-left jumps back into it. */
    val lastRoom = mutableStateOf("")
}

/**
 * Official Discord two-pane layout: vertical Server Rail on the left (DMs icon on top,
 * then each guild), and a rounded sheet on the right showing either Direct Messages or the
 * selected server's categories and channels. Swiping right-to-left re-opens the last chat.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun DiscordInboxPane(
    repo: Repo,
    rooms: List<Room>,
    onSearch: () -> Unit,
    openRoom: (String) -> Unit,
    markRead: (Room) -> Unit,
    markServerRead: (List<Room>) -> Unit,
    dmRow: @Composable (Room) -> Unit,
    /** What the floating dock and the gesture bar cover at the bottom: the lists scroll past it. */
    bottomInset: androidx.compose.ui.unit.Dp = 96.dp,
) {
    val skin = LocalSkin.current
    var selectedServer by DiscordNav.selectedServer
    val dms = remember(rooms) { rooms.filter { it.server.isEmpty() && !it.request } }
    val messageRequests = remember(rooms) { rooms.filter { it.server.isEmpty() && it.request } }
    val serverChannels = remember(rooms) { rooms.filter { it.server.isNotEmpty() && !it.request } }
    val servers = remember(serverChannels) {
        serverChannels
            .groupBy { it.communityId.ifEmpty { "discord:" + it.server } }
            .entries
            .map { (id, list) ->
                val first = list.first()
                DiscordGuildEntry(
                    id = id,
                    name = first.server.ifEmpty { first.community.ifEmpty { "Discord" } },
                    avatar = first.communityAvatar,
                    channels = list,
                    mentions = list.sumOf { it.mentionUnread },
                    // A channel muted here doesn't light its server up (its mentions still count).
                    hasUnread = list.any { channelUnread(it) },
                )
            }
            // As on Discord: the user's own order (their folders), servers not placed yet
            // (just joined) on top, by name.
            .sortedWith(compareBy({ it.channels.maxOf { c -> c.serverPos } }, { it.name.lowercase() }))
    }
    // A server left (or not loaded yet): back to the direct messages, once the servers are in
    // (an empty list while loading must not lose the server picked before opening a chat).
    LaunchedEffect(servers, selectedServer) {
        if (servers.isNotEmpty() && selectedServer.isNotEmpty() && selectedServer != "__requests__" && servers.none { it.id == selectedServer }) {
            selectedServer = ""
        }
    }
    // Unread direct messages also sit in the rail under the DM button, as in Discord.
    val unreadDms = remember(dms) { dms.filter { !it.muted && (it.unread > 0 || it.markedUnread) }.sortedByDescending { it.lastTs }.take(3) }
    val railBg = if (skin.dark) Color(0xFF111215) else Color(0xFFE3E5E8)
    Row(
        Modifier
            .fillMaxSize()
            .background(railBg),
    ) {
        // Left vertical Server Rail: DM icon on top, divider, then each server icon.
        Column(
            Modifier
                .width(68.dp)
                .fillMaxHeight()
                .verticalScroll(rememberScrollState())
                .padding(top = 8.dp, bottom = bottomInset),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            val dmSelected = selectedServer.isEmpty() || selectedServer == "__requests__"
            val dmUnread = dms.filter { !it.muted }.sumOf { it.unread }
            val dmHasUnread = dms.any { !it.muted && (it.unread > 0 || it.markedUnread) }
            DiscordRailIcon(
                selected = dmSelected,
                hasUnread = dmHasUnread,
                badge = dmUnread,
                bg = if (dmSelected) skin.accent else skin.surfaceHigh,
                onClick = { selectedServer = "" },
            ) {
                val logo = networkLogo("discord")
                if (logo != null) Icon(logo, contentDescription = tr("Direct messages"), tint = if (dmSelected) Color.White else skin.text, modifier = Modifier.size(26.dp))
                else Text("DM", color = if (dmSelected) Color.White else skin.text, fontWeight = FontWeight.Bold)
            }
            unreadDms.forEach { r ->
                key("dm-rail:" + r.id) {
                    DiscordRailIcon(
                        selected = false,
                        hasUnread = true,
                        badge = r.unread,
                        bg = skin.surfaceHigh,
                        onClick = { openRoom(r.id) },
                    ) {
                        val shown = r.avatar.isNotEmpty() && MediaImage(repo, r.avatar, 140, Modifier.fillMaxSize())
                        if (!shown) RailInitials(initialsOf(r.name), skin.text)
                    }
                }
            }
            Box(Modifier.width(30.dp).height(1.dp).background(skin.surfaceHigh))
            servers.forEach { g -> key(g.id) {
                var menu by remember { mutableStateOf(false) }
                val sel = selectedServer == g.id
                Box {
                    DiscordRailIcon(
                        selected = sel,
                        hasUnread = g.hasUnread,
                        badge = g.mentions,
                        bg = if (sel) skin.accent else skin.surfaceHigh,
                        onClick = { selectedServer = g.id },
                        onLongClick = { menu = true },
                    ) {
                        val shown = g.avatar.isNotEmpty() && MediaImage(repo, g.avatar, 140, Modifier.fillMaxSize())
                        if (!shown) RailInitials(initialsOf(g.name), if (sel) Color.White else skin.text)
                    }
                    DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                        DropdownMenuItem(
                            text = { Text(tr("Mark all read")) },
                            onClick = { menu = false; markServerRead(g.channels.filter { channelHasSomething(it) }) },
                        )
                    }
                }
            } }
        }
        // Right sheet: all 4 corners rounded consistently (matching the top and bottom).
        val sheetShape = RoundedCornerShape(20.dp)
        Column(
            Modifier
                .weight(1f)
                .fillMaxHeight()
                .padding(end = 6.dp, bottom = 6.dp)
                .clip(sheetShape)
                .background(skin.surface),
        ) {
            AnimatedContent(
                targetState = selectedServer,
                transitionSpec = {
                    (fadeIn(tween(180)) + slideInVertically(tween(180)) { it / 28 }) togetherWith fadeOut(tween(110))
                },
                label = "discordPane",
            ) { pane ->
            if (pane.isEmpty()) {
                Column(Modifier.fillMaxSize()) {
                    Row(
                        Modifier.fillMaxWidth().padding(start = 16.dp, end = 10.dp, top = 12.dp, bottom = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(tr("Direct messages"), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, color = skin.text, modifier = Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
                        // Dedicated Message Requests mailbox icon, just like official Discord.
                        Box(
                            Modifier
                                .clip(RoundedCornerShape(50))
                                .background(skin.surfaceHigh)
                                .clickable { selectedServer = "__requests__" }
                                .padding(horizontal = 10.dp, vertical = 6.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                                Icon(Icons.Outlined.MarkunreadMailbox, contentDescription = tr("Message requests"), tint = if (messageRequests.isNotEmpty()) skin.accent else skin.textDim, modifier = Modifier.size(18.dp))
                                if (messageRequests.isNotEmpty()) {
                                    Box(Modifier.clip(CircleShape).background(Color(0xFFF23F43)).padding(horizontal = 6.dp, vertical = 1.dp)) {
                                        Text("${messageRequests.size}", color = Color.White, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.Bold)
                                    }
                                }
                            }
                        }
                    }
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp).clip(RoundedCornerShape(50))
                            .background(skin.surfaceHigh).clickable(onClick = onSearch).padding(horizontal = 14.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(Icons.Default.Search, contentDescription = null, tint = skin.textDim, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(10.dp))
                        Text(tr("Search %1\$s", "Discord"), color = skin.textDim, style = MaterialTheme.typography.bodyMedium, maxLines = 1)
                    }
                    LazyColumn(Modifier.fillMaxSize()) {
                        if (messageRequests.isNotEmpty()) item(key = "dc-msg-requests-row") {
                            Row(
                                Modifier.fillMaxWidth().clickable { selectedServer = "__requests__" }.padding(horizontal = 14.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Box(Modifier.size(44.dp).clip(CircleShape).background(skin.surfaceHigh), contentAlignment = Alignment.Center) {
                                    Icon(Icons.Outlined.MarkunreadMailbox, contentDescription = null, tint = skin.accent, modifier = Modifier.size(22.dp))
                                }
                                Spacer(Modifier.width(12.dp))
                                Column(Modifier.weight(1f)) {
                                    Text(tr("Message requests"), fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.bodyLarge, color = skin.text)
                                    Text(
                                        messageRequests.take(3).joinToString(", ") { it.name.ifEmpty { tr("Unknown") } },
                                        color = skin.textDim, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis,
                                    )
                                }
                                Box(Modifier.clip(CircleShape).background(Color(0xFFF23F43)).padding(horizontal = 7.dp, vertical = 1.dp)) {
                                    Text("${messageRequests.size}", color = Color.White, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.Bold)
                                }
                            }
                        }
                        if (dms.isEmpty()) item(key = "dc-empty-dms") {
                            Box(Modifier.fillMaxWidth().padding(32.dp), contentAlignment = Alignment.Center) {
                                Text(tr("No chats"), color = skin.textDim)
                            }
                        }
                        items(dms, key = { it.id }) { r ->
                            Box(Modifier.animateItem()) { dmRow(r) }
                        }
                        item(key = "dc-dm-pad") { Spacer(Modifier.height(bottomInset)) }
                    }
                }
            } else if (pane == "__requests__") {
                Column(Modifier.fillMaxSize()) {
                    Row(
                        Modifier.fillMaxWidth().padding(start = 6.dp, end = 12.dp, top = 8.dp, bottom = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        IconButton(onClick = { selectedServer = "" }) {
                            Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = tr("Back"), tint = skin.text)
                        }
                        Icon(Icons.Outlined.MarkunreadMailbox, contentDescription = null, tint = skin.accent, modifier = Modifier.size(20.dp))
                        Spacer(Modifier.width(8.dp))
                        Text(tr("Message requests"), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold, color = skin.text, modifier = Modifier.weight(1f))
                    }
                    Box(Modifier.fillMaxWidth().height(1.dp).background(skin.surfaceHigh))
                    LazyColumn(Modifier.fillMaxSize()) {
                        if (messageRequests.isEmpty()) item(key = "dc-empty-reqs") {
                            Box(Modifier.fillMaxWidth().padding(32.dp), contentAlignment = Alignment.Center) {
                                Text(tr("No message requests"), color = skin.textDim)
                            }
                        }
                        items(messageRequests, key = { it.id }) { r ->
                            Box(Modifier.animateItem()) { dmRow(r) }
                        }
                        item(key = "dc-req-pad") { Spacer(Modifier.height(bottomInset)) }
                    }
                }
            } else {
                val guild = servers.firstOrNull { it.id == pane }
                if (guild != null) {
                    Column(Modifier.fillMaxSize()) {
                        Row(
                            Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp, top = 12.dp, bottom = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                guild.name,
                                style = MaterialTheme.typography.titleMedium,
                                fontWeight = FontWeight.Bold,
                                color = skin.text,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                            IconButton(onClick = { markServerRead(guild.channels.filter { channelHasSomething(it) }) }) {
                                Icon(Icons.Default.DoneAll, contentDescription = tr("Mark all read"), tint = skin.textDim, modifier = Modifier.size(20.dp))
                            }
                        }
                        Box(Modifier.fillMaxWidth().height(1.dp).background(skin.surfaceHigh))
                        LazyColumn(Modifier.fillMaxSize()) {
                            if (guild.channels.isEmpty()) item(key = "dc-no-channels") {
                                Box(Modifier.fillMaxWidth().padding(32.dp), contentAlignment = Alignment.Center) {
                                    Text(tr("No chats"), color = skin.textDim)
                                }
                            }
                            item(key = "dc-channels:" + guild.id) {
                                DiscordChannelList(guild.channels, markRead = markRead) { openRoom(it.id) }
                            }
                            item(key = "dc-ch-pad") { Spacer(Modifier.height(bottomInset)) }
                        }
                    }
                }
            }
            }
        }
    }
}

/** Unread as Discord's lists show it: bold with a dot (not for a channel muted here). */
private fun channelUnread(r: Room): Boolean = r.markedUnread || (!r.muted && (r.hasNew || r.unread > 0))

/** Something to mark read in a channel: only those are sent (a server can have hundreds). */
private fun channelHasSomething(r: Room): Boolean = r.hasNew || r.unread > 0 || r.markedUnread || r.mentionUnread > 0

/** Initials in a rail icon: at a size that stays inside it whatever the phone's font size. */
@Composable
private fun RailInitials(text: String, color: Color) {
    val size = when {
        text.length <= 1 -> 18.dp
        text.length == 2 -> 15.dp
        else -> 12.dp
    }
    Text(text, color = color, fontWeight = FontWeight.Bold, fontSize = size.fixedSp(), lineHeight = (size + 2.dp).fixedSp(), maxLines = 1)
}

/** A server's (or a person's) initials, for a rail icon without a picture. */
private fun initialsOf(name: String): String =
    name.removePrefix("#").split(" ").filter { it.isNotBlank() }.take(2).joinToString("") { it.take(1).uppercase() }.ifEmpty { "?" }

private data class DiscordGuildEntry(
    val id: String,
    val name: String,
    val avatar: String,
    val channels: List<Room>,
    val mentions: Int,
    val hasUnread: Boolean,
)

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun DiscordRailIcon(
    selected: Boolean,
    hasUnread: Boolean,
    badge: Int,
    bg: Color,
    onClick: () -> Unit,
    onLongClick: () -> Unit = {},
    content: @Composable () -> Unit,
) {
    val skin = LocalSkin.current
    val ringColor = if (skin.dark) Color(0xFF111215) else Color(0xFFE3E5E8)
    val pillHeight by androidx.compose.animation.core.animateDpAsState(
        targetValue = when {
            selected -> 34.dp
            hasUnread -> 9.dp
            else -> 0.dp
        },
        animationSpec = androidx.compose.animation.core.spring(dampingRatio = 0.72f, stiffness = 500f),
        label = "dcPill",
    )
    val corner by androidx.compose.animation.core.animateDpAsState(
        targetValue = if (selected) 15.dp else 23.dp,
        animationSpec = androidx.compose.animation.core.spring(dampingRatio = 0.75f, stiffness = 480f),
        label = "dcCorner",
    )
    val bgAnim by androidx.compose.animation.animateColorAsState(
        targetValue = bg,
        animationSpec = androidx.compose.animation.core.tween(180),
        label = "dcBg",
    )
    Box(Modifier.fillMaxWidth().height(48.dp), contentAlignment = Alignment.Center) {
        if (pillHeight > 0.5.dp) Box(
            Modifier.align(Alignment.CenterStart)
                .width(4.dp).height(pillHeight)
                .clip(RoundedCornerShape(topEnd = 4.dp, bottomEnd = 4.dp))
                .background(skin.text),
        )
        Box {
            Box(
                Modifier.size(46.dp).clip(RoundedCornerShape(corner)).background(bgAnim)
                    .combinedClickable(onClick = onClick, onLongClick = onLongClick),
                contentAlignment = Alignment.Center,
            ) { content() }
            if (badge > 0) Box(
                Modifier.align(Alignment.BottomEnd).offset(x = 4.dp, y = 4.dp)
                    .border(3.dp, ringColor, RoundedCornerShape(50))
                    .padding(3.dp)
                    .height(16.dp).widthIn(min = 16.dp)
                    .clip(RoundedCornerShape(50)).background(Color(0xFFF23F43)).padding(horizontal = 4.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    if (badge > 99) "99+" else "$badge", color = Color.White, fontSize = 11.dp.fixedSp(), lineHeight = 12.dp.fixedSp(),
                    fontWeight = FontWeight.Bold, maxLines = 1,
                )
            }
        }
    }
}

/**
 * A Discord server's channels, as its own app lists them: by category (folded with a tap),
 * unread channels in bold with a small dot on the left, read ones dimmed, mentions in a red
 * badge.
 */
@Composable
fun DiscordChannelList(channels: List<Room>, markRead: (Room) -> Unit, open: (Room) -> Unit) {
    val skin = LocalSkin.current
    var folded by DiscordFolded.categories
    val byCategory = channels.groupBy { it.category }.toList()
        .sortedWith(compareBy({ it.second.first().categoryPos }, { it.first }))
    // Folded per server: the same category name in another server stays as it is.
    val server = channels.firstOrNull()?.let { it.communityId.ifEmpty { it.server } }.orEmpty()
    Column(Modifier.fillMaxWidth().padding(start = 8.dp, end = 10.dp, bottom = 6.dp).animateContentSize()) {
        byCategory.forEach { (category, list) ->
            val foldKey = "$server|$category"
            val closed = foldKey in folded
            if (category.isNotEmpty()) Row(
                Modifier.fillMaxWidth().clickable { folded = if (closed) folded - foldKey else folded + foldKey }
                    .padding(start = 6.dp, top = 12.dp, bottom = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                val chevronRot by animateFloatAsState(
                    targetValue = if (closed) -90f else 0f,
                    animationSpec = tween(180),
                    label = "catChevron",
                )
                Text(
                    category.uppercase(), color = skin.textDim, style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                )
                Icon(
                    Icons.Default.KeyboardArrowDown,
                    contentDescription = null, tint = skin.textDim,
                    modifier = Modifier.size(18.dp).graphicsLayer { rotationZ = chevronRot },
                )
            }
            // A folded category still shows its channels with something to read, as Discord does.
            // Threads right after their channel (they share its place), as Discord lists them.
            list.sortedWith(compareBy({ it.channelPos }, { if (it.channelType in 10..12) 1 else 0 }, { it.channel }))
                .filter { !closed || channelUnread(it) || it.mentionUnread > 0 }
                .forEach { r -> ChannelRow(r, markRead = { markRead(r) }) { open(r) } }
        }
    }
}

/** Categories folded in the servers' lists (kept back from a chat). */
private object DiscordFolded {
    val categories = mutableStateOf(setOf<String>())
}

@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
private fun ChannelRow(room: Room, markRead: () -> Unit, open: () -> Unit) {
    val skin = LocalSkin.current
    val unread = channelUnread(room)
    // Muted: dimmer still, as in Discord (its mentions still show).
    val color = if (unread) skin.text else if (room.muted) skin.textDim.copy(alpha = 0.55f) else skin.textDim
    var menu by remember { mutableStateOf(false) }
    androidx.compose.material3.DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
        androidx.compose.material3.DropdownMenuItem(text = { Text(app.omnichat.tr("Mark as read")) }, onClick = { menu = false; markRead() })
    }
    Row(
        Modifier.fillMaxWidth().heightIn(min = 40.dp).clip(RoundedCornerShape(8.dp)).combinedClickable(onClick = open, onLongClick = { menu = true })
            .padding(vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        // The unread dot sits at the sheet's edge, as in Discord.
        Box(Modifier.width(8.dp).offset(x = (-8).dp)) {
            if (unread) Box(Modifier.size(width = 4.dp, height = 8.dp).clip(RoundedCornerShape(topEnd = 4.dp, bottomEnd = 4.dp)).background(skin.text))
        }
        // A thread is set in under its channel.
        Spacer(Modifier.width(if (room.channelType in 10..12) 20.dp else 6.dp))
        when (room.channelType) {
            5 -> Icon(Icons.Outlined.Campaign, contentDescription = null, tint = color, modifier = Modifier.size(20.dp))
            10, 11, 12 -> Icon(Icons.Outlined.Forum, contentDescription = null, tint = color, modifier = Modifier.size(20.dp))
            else -> Text("#", color = color, style = MaterialTheme.typography.titleMedium, textAlign = androidx.compose.ui.text.style.TextAlign.Center, maxLines = 1, modifier = Modifier.widthIn(min = 20.dp))
        }
        Spacer(Modifier.width(8.dp))
        Text(
            room.channel.ifEmpty { room.name.substringBefore(" · ").removePrefix("#") }, color = color,
            fontWeight = if (unread) FontWeight.SemiBold else FontWeight.Normal, style = MaterialTheme.typography.bodyLarge,
            maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
        )
        if (room.mentionUnread > 0) Box(
            Modifier.padding(end = 4.dp).clip(CircleShape).background(Color(0xFFF23F43)).padding(horizontal = 7.dp, vertical = 1.dp),
        ) {
            Text("${room.mentionUnread}", color = Color.White, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.Bold)
        }
    }
}
