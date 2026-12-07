package app.omnichat

import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.requiredSize
import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.ImageFormat
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.media.Image
import android.media.ImageReader
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import android.util.Log
import android.util.Range
import android.view.Surface
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.animation.core.VectorConverter
import androidx.compose.material.icons.filled.VideocamOff
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.zIndex
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableFloatStateOf
import kotlinx.coroutines.launch
import androidx.compose.foundation.layout.offset
import androidx.compose.material.icons.filled.Cameraswitch
import androidx.compose.ui.draw.clip
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import kotlinx.coroutines.flow.MutableStateFlow
import kotlin.concurrent.thread

/**
 * Video of a call. The engine carries encoded frames, H.264 access units (Annex-B) for
 * Instagram or VP8 frames for Signal (RingRTC has no H.264); this side decodes the peer's
 * picture onto a Surface and encodes the front camera, with the codec the call asks for.
 *
 * The camera goes through an ImageReader and is rotated in software to an upright portrait
 * picture before the encoder, so the peer sees it the right way up without any rotation
 * metadata (and no OpenGL pipeline is needed for that).
 */
object VideoLink {
    private const val TAG = "Omnichat"
    /** The call's codec as a MediaCodec type ("vp8" for Signal, H.264 otherwise). */
    private fun mimeOf(core: app.omnichat.engine.EngineApi, id: String): String =
        if (runCatching { core.callVideoCodec(id) }.getOrNull() == "vp8") MediaFormat.MIMETYPE_VIDEO_VP8 else MediaFormat.MIMETYPE_VIDEO_AVC

    /** A decoder can start on this frame. */
    private fun startsDecoding(mime: String, frame: ByteArray) =
        if (mime == MediaFormat.MIMETYPE_VIDEO_VP8) frame.isNotEmpty() && frame[0].toInt() and 1 == 0 else H264.hasKeyframe(frame)
    // Camera capture size (landscape, as sensors give it) and the portrait picture sent.
    private const val CAP_W = 640
    private const val CAP_H = 480
    private const val FPS = 15
    private const val BITRATE = 700_000

    /** Width / height of the peer's picture, 0 before the first decoded frame. */
    val remoteAspect = MutableStateFlow(0f)
    /** True while the peer's picture is shown (frames have been decoded recently). */
    val remoteShowing = MutableStateFlow(false)
    /** True while our camera is being sent. */
    val cameraOn = MutableStateFlow(false)

    // ---- receiving ----

    @Volatile private var recvToken: Any? = null

