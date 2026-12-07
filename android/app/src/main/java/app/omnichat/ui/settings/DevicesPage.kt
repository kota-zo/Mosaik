package app.omnichat.ui.settings

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.ImageFormat
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.media.ImageReader
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import android.view.Surface
import android.view.TextureView
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import app.omnichat.OmniApp
import app.omnichat.tr
import app.omnichat.ui.AppleColors
import app.omnichat.ui.ConfirmSheet
import app.omnichat.ui.IosInsetDivider
import app.omnichat.ui.IosSettingsRow
import app.omnichat.ui.LocalSkin
import app.omnichat.ui.MosaikSheet
import app.omnichat.ui.SheetButton
import app.omnichat.ui.SheetCard
import app.omnichat.ui.SheetText
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

/** A computer paired with this phone (engine link/). */
private data class LinkedDevice(val id: String, val name: String, val online: Boolean, val via: String, val lastMs: Long)

/** The engine's link calls (the Rust engine only). */
private suspend fun <T> link(f: (app.omnichat.rs.Engine) -> T): T = withContext(Dispatchers.IO) {
    val e = (OmniApp.instance.core() as? app.omnichat.engine.RustEngine)?.engine ?: error(tr("Not available with this engine"))
    f(e)
}

private suspend fun loadDevices(): List<LinkedDevice> = runCatching {
    val a = JSONArray(link { it.linkDevices() })
    (0 until a.length()).map { i ->
        val o = a.getJSONObject(i)
        LinkedDevice(o.optString("id"), o.optString("name"), o.optBoolean("online"), o.optString("via"), o.optLong("last_ms"))
    }
}.getOrDefault(emptyList())

/**
 * Connected devices: the computers that get this phone's accounts. "Connect a computer" scans
 * the code the computer shows; both screens then show the same 6 digits, and one tap here
 * confirms. Nothing is shared before it; a no, a timeout or a no on the computer ends it.
 */
