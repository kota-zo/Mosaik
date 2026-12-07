package app.omnichat.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Groups
import androidx.compose.material3.Button
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import app.omnichat.Audience
import app.omnichat.Repo
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** The user's own Instagram audience: how it changes, and who doesn't follow back. */
@Composable
fun AudienceScreen(repo: Repo, back: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    val d by Audience.data.collectAsState()
    val progress by Audience.progress.collectAsState()
    val total by Audience.total.collectAsState()
    val failed by Audience.error.collectAsState()
    var problem by remember { mutableStateOf<String?>(null) }
    var tab by rememberSaveable { mutableStateOf("new") }
    var profile by remember { mutableStateOf<Audience.Person?>(null) }
    var erasing by remember { mutableStateOf(false) }
    val live by Audience.live.collectAsState()
    val selection = remember { IgSelection() }
    // The lists last read at once, read again in the background when old.
    LaunchedEffect(Unit) { delay(320); runCatching { Audience.ensure(context, repo) }.onFailure { problem = it.shown } }
    val ready = System.currentTimeMillis() - d.at > Audience.QUICK_EVERY_MS
    val date = remember { java.text.DateFormat.getDateTimeInstance(java.text.DateFormat.MEDIUM, java.text.DateFormat.SHORT) }
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        IosNavHeader(title = tr("My audience"), backLabel = tr("Work"), onBack = back)
        val rows: List<Pair<Audience.Person, String>> = remember(d, tab) {
            when (tab) {
                "new" -> d.events.filter { it.gained }.map { it.who to date.format(java.util.Date(it.at)) }
                "gone" -> d.events.filter { !it.gained }.map { it.who to date.format(java.util.Date(it.at)) }
                "notback" -> emptyList()
                else -> d.fans.sortedBy { it.username }.map { it to it.name }
            }
        }
        val notBack = remember(d) { d.notBack.sortedBy { it.username } }
        val gained = remember(d) { d.events.count { it.gained } }
        LazyColumn(Modifier.fillMaxSize().padding(horizontal = 16.dp), contentPadding = WindowInsets.navigationBars.asPaddingValues()) {
            item {
                Column(Modifier.padding(top = 8.dp).fillMaxWidth().clip(RoundedCornerShape(20.dp)).background(AppleColors.card(skin.dark)).padding(16.dp)) {
                    Text(if (d.username.isEmpty()) "Instagram" else "@" + d.username, color = skin.text, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
                    // The counts as the profile gives them now, before the lists are read.
                    if (d.at == 0L) live?.let { (a, b) ->
                        Row(Modifier.padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(28.dp)) {
                            listOf(a to tr("followers"), b to tr("following")).forEach { (n, l) ->
                                Column { Text("$n", color = skin.text, style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold); Text(l, color = skin.textDim, style = MaterialTheme.typography.bodySmall) }
                            }
                        }
                    }
                    if (d.at > 0) {
                        Row(Modifier.padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(28.dp)) {
                            listOf((live?.first ?: d.followers.size.toLong()) to tr("followers"), (live?.second ?: d.following.size.toLong()) to tr("following"), d.notBack.size.toLong() to tr("don't follow back")).forEach { (n, l) ->
                                Column { Text("$n", color = skin.text, style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold); Text(l, color = skin.textDim, style = MaterialTheme.typography.bodySmall) }
                            }
                        }
                        if (d.counts.size > 1) {
                            val line = d.counts.map { it.followers }
                            val low = line.min()
                            val span = (line.max() - low).coerceAtLeast(1)
                            val color = skin.accent
                            Text(tr("Followers at each check: %1\$s to %2\$s", low, line.max()), color = skin.textDim, style = MaterialTheme.typography.labelSmall, modifier = Modifier.padding(top = 14.dp))
                            Canvas(Modifier.padding(top = 6.dp).fillMaxWidth().height(70.dp)) {
                                val t0 = d.counts.first().at
                                val dt = (d.counts.last().at - t0).coerceAtLeast(1).toFloat()
                                val path = Path()
                                d.counts.forEachIndexed { i, c ->
                                    val p = Offset((c.at - t0) / dt * size.width, size.height * 0.95f - (c.followers - low).toFloat() / span * size.height * 0.9f)
                                    if (i == 0) path.moveTo(p.x, p.y) else path.lineTo(p.x, p.y)
                                }
                                drawPath(path, color, style = Stroke(2.dp.toPx(), cap = StrokeCap.Round))
                            }
                        }
                        Text(tr("Last check: %1\$s", date.format(java.util.Date(d.at))), color = skin.textDim, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(top = 10.dp))
                    } else Text(tr("The first check keeps the list of your followers on this phone. The next ones show who came and who left."), color = skin.textDim, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(top = 6.dp))
                    (problem ?: failed.ifEmpty { null })?.let { Text(it, color = AppleColors.iosRed(skin.dark), style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(top = 8.dp)) }
                    Button(
                        onClick = { if (progress != null) Audience.stop() else Audience.check(context, repo, full = System.currentTimeMillis() - d.fullAt > Audience.EVERY_MS) },
                        enabled = progress != null || (ready && problem == null),
                        colors = ButtonDefaults.buttonColors(containerColor = skin.accent, contentColor = skin.onAccent), modifier = Modifier.padding(top = 12.dp).fillMaxWidth().height(48.dp),
                    ) {
                        Text(
                            progress?.let { if (total > 0) tr("%1\$s of %2\$s read · Stop", it.coerceAtMost(total), total) else tr("%1\$s people read · Stop", it) }
                                ?: if (ready) tr("Check now") else tr("Next check in %1\$s min", ((Audience.QUICK_EVERY_MS - (System.currentTimeMillis() - d.at)) / 60_000L).coerceAtLeast(0) + 1),
                            fontWeight = FontWeight.SemiBold,
                        )
                    }
                    // A full read shows how far it got.
                    progress?.let { p -> if (total > 0) LinearProgressIndicator(progress = { (p.toFloat() / total).coerceIn(0f, 1f) }, color = skin.accent, modifier = Modifier.padding(top = 8.dp).fillMaxWidth()) }
                }
            }
            if (d.at > 0) item {
                Row(Modifier.horizontalScroll(rememberScrollState()).padding(vertical = 12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Choice(tr("New") + " $gained", tab == "new") { tab = "new" }
                    Choice(tr("Gone") + " ${d.events.size - gained}", tab == "gone") { tab = "gone" }
                    Choice(tr("Don't follow back") + " ${d.notBack.size}", tab == "notback") { tab = "notback"; selection.clear() }
                    Choice(tr("You don't follow back") + " ${d.fans.size}", tab == "fans") { tab = "fans" }
                }
            }
            if (d.at > 0 && tab == "notback") {
                item { IgNotBackBar(repo, notBack, selection, Modifier.fillMaxWidth().padding(vertical = 4.dp)) }
                items(notBack, key = { it.id }) { p ->
                    IgNotBackRow(repo, p, selection, Modifier.padding(top = 6.dp).fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(AppleColors.card(skin.dark)).padding(10.dp)) { profile = p }
                }
            }
            // The first read under way: the grey outline of the people to come.
            if (d.at == 0L && progress != null) item { SkeletonRows(rows = 6, avatar = 38.dp) }
            if (d.at > 0 && rows.isEmpty() && (tab != "notback" || notBack.isEmpty())) item { EmptyState(icon = Icons.Default.Groups, text = tr("Nothing here")) }
            items(rows) { (p, sub) ->
                Row(Modifier.padding(top = 6.dp).fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(AppleColors.card(skin.dark)).clickable { profile = p }.padding(12.dp), verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
                    Avatar(repo, p.username, p.pic, "", 38.dp)
                    Column(Modifier.weight(1f).padding(start = 12.dp)) {
                        Text(p.username, color = skin.text, fontWeight = FontWeight.SemiBold)
                        if (sub.isNotEmpty()) Text(sub, color = skin.textDim, style = MaterialTheme.typography.bodySmall)
                    }
                    // They follow the user: following them back, from here.
                    if (tab == "fans") IgFollowButton(repo, p.id, p.username, app.omnichat.IgFollowState(following = false, requested = false), followsYou = true)
                }
            }
            item {
                Text(
                    tr("Only your own account, kept on this phone. Opening it checks what changed; the whole lists are read again only when needed. Someone may be in \"Gone\" because they closed their account or blocked you."),
                    color = skin.textDim, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(14.dp),
                )
                if (d.at > 0) TextButton(onClick = { erasing = true }) { Text(tr("Erase this data"), color = AppleColors.iosRed(skin.dark)) }
                Spacer(Modifier.height(20.dp))
            }
        }
    }
    profile?.let { InstagramProfileDialog(repo, it.id, it.username) { profile = null } }
    if (erasing) ConfirmSheet(
        title = tr("Erase this data"),
        message = tr("The lists and their history go from this phone. Nothing changes on Instagram."),
        confirm = tr("Erase"),
        onConfirm = { scope.launch { runCatching { Audience.erase(context, repo) } } },
        onDismiss = { erasing = false },
    )
}