    /** Decodes the call's incoming video onto surface (or nowhere, for tests) until stopReceiving(). */
    fun startReceiving(id: String, surface: Surface?) {
        val token = Any()
        recvToken = token
        thread(name = "call-video-in") {
            var codec: MediaCodec? = null
            var lastFrame = 0L
            try {
                val core = kotlinx.coroutines.runBlocking { OmniApp.instance.core() }
                val mime = mimeOf(core, id)
                var started = false
                var pts = 0L
                val info = MediaCodec.BufferInfo()
                // Phones (Signal) send the picture as the camera took it and say how to turn
                // it: the decoder turns it on the surface, and is set up again when that changes.
                var rotation = runCatching { core.callVideoRotation(id).toInt() }.getOrDefault(0)
                var outW = 0
                var outH = 0
                fun showAspect() {
                    if (outW > 0 && outH > 0) remoteAspect.value = if (rotation % 180 == 0) outW.toFloat() / outH else outH.toFloat() / outW
                }
                fun newCodec(): MediaCodec {
                    val c = MediaCodec.createDecoderByType(mime)
                    val fmt = MediaFormat.createVideoFormat(mime, 1280, 720)
                    if (rotation != 0) fmt.setInteger(MediaFormat.KEY_ROTATION, rotation)
                    // A call: each frame shown as soon as it is decoded, not held back by the
                    // decoder for smoother playback (some held several, a visible delay).
                    fmt.setInteger(MediaFormat.KEY_PRIORITY, 0)
                    if (android.os.Build.VERSION.SDK_INT >= 30) fmt.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
                    try {
                        c.configure(fmt, surface, null, 0)
                    } catch (e: Exception) {
                        // A decoder that refuses the low-latency hints: without them.
                        if (android.os.Build.VERSION.SDK_INT >= 30) fmt.removeKey(MediaFormat.KEY_LOW_LATENCY)
                        fmt.removeKey(MediaFormat.KEY_PRIORITY)
                        c.reset()
                        c.configure(fmt, surface, null, 0)
                    }
                    c.start()
                    return c
                }
                codec = newCodec()
                while (recvToken === token) {
                    val c = codec ?: break
                    // Show what is decoded.
                    while (true) {
                        val out = try { c.dequeueOutputBuffer(info, 0) } catch (e: IllegalStateException) { -1 }
                        if (out >= 0) {
                            c.releaseOutputBuffer(out, surface != null)
                            lastFrame = SystemClock.elapsedRealtime()
                            remoteShowing.value = true
                            CallProbe.videoShown(id)
                        } else if (out == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                            val f = c.outputFormat
                            val w = if (f.containsKey("crop-right")) f.getInteger("crop-right") - f.getInteger("crop-left") + 1 else f.getInteger(MediaFormat.KEY_WIDTH)
                            val h = if (f.containsKey("crop-bottom")) f.getInteger("crop-bottom") - f.getInteger("crop-top") + 1 else f.getInteger(MediaFormat.KEY_HEIGHT)
                            if (w > 0 && h > 0) { outW = w; outH = h; showAspect() }
                        } else break
                    }
                    if (lastFrame > 0 && SystemClock.elapsedRealtime() - lastFrame > 2000) remoteShowing.value = false
                    val au = core.callVideoReceive(id)
                    if (au == null || au.isEmpty()) {
                        Thread.sleep(5)
                        continue
                    }
                    val turn = runCatching { core.callVideoRotation(id).toInt() }.getOrDefault(rotation)
                    if (turn != rotation) {
                        rotation = turn
                        runCatching { c.stop() }; runCatching { c.release() }
                        codec = newCodec()
                        started = false
                        showAspect()
                        core.callVideoKeyframe(id) // the new decoder starts from a keyframe
                        continue
                    }
                    if (!started) {
                        if (!startsDecoding(mime, au)) { core.callVideoKeyframe(id); continue }
                        started = true
                    }
                    try {
                        val inIdx = c.dequeueInputBuffer(20_000)
                        if (inIdx >= 0) {
                            val buf = c.getInputBuffer(inIdx) ?: continue
                            buf.clear()
                            if (au.size > buf.capacity()) { c.queueInputBuffer(inIdx, 0, 0, pts, 0); continue }
                            buf.put(au)
                            pts += 1_000_000L / FPS
                            c.queueInputBuffer(inIdx, 0, au.size, pts, 0)
                        }
                    } catch (e: MediaCodec.CodecException) {
                        // A broken stream: start over from the next keyframe.
                        Log.w(TAG, "Video decoder error, restarting")
                        runCatching { c.stop() }; runCatching { c.release() }
                        codec = newCodec()
                        started = false
                        core.callVideoKeyframe(id)
                    }
                }
            } catch (e: Exception) {
                Log.w(TAG, "Call video decoding stopped: " + e.javaClass.simpleName)
            } finally {
                runCatching { codec?.stop() }
                runCatching { codec?.release() }
                if (recvToken === token) recvToken = null
                remoteShowing.value = false
            }
        }
    }

    fun stopReceiving() {
        recvToken = null
        remoteShowing.value = false
        remoteAspect.value = 0f
    }

    // ---- sending ----

    private class Camera(
        val token: Any,
        val thread: HandlerThread,
        var device: CameraDevice? = null,
        var session: CameraCaptureSession? = null,
        var reader: ImageReader? = null,
        var encoder: MediaCodec? = null,
    )

    @Volatile private var cam: Camera? = null

    /** The camera sent: the front one (the selfie) unless the person turned to the back one. */
    @Volatile var front = true
        private set
    @Volatile private var last: Triple<Context, String, Surface?>? = null

    /** Front ↔ back camera, during a call. */
    fun switchCamera() {
        val (context, id, preview) = last ?: return
        front = !front
        startCamera(context, id, preview)
    }