@Composable
internal fun DevicesPage(nav: SettingsNav) {
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    var devices by remember { mutableStateOf<List<LinkedDevice>?>(null) }
    var scanning by remember { mutableStateOf(false) }
    // The scanner shows at the top of the page: the page goes up to it when it opens.
    val listState = androidx.compose.foundation.lazy.rememberLazyListState()
    androidx.compose.runtime.LaunchedEffect(scanning) { if (scanning) listState.animateScrollToItem(0) }
    var busy by remember { mutableStateOf(false) }
    var check by remember { mutableStateOf<Pair<String, String>?>(null) }
    var error by remember { mutableStateOf("") }
    var removing by remember { mutableStateOf<LinkedDevice?>(null) }

    LaunchedEffect(Unit) {
        devices = loadDevices()
        OmniApp.instance.changes.filter { it.kind == "link" }.collect { c ->
            devices = loadDevices()
            // The pairing waiting for the yes ended elsewhere (the computer said no, it expired).
            val d = runCatching { JSONObject(c.data) }.getOrNull()
            if (check != null && d?.optString("state") == "rejected") {
                check = null
                error = tr(pairingEnded(d.optString("why")))
            }
        }
    }

    fun scanned(text: String) {
        scanning = false
        busy = true
        error = ""
        scope.launch {
            runCatching { JSONObject(link { it.linkPairScan(text) }) }
                .onSuccess { check = it.optString("code") to it.optString("name") }
                .onFailure { error = tr(it.message ?: "The computer did not answer") }
            busy = false
        }
    }

    fun confirm(ok: Boolean) {
        check = null
        busy = ok
        scope.launch {
            runCatching { link { it.linkPairConfirm(ok) } }.onFailure { if (ok) error = tr(it.message ?: "The computer did not answer") }
            devices = loadDevices()
            busy = false
        }
    }

    SettingsPageFrame(pageTitle(SettingsPages.DEVICES), nav.back, listState = listState) {
        if (scanning) {
            item {
                Column(Modifier.fillMaxWidth().padding(top = 8.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    QrScanner(onCode = ::scanned, onError = { error = it; scanning = false })
                    Spacer(Modifier.height(10.dp))
                    TextButton(onClick = { scanning = false }) { Text(tr("Cancel")) }
                }
            }
        }
        settingsGroup(
            header = tr("Computers"),
            key = "devices",
            footer = tr("A computer connected here gets your accounts and keeps working with them while this phone does too. WhatsApp, Signal and SMS go through this phone: keep it on and online."),
        ) {
            devices.orEmpty().forEach { d ->
                IosSettingsRow(
                    title = d.name.ifBlank { tr("Computer") },
                    subtitle = when {
                        d.online && d.via == "lan" -> tr("Connected on this network")
                        d.online -> tr("Connected through the relay")
                        else -> tr("Not connected")
                    },
                    icon = Icons.Default.Computer,
                    iconColor = if (d.online) AppleColors.iosGreen(skin.dark) else Color(0xFF8E8E93),
                    showChevron = false,
                    trailing = { TextButton(onClick = { removing = d }) { Text(tr("Remove"), color = AppleColors.iosRed(skin.dark)) } },
                )
                IosInsetDivider(startIndent = 56.dp)
            }
            val spinner: (@Composable () -> Unit)? = if (busy) { { CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp) } } else null
            IosSettingsRow(
                title = tr("Connect a computer"),
                subtitle = tr("In Mosaik on the computer: Accounts → Connect the phone, then scan the code"),
                icon = Icons.Default.QrCodeScanner,
                iconColor = AppleColors.iosBlue(skin.dark),
                showChevron = false,
                trailing = spinner,
                onClick = { if (!busy) { error = ""; scanning = true } },
            )
        }
        if (error.isNotEmpty()) item { SettingsFootnote(error) }
    }

    check?.let { (code, name) ->
        MosaikSheet(title = tr("Connect %1\$s?", name.ifBlank { tr("Computer") }), onDismiss = { confirm(false) }) { sheet ->
            SheetText(tr("Connect only if the computer shows the same code:"))
            SheetCard {
                Text(
                    code, fontSize = 40.sp, fontWeight = FontWeight.Bold, letterSpacing = 4.sp, maxLines = 1, color = skin.text,
                    textAlign = TextAlign.Center, modifier = Modifier.fillMaxWidth().padding(vertical = 18.dp),
                )
            }
            SheetButton(tr("Connect"), onClick = { confirm(true) })
            SheetButton(tr("Cancel"), onClick = { sheet.close() }, primary = false)
        }
    }

    removing?.let { d ->
        ConfirmSheet(
            title = tr("Remove %1\$s?", d.name.ifBlank { tr("Computer") }),
            message = tr("The computer loses your accounts. This phone stays connected."),
            confirm = tr("Remove"),
            onConfirm = {
                scope.launch {
                    runCatching { link { it.linkUnpair(d.id) } }.onFailure { error = it.message ?: "" }
                    devices = loadDevices()
                }
            },
            onDismiss = { removing = null },
        )
    }
}

/** Why a pairing ended on the computer's side (the engine's `rejected` reasons), to show. */
private fun pairingEnded(why: String): String = when (why) {
    "refused" -> "Cancelled on the computer."
    "expired" -> "Too late: show a new code on the computer."
    "leaked" -> "Another device used this code: show a new one on the computer."
    "code" -> "The codes don't match: show a new code on the computer."
    else -> "The computer did not answer"
}

