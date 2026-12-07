package app.omnichat.ui

import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.CallEnd
import androidx.compose.material.icons.filled.FiberManualRecord
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MicOff
import androidx.compose.material.icons.filled.Videocam
import androidx.compose.material.icons.filled.VideocamOff
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.omnichat.tr
import app.omnichat.Networks

/** The call screen's colours for each network, after its own app. */
private data class CallLook(val background: Brush, val accent: Color, val encrypted: Boolean)

private fun callLook(network: String): CallLook = when (network) {
    "whatsapp" -> CallLook(Brush.verticalGradient(listOf(Color(0xFF1F2C34), Color(0xFF0B141A))), Color(0xFF21C063), true)
    "instagram" -> CallLook(Brush.verticalGradient(listOf(Color(0xFF3A1C71), Color(0xFF0A0A0A), Color.Black)), Color(0xFF5C5CFF), false)
    "signal" -> CallLook(Brush.verticalGradient(listOf(Color(0xFF2C3E66), Color(0xFF121212))), Color(0xFF2C6BED), true)
    "telegram" -> CallLook(Brush.verticalGradient(listOf(Color(0xFF3B78C9), Color(0xFF6B4FBB))), Color(0xFF3390EC), true)
    else -> CallLook(Brush.verticalGradient(listOf(Color(0xFF2A2350), Color(0xFF0E0E13))), Color(0xFF8B7CFF), false)
}

/**
 * A call, as the networks' apps show one: the person's photo and name in the middle, the
 * state under it, and round buttons at the bottom (answer / decline while it rings; speaker,
 * camera, microphone and hang up during the call).
 */