    /** Sends the camera to the call, and shows it on preview when given. */
    @SuppressLint("MissingPermission")
    fun startCamera(context: Context, id: String, preview: Surface?) {
        last = Triple(context.applicationContext, id, preview)
        if (ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            Log.w(TAG, "No camera permission: no video sent")
            return
        }
        stopCamera()
        val mgr = context.getSystemService(CameraManager::class.java) ?: return
        val facing = if (front) CameraCharacteristics.LENS_FACING_FRONT else CameraCharacteristics.LENS_FACING_BACK
        val camId = mgr.cameraIdList.firstOrNull {
            mgr.getCameraCharacteristics(it).get(CameraCharacteristics.LENS_FACING) == facing
        } ?: mgr.cameraIdList.firstOrNull() ?: return
        val chars = mgr.getCameraCharacteristics(camId)
        val sensor = chars.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 270
        // Portrait phone: the picture must turn by the sensor's orientation.
        val rotation = sensor % 360
        val outW = if (rotation % 180 == 0) CAP_W else CAP_H
        val outH = if (rotation % 180 == 0) CAP_H else CAP_W

        // A frame rate the camera offers: FPS exactly if it can, else the closest range reaching
        // FPS with the lowest top (an unsupported range was ignored or refused by some phones).
        val fpsRange = chars.get(CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES).orEmpty()
            .filter { it.lower <= FPS && it.upper >= FPS }
            .minWithOrNull(compareBy<Range<Int>>({ it.upper }, { -it.lower }))
            ?: Range(FPS, FPS)
        val ht = HandlerThread("call-camera").also { it.start() }
        val handler = Handler(ht.looper)
        val c = Camera(Any(), ht)
        cam = c
        try {
            val mime = mimeOf(kotlinx.coroutines.runBlocking { OmniApp.instance.core() }, id)
            val enc = newEncoder(mime, outW, outH)
            c.encoder = enc
            startEncoderOutput(c, enc, id, mime)

            val reader = ImageReader.newInstance(CAP_W, CAP_H, ImageFormat.YUV_420_888, 3)
            c.reader = reader
            val startNs = SystemClock.elapsedRealtimeNanos()
            // The call counts FPS frames a second (WhatsApp stamps each one 1/15 s after the
            // last): a camera that gives more (30 when 15 is not one of its rates) is thinned
            // to FPS, or the peer plays the picture slower than it happens, later and later.
            var lastFedNs = 0L
            val minGapNs = 1_000_000_000L / FPS - 4_000_000L
            reader.setOnImageAvailableListener({ r ->
                val img = r.acquireLatestImage() ?: return@setOnImageAvailableListener
                try {
                    if (lastFedNs != 0L && img.timestamp - lastFedNs in 0 until minGapNs) return@setOnImageAvailableListener
                    lastFedNs = img.timestamp
                    // The sensor's picture is not mirrored: the peer gets it as it is, only turned.
                    if (cam === c) feedEncoder(enc, img, rotation, false, (img.timestamp - startNs).coerceAtLeast(0) / 1000)
                } catch (e: Exception) {
                    Log.w(TAG, "Camera frame not encoded: " + e.javaClass.simpleName)
                } finally {
                    img.close()
                }
            }, handler)

            mgr.openCamera(camId, object : CameraDevice.StateCallback() {
                override fun onOpened(device: CameraDevice) {
                    if (cam !== c) { device.close(); return }
                    c.device = device
                    val targets = listOfNotNull(reader.surface, preview)
                    @Suppress("DEPRECATION")
                    device.createCaptureSession(targets, object : CameraCaptureSession.StateCallback() {
                        override fun onConfigured(session: CameraCaptureSession) {
                            if (cam !== c) { session.close(); return }
                            c.session = session
                            val req = device.createCaptureRequest(CameraDevice.TEMPLATE_RECORD).apply {
                                targets.forEach { addTarget(it) }
                                set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, fpsRange)
                            }.build()
                            runCatching { session.setRepeatingRequest(req, null, handler) }
                            cameraOn.value = true
                        }
                        override fun onConfigureFailed(session: CameraCaptureSession) {
                            Log.w(TAG, "Camera session not configured")
                        }
                    }, handler)
                }
                override fun onDisconnected(device: CameraDevice) { device.close() }
                override fun onError(device: CameraDevice, error: Int) {
                    Log.w(TAG, "Camera error $error")
                    device.close()
                }
            }, handler)
        } catch (e: Exception) {
            Log.w(TAG, "Camera not started: " + e.javaClass.simpleName)
            stopCamera()
        }
    }

    private fun newEncoder(mime: String, w: Int, h: Int): MediaCodec {
        val enc = MediaCodec.createEncoderByType(mime)
        val fmt = MediaFormat.createVideoFormat(mime, w, h).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible)
            setInteger(MediaFormat.KEY_BIT_RATE, BITRATE)
            setInteger(MediaFormat.KEY_FRAME_RATE, FPS)
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 2)
            if (mime == MediaFormat.MIMETYPE_VIDEO_AVC) {
                setInteger(MediaFormat.KEY_PROFILE, MediaCodecInfo.CodecProfileLevel.AVCProfileBaseline)
                setInteger(MediaFormat.KEY_LEVEL, MediaCodecInfo.CodecProfileLevel.AVCLevel31)
            }
            setInteger(MediaFormat.KEY_BITRATE_MODE, MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_CBR)
            // Real time: each frame out as soon as it is in.
            setInteger(MediaFormat.KEY_PRIORITY, 0)
        }
        try {
            enc.configure(fmt, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
        } catch (e: Exception) {
            // Some encoders refuse an explicit profile/level: let them choose.
            fmt.removeKey(MediaFormat.KEY_PROFILE)
            fmt.removeKey(MediaFormat.KEY_LEVEL)
            enc.configure(fmt, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
        }
        enc.start()
        return enc
    }

    // ---- tests ----

    /** Call test (no screen, no camera): decode the peer's video and send a moving test pattern. */
    fun startProbe(id: String) {
        startReceiving(id, null)
        stopCamera()
        val c = Camera(Any(), HandlerThread("call-pattern").also { it.start() })
        cam = c
        val w = CAP_H
        val h = CAP_W
        try {
            val mime = mimeOf(kotlinx.coroutines.runBlocking { OmniApp.instance.core() }, id)
            val enc = newEncoder(mime, w, h)
            c.encoder = enc
            startEncoderOutput(c, enc, id, mime)
            thread(name = "call-pattern") {
                var n = 0
                val start = SystemClock.elapsedRealtime()
                while (cam === c) {
                    runCatching {
                        val idx = enc.dequeueInputBuffer(10_000)
                        if (idx >= 0) {
                            val img = enc.getInputImage(idx)
                            if (img != null) Yuv.pattern(img, n)
                            enc.queueInputBuffer(idx, 0, w * h * 3 / 2, n * 1_000_000L / FPS, 0)
                            n++
                        }
                    }
                    val next = start + n * 1000L / FPS
                    val wait = next - SystemClock.elapsedRealtime()
                    if (wait > 0) Thread.sleep(wait)
                }
            }
            cameraOn.value = true
        } catch (e: Exception) {
            Log.w(TAG, "Test pattern not started: " + e.javaClass.simpleName)
            stopCamera()
        }
    }

    fun stopProbe(@Suppress("UNUSED_PARAMETER") id: String) {
        stopCamera()
        stopReceiving()
    }

    fun stopCamera() {
        val c = cam ?: return
        cam = null
        cameraOn.value = false
        runCatching { c.session?.close() }
        runCatching { c.device?.close() }
        runCatching { c.reader?.close() }
        runCatching { c.encoder?.stop() }
        runCatching { c.encoder?.release() }
        c.thread.quitSafely()
    }

    /** Sends the encoder's output: for H.264, SPS and PPS go before every keyframe. */
    private fun startEncoderOutput(c: Camera, enc: MediaCodec, id: String, mime: String) = thread(name = "call-video-out") {
        val core = kotlinx.coroutines.runBlocking { OmniApp.instance.core() }
        val info = MediaCodec.BufferInfo()
        var config = ByteArray(0)
        var lastPts = -1L
        try {
            while (cam === c) {
                val idx = enc.dequeueOutputBuffer(info, 20_000)
                if (idx < 0) continue
                val buf = enc.getOutputBuffer(idx)
                val data = ByteArray(info.size)
                if (buf != null && info.size > 0) {
                    buf.position(info.offset)
                    buf.get(data, 0, info.size)
                }
                enc.releaseOutputBuffer(idx, false)
                if (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0) { config = data; continue }
                if (data.isEmpty()) continue
                val key = info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0
                val avc = mime == MediaFormat.MIMETYPE_VIDEO_AVC
                val au = if (avc && key && config.isNotEmpty() && !H264.hasSps(data)) config + data else data
                val dur = if (lastPts >= 0 && info.presentationTimeUs > lastPts) info.presentationTimeUs - lastPts else 1_000_000L / FPS
                lastPts = info.presentationTimeUs
                CallProbe.videoSent(id)
                if (core.callVideoSend(id, au, dur)) {
                    runCatching { enc.setParameters(Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0) }) }
                }
            }
        } catch (e: Exception) {
            if (cam === c) Log.w(TAG, "Call video encoding stopped: " + e.javaClass.simpleName)
        }
    }

    /** Copies a camera image into the encoder, turned by rotation degrees (clockwise). */
    private fun feedEncoder(enc: MediaCodec, img: Image, rotation: Int, mirror: Boolean, ptsUs: Long) {
        // A few ms for a free input: with no wait at all, every other frame was skipped on
        // some phones (about 10 frames a second sent).
        val idx = enc.dequeueInputBuffer(8_000)
        if (idx < 0) return // the encoder is busy: skip this frame
        val dst = enc.getInputImage(idx)
        if (dst == null) { enc.queueInputBuffer(idx, 0, 0, ptsUs, 0); return }
        val w = img.width
        val h = img.height
        for (p in 0 until 3) {
            val sp = img.planes[p]
            val dp = dst.planes[p]
            val sub = if (p == 0) 1 else 2
            Yuv.rotatePlane(
                sp.buffer, sp.rowStride, sp.pixelStride, w / sub, h / sub,
                dp.buffer, dp.rowStride, dp.pixelStride, rotation, mirror,
            )
        }
        val size = dst.width * dst.height * 3 / 2
        enc.queueInputBuffer(idx, 0, size, ptsUs, 0)
    }
}

