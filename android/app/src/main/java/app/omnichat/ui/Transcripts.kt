package app.omnichat.ui

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.FileDownload
import androidx.compose.material.icons.outlined.Notes
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import app.omnichat.Message
import app.omnichat.Repo
import app.omnichat.Transcriber
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.launch

/** A voice message's transcript: its text once made, the run in progress, why it failed. */
class Transcript internal constructor(val msgId: String) {
    var text by mutableStateOf<String?>(null)
    var failed by mutableStateOf<String?>(null)
    var choosing by mutableStateOf(false)
    internal var start: () -> Unit = {}
    /** Asks for the transcript: the plan first, then a model if none is chosen yet. */
    fun request(context: android.content.Context) =
        Upsell.gate(Upsell.Perk.TRANSCRIBE) { if (Transcriber.chosen(context) == null) choosing = true else start() }
}

/** The transcripts of the voice messages on screen: the message menu's "Transcribe" finds them here. */
object LiveTranscripts {
    internal val byMsg = java.util.concurrent.ConcurrentHashMap<String, Transcript>()
    fun of(msgId: String): Transcript? = byMsg[msgId]
}

@Composable
fun rememberTranscript(repo: Repo, msg: Message): Transcript {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val t = remember(msg.id) { Transcript(msg.id).apply { text = Transcriber.known(context, msg.id) } }
    t.start = {
        t.failed = null
        scope.launch {
            val audio = repo.mediaPath(msg.mediaUrl)
            if (audio == null) { t.failed = tr("Can't play this audio"); return@launch }
            runCatching { Transcriber.transcribe(context, msg.id, audio) }
                .onSuccess { t.text = it; if (it.isEmpty()) t.failed = tr("No words heard.") }
                .onFailure { if (it is kotlinx.coroutines.CancellationException) throw it; t.failed = it.shown }
        }
    }
    DisposableEffect(t) {
        LiveTranscripts.byMsg[msg.id] = t
        onDispose { LiveTranscripts.byMsg.remove(msg.id, t) }
    }
    if (t.choosing) TranscriptModelsSheet(ready = { t.choosing = false; t.start() }) { t.choosing = false }
    return t
}

/** In a voice message's row, as Telegram does: a small button that turns it into text. */
@Composable
fun TranscribeButton(t: Transcript, ink: Color) {
    val context = LocalContext.current
    val running = Transcriber.progress.collectAsState().value[t.msgId]
    if (!t.text.isNullOrEmpty()) return
    Box(
        Modifier.padding(start = 6.dp).size(30.dp).clip(RoundedCornerShape(8.dp)).background(ink.copy(alpha = 0.12f))
            .clickable(enabled = running == null) { t.request(context) },
        contentAlignment = Alignment.Center,
    ) {
        if (running != null) CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 1.5.dp, color = ink.copy(alpha = 0.85f))
        else Icon(Icons.Outlined.Notes, tr("Transcribe"), tint = ink.copy(alpha = 0.85f), modifier = Modifier.size(17.dp))
    }
}

/** Under a voice message: its text, the progress, or why it failed; nothing before it is asked for. */
@Composable
fun TranscriptText(t: Transcript, ink: Color, width: androidx.compose.ui.unit.Dp) {
    val running = Transcriber.progress.collectAsState().value[t.msgId]
    Column(Modifier.width(width).animateContentSize()) {
        val text = t.text
        when {
            !text.isNullOrEmpty() -> SelectionContainer { Text(text, style = MaterialTheme.typography.bodyMedium, color = ink, modifier = Modifier.padding(start = 4.dp, end = 4.dp, top = 4.dp, bottom = 2.dp)) }
            running != null && running > 0 -> Text(tr("Transcribing…") + " $running %", style = MaterialTheme.typography.labelSmall, color = ink.copy(alpha = 0.75f), modifier = Modifier.padding(start = 4.dp, top = 2.dp))
        }
        t.failed?.let { Text(it, style = MaterialTheme.typography.labelSmall, color = ink.copy(alpha = 0.75f), modifier = Modifier.padding(start = 4.dp, top = 2.dp)) }
    }
}