/** The back camera, looking for a QR code: [onCode] gets its text once, the camera then stops. */
@Composable
private fun QrScanner(onCode: (String) -> Unit, onError: (String) -> Unit) {
    val context = LocalContext.current
    var allowed by remember { mutableStateOf(ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
        allowed = ok
        if (!ok) onError(tr("Mosaik needs the camera to scan the computer's code."))
    }
    LaunchedEffect(Unit) { if (!allowed) ask.launch(Manifest.permission.CAMERA) }
    if (!allowed) return

    val scanner = remember { Scanner(context.applicationContext) { text -> android.os.Handler(android.os.Looper.getMainLooper()).post { onCode(text) } } }
    DisposableEffect(Unit) { onDispose { scanner.stop() } }
    Box(
        Modifier.fillMaxWidth(0.8f).aspectRatio(SCAN_H.toFloat() / SCAN_W).clip(RoundedCornerShape(18.dp)).background(Color.Black)
            .border(2.dp, Color.White.copy(alpha = 0.6f), RoundedCornerShape(18.dp)),
    ) {
        AndroidView(
            factory = { ctx ->
                TextureView(ctx).apply {
                    surfaceTextureListener = object : TextureView.SurfaceTextureListener {
                        var surface: Surface? = null
                        override fun onSurfaceTextureAvailable(st: SurfaceTexture, width: Int, height: Int) {
                            st.setDefaultBufferSize(SCAN_W, SCAN_H)
                            surface = Surface(st).also { scanner.start(it) }
                        }
                        override fun onSurfaceTextureSizeChanged(st: SurfaceTexture, width: Int, height: Int) {}
                        override fun onSurfaceTextureDestroyed(st: SurfaceTexture): Boolean {
                            scanner.stop(); surface?.release(); surface = null
                            return true
                        }
                        override fun onSurfaceTextureUpdated(st: SurfaceTexture) {}
                    }
                }
            },
            modifier = Modifier.fillMaxWidth().aspectRatio(SCAN_H.toFloat() / SCAN_W),
        )
        Text(
            tr("Point at the code on the computer"),
            color = Color.White,
            style = MaterialTheme.typography.bodySmall,
            modifier = Modifier.align(Alignment.BottomCenter).padding(10.dp).background(Color.Black.copy(alpha = 0.45f), RoundedCornerShape(8.dp)).padding(horizontal = 8.dp, vertical = 4.dp),
        )
    }
}

private const val SCAN_W = 1280
private const val SCAN_H = 720

/** The camera's frames, their brightness given to the engine's QR reader one at a time. */
private class Scanner(private val context: Context, private val found: (String) -> Unit) {
    private var thread: HandlerThread? = null
    private var device: CameraDevice? = null
    private var reader: ImageReader? = null
    @Volatile private var done = false
    @Volatile private var decoding = false

    @SuppressLint("MissingPermission")
    fun start(preview: Surface) {
        stop()
        done = false
        val mgr = context.getSystemService(CameraManager::class.java) ?: return
        val camId = runCatching {
            mgr.cameraIdList.firstOrNull { mgr.getCameraCharacteristics(it).get(CameraCharacteristics.LENS_FACING) == CameraCharacteristics.LENS_FACING_BACK }
                ?: mgr.cameraIdList.firstOrNull()
        }.getOrNull() ?: return
        val ht = HandlerThread("qr-scan").also { it.start() }
        thread = ht
        val handler = Handler(ht.looper)
        val r = ImageReader.newInstance(SCAN_W, SCAN_H, ImageFormat.YUV_420_888, 2)
        reader = r
        r.setOnImageAvailableListener({ rd ->
            val img = rd.acquireLatestImage() ?: return@setOnImageAvailableListener
            if (done || decoding) { img.close(); return@setOnImageAvailableListener }
            val y = img.planes[0]
            val stride = y.rowStride
            val (w, h) = img.width to img.height
            val buf = y.buffer
            val luma = ByteArray(minOf(buf.remaining(), stride * (h - 1) + w))
            buf.get(luma)
            img.close()
            decoding = true
            Thread {
                try {
                    val text = runCatching { app.omnichat.rs.qrDecode(luma, w.toUInt(), h.toUInt(), stride.toUInt()) }.getOrNull()
                    if (text != null && text.startsWith("mosaik://pair") && !done) {
                        done = true
                        found(text)
                    }
                } finally {
                    decoding = false
                }
            }.start()
        }, handler)
        try {
            mgr.openCamera(camId, object : CameraDevice.StateCallback() {
                override fun onOpened(d: CameraDevice) {
                    if (reader !== r) { d.close(); return }
                    device = d
                    val targets = listOf(r.surface, preview)
                    @Suppress("DEPRECATION")
                    d.createCaptureSession(targets, object : CameraCaptureSession.StateCallback() {
                        override fun onConfigured(s: CameraCaptureSession) {
                            val req = d.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                                targets.forEach { addTarget(it) }
                                set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
                            }.build()
                            runCatching { s.setRepeatingRequest(req, null, handler) }
                        }
                        override fun onConfigureFailed(s: CameraCaptureSession) { Log.w(TAG, "Scanner session not configured") }
                    }, handler)
                }
                override fun onDisconnected(d: CameraDevice) { d.close() }
                override fun onError(d: CameraDevice, error: Int) { Log.w(TAG, "Scanner camera error $error"); d.close() }
            }, handler)
        } catch (e: Exception) {
            Log.w(TAG, "Scanner camera not opened: " + e.javaClass.simpleName)
        }
    }

    fun stop() {
        done = true
        runCatching { device?.close() }
        device = null
        runCatching { reader?.close() }
        reader = null
        thread?.quitSafely()
        thread = null
    }

    companion object { private const val TAG = "QrScanner" }
}