/** Plane rotation for the camera picture (YUV_420_888 planes, any strides). */
internal object Yuv {
    /** Fills an encoder input image with a test pattern: a bar moving down over a gradient. */
    fun pattern(img: Image, n: Int) {
        val w = img.width
        val h = img.height
        val y = img.planes[0]
        val bar = (n * 8) % h
        for (r in 0 until h) {
            val base = r * y.rowStride
            val on = r in bar until bar + 40
            for (x in 0 until w) {
                val v = if (on) 235 else (16 + (x * 200 / w))
                val i = base + x * y.pixelStride
                if (i < y.buffer.capacity()) y.buffer.put(i, v.toByte())
            }
        }
        for (p in 1..2) {
            val pl = img.planes[p]
            for (r in 0 until h / 2) for (x in 0 until w / 2) {
                val i = r * pl.rowStride + x * pl.pixelStride
                if (i < pl.buffer.capacity()) pl.buffer.put(i, (if (p == 1) 90 else 200).toByte())
            }
        }
    }

    private var row = ByteArray(0)

    /**
     * Writes the w×h source plane into dst turned by rotation (0, 90, 180, 270 clockwise),
     * flipped left to right after turning when mirror is set.
     */
    fun rotatePlane(
        src: java.nio.ByteBuffer, srcRow: Int, srcPix: Int, w: Int, h: Int,
        dst: java.nio.ByteBuffer, dstRow: Int, dstPix: Int, rotation: Int, mirror: Boolean,
    ) {
        if (row.size < srcRow) row = ByteArray(srcRow)
        val r = row
        for (y in 0 until h) {
            val start = y * srcRow
            val len = minOf(srcRow, src.capacity() - start)
            if (len <= 0) break
            src.position(start)
            src.get(r, 0, len)
            for (x in 0 until w) {
                val si = x * srcPix
                if (si >= len) break
                val v = r[si]
                // Destination coordinates.
                var dx: Int
                var dy: Int
                when (rotation) {
                    90 -> { dx = h - 1 - y; dy = x }
                    180 -> { dx = w - 1 - x; dy = h - 1 - y }
                    270 -> { dx = y; dy = w - 1 - x }
                    else -> { dx = x; dy = y }
                }
                if (mirror) {
                    val dw = if (rotation % 180 == 0) w else h
                    dx = dw - 1 - dx
                }
                val di = dy * dstRow + dx * dstPix
                if (di < dst.capacity()) dst.put(di, v)
            }
        }
    }
}