/** The models: which to use, their weight, and what suits this phone. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TranscriptModelsSheet(ready: () -> Unit = {}, close: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val version by Transcriber.version.collectAsState()
    val downloading by Transcriber.downloading.collectAsState()
    val error by Transcriber.error.collectAsState()
    val chosen = remember(version) { Transcriber.chosen(context) }
    val best = remember { Transcriber.recommended(context) }
    val ram = remember { Transcriber.ramGb(context) }
    var supported by remember { mutableStateOf<Boolean?>(null) }
    LaunchedEffect(Unit) { supported = Transcriber.supported() }
    val hadOne = remember { chosen != null }
    // Opened from a voice message: once the first model is there, its text follows.
    LaunchedEffect(chosen) { if (!hadOne && chosen != null) ready() }
    ModalBottomSheet(
        onDismissRequest = close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = AppleColors.groupedBg(skin.dark),
    ) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).navigationBarsPadding()) {
            Text(tr("Voice message transcription"), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, color = skin.text)
            Text(
                tr("Everything happens on this phone: no sound and no text leaves it. Only the model is downloaded, once, from Hugging Face."),
                style = MaterialTheme.typography.bodyMedium, color = skin.textDim, modifier = Modifier.padding(top = 6.dp, bottom = 14.dp),
            )
            if (supported == false) Text(
                tr("This phone's processor is too old to run the models."), color = AppleColors.iosRed(skin.dark), style = MaterialTheme.typography.bodyMedium,
                modifier = Modifier.padding(bottom = 12.dp),
            ) else IosGroupedCard {
                Transcriber.Model.entries.forEachIndexed { i, m ->
                    if (i > 0) IosInsetDivider(startIndent = 16.dp)
                    val here = remember(version) { Transcriber.has(context, m) }
                    val loading = downloading?.takeIf { it.first == m }
                    Column(
                        Modifier.fillMaxWidth().clickable(enabled = downloading == null) {
                            if (here) Transcriber.choose(context, m) else Transcriber.download(context, m)
                        }.padding(start = 16.dp, end = 6.dp, top = 10.dp, bottom = 10.dp),
                    ) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Column(Modifier.weight(1f)) {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Text(tr(m.label), style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold, color = skin.text)
                                    if (m == best) Text(
                                        tr("Recommended"), style = MaterialTheme.typography.labelSmall, color = skin.onAccent,
                                        modifier = Modifier.padding(start = 8.dp).clip(RoundedCornerShape(50)).background(skin.accent).padding(horizontal = 7.dp, vertical = 1.dp),
                                    )
                                }
                                Text(tr(m.text), style = MaterialTheme.typography.bodySmall, color = skin.textDim)
                                Text(
                                    tr("%1\$s MB", m.megabytes) + if (m.ram > ram) " · " + tr("heavy for this phone (%1\$s GB of memory)", kotlin.math.ceil(ram).toInt()) else "",
                                    style = MaterialTheme.typography.labelSmall, color = if (m.ram > ram) AppleColors.iosOrange(skin.dark) else skin.textDim,
                                )
                            }
                            when {
                                loading != null -> IconButton(onClick = { Transcriber.cancelDownload() }) { Icon(Icons.Outlined.Close, tr("Cancel"), tint = skin.textDim) }
                                here -> {
                                    if (chosen == m) Icon(Icons.Default.Check, tr("Chosen"), tint = skin.accent, modifier = Modifier.size(22.dp))
                                    IconButton(onClick = { Transcriber.remove(context, m) }) { Icon(Icons.Outlined.DeleteOutline, tr("Remove"), tint = skin.textDim, modifier = Modifier.size(20.dp)) }
                                }
                                else -> Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) { Icon(Icons.Outlined.FileDownload, tr("Download"), tint = skin.accent) }
                            }
                        }
                        if (loading != null) LinearProgressIndicator(
                            progress = { loading.second }, color = skin.accent, trackColor = skin.surfaceHigh,
                            modifier = Modifier.padding(top = 8.dp, end = 10.dp).fillMaxWidth().height(4.dp).clip(RoundedCornerShape(2.dp)),
                        )
                    }
                }
            }
            error?.let { Text(it, color = AppleColors.iosRed(skin.dark), style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(top = 8.dp)) }
            // The language: found by itself, or always the same (better with short messages).
            val mine = remember { java.util.Locale.getDefault().language }
            var lang by remember { mutableStateOf(Transcriber.language(context)) }
            IosSectionHeader(tr("Language"))
            IosGroupedCard {
                listOf("" to tr("Found automatically"), mine to java.util.Locale.getDefault().getDisplayLanguage(java.util.Locale.getDefault()).replaceFirstChar { it.uppercase() }, "en" to java.util.Locale.ENGLISH.getDisplayLanguage(java.util.Locale.getDefault()).replaceFirstChar { it.uppercase() })
                    .distinctBy { it.first }.forEachIndexed { i, (code, label) ->
                        if (i > 0) IosInsetDivider(startIndent = 16.dp)
                        IosSettingsRow(
                            title = label, showChevron = false,
                            trailing = { if (lang == code) Icon(Icons.Default.Check, null, tint = skin.accent) },
                            onClick = { lang = code; Transcriber.setLanguage(context, code) },
                        )
                    }
            }
            Spacer(Modifier.height(24.dp))
        }
    }
}