@Composable
fun CallLayout(
    network: String, name: String, status: String, note: String?,
    incoming: Boolean, video: Boolean, overVideo: Boolean,
    muted: Boolean, speaker: Boolean,
    onMute: () -> Unit, onSpeaker: () -> Unit, onAnswer: () -> Unit, onDecline: () -> Unit,
    ended: Boolean = false,
    camera: Boolean = video, onCamera: (() -> Unit)? = null,
    request: String? = null, onRequestAccept: () -> Unit = {}, onRequestDismiss: () -> Unit = {},
    recording: Boolean = false, onRecord: (() -> Unit)? = null,
) {
    val look = callLook(network)
    // Over video: dark fades at the top and bottom keep the name and buttons readable.
    if (overVideo) Box(Modifier.fillMaxSize()) {
        Box(Modifier.fillMaxWidth().height(180.dp).background(androidx.compose.ui.graphics.Brush.verticalGradient(listOf(Color.Black.copy(alpha = 0.55f), Color.Transparent))))
        Box(Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(200.dp).background(androidx.compose.ui.graphics.Brush.verticalGradient(listOf(Color.Transparent, Color.Black.copy(alpha = 0.6f)))))
    }
    Box(
        Modifier.fillMaxSize().then(if (overVideo) Modifier else Modifier.background(look.background))
            .statusBarsPadding().navigationBarsPadding(),
    ) {
        Column(
            Modifier.fillMaxWidth().padding(top = 28.dp, start = 24.dp, end = 24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (look.encrypted) Icon(Icons.Filled.Lock, null, tint = Color.White.copy(alpha = 0.7f), modifier = Modifier.size(13.dp))
                Text(
                    (if (look.encrypted) " " + tr("End-to-end encrypted") else Networks.name(network)),
                    color = Color.White.copy(alpha = 0.7f), style = MaterialTheme.typography.labelLarge,
                )
            }
            if (!overVideo) {
                Spacer(Modifier.height(44.dp))
                Box(contentAlignment = Alignment.Center) {
                    if (incoming && !ended) {
                        // Rings spreading from the photo while it rings, as the apps do.
                        val t = rememberInfiniteTransition(label = "ring")
                        val s by t.animateFloat(1f, 1.35f, infiniteRepeatable(tween(1400), RepeatMode.Restart), label = "s")
                        val a by t.animateFloat(0.35f, 0f, infiniteRepeatable(tween(1400), RepeatMode.Restart), label = "a")
                        Box(Modifier.size(132.dp).scale(s).clip(CircleShape).background(Color.White.copy(alpha = a)))
                    }
                    Box(
                        Modifier.size(132.dp).clip(CircleShape).background(avatarColor(name)),
                        contentAlignment = Alignment.Center,
                    ) { Text(name.take(1).uppercase(), color = Color.White, fontSize = 54.sp, fontWeight = FontWeight.SemiBold) }
                }
            }
            Spacer(Modifier.height(if (overVideo) 6.dp else 24.dp))
            Text(name, color = Color.White, fontSize = if (overVideo) 20.sp else 28.sp, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center, maxLines = 2)
            Text(status, color = Color.White.copy(alpha = 0.75f), fontSize = 16.sp, modifier = Modifier.padding(top = 6.dp))
            note?.let { Text(it, color = Color.White.copy(alpha = 0.6f), fontSize = 13.sp, textAlign = TextAlign.Center, modifier = Modifier.padding(top = 8.dp)) }
        }
        // The peer asks to switch the call to video: our camera on answers it, as in WhatsApp.
        if (request != null && !ended && !incoming) Column(
            Modifier.align(Alignment.BottomCenter).fillMaxWidth().padding(bottom = 132.dp, start = 20.dp, end = 20.dp)
                .clip(RoundedCornerShape(20.dp)).background(Color.Black.copy(alpha = 0.7f)).padding(16.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Text(request, color = Color.White, fontSize = 15.sp, textAlign = TextAlign.Center)
            Row(Modifier.fillMaxWidth().padding(top = 12.dp), horizontalArrangement = Arrangement.SpaceEvenly) {
                Text(
                    tr("Not now"), color = Color.White.copy(alpha = 0.8f), fontSize = 15.sp,
                    modifier = Modifier.clip(RoundedCornerShape(16.dp)).clickable(onClick = onRequestDismiss).padding(horizontal = 16.dp, vertical = 8.dp),
                )
                Text(
                    tr("Turn on camera"), color = look.accent, fontSize = 15.sp, fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.clip(RoundedCornerShape(16.dp)).clickable(onClick = onRequestAccept).padding(horizontal = 16.dp, vertical = 8.dp),
                )
            }
        }
        Box(Modifier.align(Alignment.BottomCenter).fillMaxWidth().padding(bottom = 36.dp, start = 20.dp, end = 20.dp)) {
            when {
                ended -> {}
                incoming -> Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceAround) {
                    RoundAction(Icons.Filled.CallEnd, tr("Decline"), Color(0xFFF15C6D), big = true, onClick = onDecline)
                    val t = rememberInfiniteTransition(label = "answer")
                    val bounce by t.animateFloat(1f, 1.08f, infiniteRepeatable(tween(600), RepeatMode.Reverse), label = "b")
                    Box(Modifier.scale(bounce)) {
                        RoundAction(if (video) Icons.Filled.Videocam else Icons.Filled.Call, tr("Accept"), look.accent, big = true, onClick = onAnswer)
                    }
                }
                else -> Row(
                    // In-call controls on one rounded bar, WhatsApp-style.
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(32.dp)).background(Color.White.copy(alpha = 0.1f)).padding(vertical = 14.dp),
                    horizontalArrangement = Arrangement.SpaceEvenly,
                ) {
                    RoundAction(Icons.AutoMirrored.Filled.VolumeUp, tr("Speaker"), if (speaker) Color.White else Color.White.copy(alpha = 0.15f), tint = if (speaker) Color.Black else Color.White, onClick = onSpeaker)
                    RoundAction(
                        if (camera) Icons.Filled.Videocam else Icons.Filled.VideocamOff, if (camera) tr("Turn off camera") else tr("Turn on camera"),
                        if (camera) Color.White else Color.White.copy(alpha = 0.15f), tint = if (camera) Color.Black else Color.White,
                        enabled = onCamera != null,
                    ) { onCamera?.invoke() }
                    RoundAction(if (muted) Icons.Filled.MicOff else Icons.Filled.Mic, if (muted) tr("Unmute") else tr("Mute"), if (muted) Color.White else Color.White.copy(alpha = 0.15f), tint = if (muted) Color.Black else Color.White, onClick = onMute)
                    if (onRecord != null) RoundAction(
                        Icons.Filled.FiberManualRecord, if (recording) tr("Stop recording") else tr("Record"),
                        if (recording) Color.White else Color.White.copy(alpha = 0.15f), tint = if (recording) Color(0xFFE53935) else Color.White,
                        onClick = onRecord,
                    )
                    RoundAction(Icons.Filled.CallEnd, tr("Hang up"), Color(0xFFF15C6D), onClick = onDecline)
                }
            }
        }
    }
}

@Composable
private fun RoundAction(
    icon: ImageVector, label: String, color: Color, big: Boolean = false, tint: Color = Color.White,
    enabled: Boolean = true, onClick: () -> Unit,
) {
    Column(horizontalAlignment = Alignment.CenterHorizontally) {
        Box(
            Modifier.size(if (big) 72.dp else 56.dp).clip(CircleShape).background(if (enabled) color else color.copy(alpha = 0.06f))
                .clickable(enabled = enabled, onClick = onClick),
            contentAlignment = Alignment.Center,
        ) { Icon(icon, contentDescription = label, tint = if (enabled) tint else tint.copy(alpha = 0.35f), modifier = Modifier.size(if (big) 32.dp else 26.dp)) }
        if (big) Text(label, color = Color.White, fontSize = 14.sp, modifier = Modifier.padding(top = 8.dp))
        else Spacer(Modifier.width(0.dp))
    }
}