/** Looks inside H.264 Annex-B access units. */
internal object H264 {
    private fun nalTypes(au: ByteArray): Sequence<Int> = sequence {
        var i = 0
        while (i + 3 < au.size) {
            if (au[i].toInt() == 0 && au[i + 1].toInt() == 0 && (au[i + 2].toInt() == 1 || (au[i + 2].toInt() == 0 && au[i + 3].toInt() == 1))) {
                val start = if (au[i + 2].toInt() == 1) i + 3 else i + 4
                if (start < au.size) yield(au[start].toInt() and 0x1f)
                i = start
            } else i++
        }
    }

    /** An IDR picture or a sequence parameter set: a decoder can start here. */
    fun hasKeyframe(au: ByteArray) = nalTypes(au).any { it == 5 || it == 7 }

    fun hasSps(au: ByteArray) = nalTypes(au).any { it == 7 }
}

/**
 * A call with video: one picture full screen and the other in a small rounded bubble. The bubble
 * is moved with a finger and lands in the nearest of four places (the corners clear of the call's
 * name and buttons), as WhatsApp and FaceTime do; a pinch resizes it, and a tap swaps the two
 * pictures (the peer in the bubble, our camera full screen). camera: ours is sent; peerVideo: the
 * peer's camera is on.
 */
@androidx.compose.runtime.Composable
fun CallVideo(id: String, camera: Boolean = true, peerVideo: Boolean = true) {
    val context = androidx.compose.ui.platform.LocalContext.current
    val density = androidx.compose.ui.platform.LocalDensity.current
    val aspect by VideoLink.remoteAspect.collectAsState()
    val showing by VideoLink.remoteShowing.collectAsState()
    val prefs = androidx.compose.runtime.remember { context.getSharedPreferences("call_video", Context.MODE_PRIVATE) }
    // 0 top start, 1 top end, 2 bottom start, 3 bottom end; kept from one call to the next.
    var corner by androidx.compose.runtime.remember { androidx.compose.runtime.mutableIntStateOf(prefs.getInt("corner", 1).coerceIn(0, 3)) }
    var scale by androidx.compose.runtime.remember { androidx.compose.runtime.mutableFloatStateOf(prefs.getFloat("scale", 1f).coerceIn(0.75f, 1.6f)) }
    // Swapped: our camera full screen and the peer in the bubble. Only while our camera is on.
    var swappedChoice by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf(false) }
    val swapped = swappedChoice && camera
    val topInset = androidx.compose.foundation.layout.WindowInsets.statusBars.getTop(density)
    val bottomInset = androidx.compose.foundation.layout.WindowInsets.navigationBars.getBottom(density)
    androidx.compose.foundation.layout.BoxWithConstraints(
        androidx.compose.ui.Modifier.fillMaxSize().background(androidx.compose.ui.graphics.Color.Black),
    ) {
        val screenW = constraints.maxWidth.toFloat()
        val screenH = constraints.maxHeight.toFloat()
        val bubbleW = with(density) { (105.dp * scale).toPx() }
        val bubbleH = with(density) { (140.dp * scale).toPx() }
        // The four places: clear of the name and time at the top and of the buttons at the bottom.
        val side = with(density) { 16.dp.toPx() }
        val top = topInset + with(density) { 116.dp.toPx() }
        val bottom = screenH - bottomInset - with(density) { 140.dp.toPx() } - bubbleH
        fun place(c: Int) = androidx.compose.ui.geometry.Offset(
            if (c % 2 == 0) side else screenW - side - bubbleW,
            if (c < 2) top else bottom.coerceAtLeast(top),
        )
        val position = androidx.compose.runtime.remember { androidx.compose.animation.core.Animatable(place(corner), androidx.compose.ui.geometry.Offset.VectorConverter) }
        val scope = androidx.compose.runtime.rememberCoroutineScope()
        // The gesture outlives a pinch or a turn of the screen: it reads the sizes of the moment.
        val placeNow by androidx.compose.runtime.rememberUpdatedState({ c: Int -> place(c) })
        val sizes by androidx.compose.runtime.rememberUpdatedState(floatArrayOf(screenW, screenH, bubbleW, bubbleH))
        // The screen turns, the bubble's size changes: back to its place.
        androidx.compose.runtime.LaunchedEffect(screenW, screenH, bubbleW, topInset, bottomInset) { position.animateTo(place(corner)) }

        // A picture cropped to fill its box, as the official apps show a call (a picture the
        // other way round, landscape in a portrait box, is shown whole instead).
        fun cropped(boxW: Float, boxH: Float, a: Float): androidx.compose.ui.Modifier = with(density) {
            val box = boxW / boxH
            when {
                a <= 0f -> androidx.compose.ui.Modifier.fillMaxSize()
                (a > 1f) != (box > 1f) -> androidx.compose.ui.Modifier.requiredSize(boxW.toDp(), (boxW / a).toDp())
                a > box -> androidx.compose.ui.Modifier.requiredSize((boxH * a).toDp(), boxH.toDp())
                else -> androidx.compose.ui.Modifier.requiredSize(boxW.toDp(), (boxW / a).toDp())
            }
        }
        val bubbleShape = androidx.compose.foundation.shape.RoundedCornerShape(18.dp)
        val full = androidx.compose.ui.Modifier.fillMaxSize().zIndex(0f)
        val bubble = androidx.compose.ui.Modifier
            .zIndex(1f)
            .offset { androidx.compose.ui.unit.IntOffset(position.value.x.toInt(), position.value.y.toInt()) }
            .size(with(density) { bubbleW.toDp() }, with(density) { bubbleH.toDp() })
            .shadow(8.dp, bubbleShape)
            .clip(bubbleShape)
            .background(androidx.compose.ui.graphics.Color(0xFF1C1C1E))
            .pointerInput(Unit) {
                // One finger moves the bubble, two resize it; on release it lands in the place
                // nearest to where it was thrown. A tap without moving swaps the pictures.
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    val tracker = androidx.compose.ui.input.pointer.util.VelocityTracker()
                    tracker.addPosition(down.uptimeMillis, down.position)
                    var moved = false
                    var travelled = 0f
                    var tappedInside = false
                    while (true) {
                        val event = awaitPointerEvent()
                        if (event.changes.none { it.pressed }) {
                            // The camera button took the tap: no swap.
                            tappedInside = event.changes.any { it.isConsumed }
                            break
                        }
                        val (sw, sh, bw, bh) = sizes
                        val zoom = event.calculateZoom()
                        val pan = event.calculatePan()
                        travelled += pan.getDistance()
                        if (travelled > viewConfiguration.touchSlop || zoom != 1f) moved = true
                        if (zoom != 1f) scale = (scale * zoom).coerceIn(0.75f, 1.6f)
                        if (moved && pan != androidx.compose.ui.geometry.Offset.Zero) {
                            val p = position.value + pan
                            scope.launch {
                                position.snapTo(androidx.compose.ui.geometry.Offset(
                                    p.x.coerceIn(0f, sw - bw), p.y.coerceIn(0f, sh - bh),
                                ))
                            }
                        }
                        event.changes.firstOrNull()?.let { tracker.addPosition(it.uptimeMillis, it.position) }
                        event.changes.forEach { if (moved) it.consume() }
                    }
                    if (!moved) {
                        if (!tappedInside) swappedChoice = !swappedChoice
                    } else {
                        val (sw, sh, bw, bh) = sizes
                        val v = tracker.calculateVelocity()
                        // Where it would coast to in about a fifth of a second decides the place.
                        val aimX = position.value.x + bw / 2 + v.x * 0.2f
                        val aimY = position.value.y + bh / 2 + v.y * 0.2f
                        corner = (if (aimX < sw / 2) 0 else 1) + (if (aimY < sh / 2) 0 else 2)
                        prefs.edit().putInt("corner", corner).putFloat("scale", scale).apply()
                        scope.launch {
                            position.animateTo(
                                placeNow(corner),
                                androidx.compose.animation.core.spring(dampingRatio = 0.75f, stiffness = 400f),
                                androidx.compose.ui.geometry.Offset(v.x, v.y),
                            )
                        }
                    }
                }
            }

        // The peer's picture. A TextureView (not a SurfaceView) so that it can also sit in the
        // rounded bubble, above our camera.
        androidx.compose.foundation.layout.Box(
            if (swapped) bubble else full,
            contentAlignment = androidx.compose.ui.Alignment.Center,
        ) {
            val boxW = if (swapped) bubbleW else screenW
            val boxH = if (swapped) bubbleH else screenH
            androidx.compose.ui.viewinterop.AndroidView(
                factory = { ctx ->
                    android.view.TextureView(ctx).apply {
                        surfaceTextureListener = object : android.view.TextureView.SurfaceTextureListener {
                            var surface: Surface? = null
                            override fun onSurfaceTextureAvailable(st: android.graphics.SurfaceTexture, width: Int, height: Int) {
                                surface = Surface(st).also { VideoLink.startReceiving(id, it) }
                            }
                            override fun onSurfaceTextureSizeChanged(st: android.graphics.SurfaceTexture, width: Int, height: Int) {}
                            override fun onSurfaceTextureDestroyed(st: android.graphics.SurfaceTexture): Boolean {
                                VideoLink.stopReceiving(); surface?.release(); surface = null
                                return true
                            }
                            override fun onSurfaceTextureUpdated(st: android.graphics.SurfaceTexture) {}
                        }
                    }
                },
                modifier = cropped(boxW, boxH, aspect),
            )
            // The last picture stays when the peer's camera goes off: covered.
            if (!peerVideo) androidx.compose.foundation.layout.Box(androidx.compose.ui.Modifier.fillMaxSize().background(androidx.compose.ui.graphics.Color.Black))
            if (!showing || !peerVideo) {
                if (swapped) androidx.compose.material3.Icon(
                    androidx.compose.material.icons.Icons.Default.VideocamOff, contentDescription = tr("Their camera is off"),
                    tint = androidx.compose.ui.graphics.Color(0xFFB0BEC5), modifier = androidx.compose.ui.Modifier.size(28.dp),
                ) else androidx.compose.material3.Text(
                    if (peerVideo) tr("Waiting for video…") else tr("Their camera is off"), color = androidx.compose.ui.graphics.Color(0xFFB0BEC5),
                )
            }
        }

        if (camera) {
            // Our camera, in the bubble or full screen, with a button to turn to the back camera.
            androidx.compose.foundation.layout.Box(
                if (swapped) full else bubble,
                contentAlignment = androidx.compose.ui.Alignment.Center,
            ) {
                // The camera sends a 4:3 picture held upright: 3:4 here.
                val boxW = if (swapped) screenW else bubbleW
                val boxH = if (swapped) screenH else bubbleH
                androidx.compose.ui.viewinterop.AndroidView(
                    factory = { ctx ->
                        android.view.TextureView(ctx).apply {
                            surfaceTextureListener = object : android.view.TextureView.SurfaceTextureListener {
                                var surface: Surface? = null
                                override fun onSurfaceTextureAvailable(st: android.graphics.SurfaceTexture, width: Int, height: Int) {
                                    st.setDefaultBufferSize(640, 480)
                                    surface = Surface(st).also { VideoLink.startCamera(context, id, it) }
                                }
                                override fun onSurfaceTextureSizeChanged(st: android.graphics.SurfaceTexture, width: Int, height: Int) {}
                                override fun onSurfaceTextureDestroyed(st: android.graphics.SurfaceTexture): Boolean {
                                    VideoLink.stopCamera(); surface?.release(); surface = null
                                    return true
                                }
                                override fun onSurfaceTextureUpdated(st: android.graphics.SurfaceTexture) {}
                            }
                        }
                    },
                    modifier = cropped(boxW, boxH, 3f / 4f),
                )
                androidx.compose.foundation.layout.Box(
                    androidx.compose.ui.Modifier.align(
                        if (swapped) androidx.compose.ui.Alignment.CenterEnd else androidx.compose.ui.Alignment.TopEnd,
                    ).padding(6.dp).size(32.dp)
                        .clip(androidx.compose.foundation.shape.CircleShape)
                        .background(androidx.compose.ui.graphics.Color.Black.copy(alpha = 0.45f))
                        .clickable { VideoLink.switchCamera() },
                    contentAlignment = androidx.compose.ui.Alignment.Center,
                ) {
                    androidx.compose.material3.Icon(
                        androidx.compose.material.icons.Icons.Default.Cameraswitch, contentDescription = tr("Switch camera"),
                        tint = androidx.compose.ui.graphics.Color.White, modifier = androidx.compose.ui.Modifier.size(18.dp),
                    )
                }
            }
        }
    }
    androidx.compose.runtime.DisposableEffect(id) {
        onDispose { VideoLink.stopCamera(); VideoLink.stopReceiving() }
    }
}
