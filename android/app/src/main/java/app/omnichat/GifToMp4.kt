package app.omnichat

import android.graphics.Color
import android.graphics.Movie
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.media.MediaMuxer
import java.io.File

/**
 * Turns a .gif into a short silent H.264 MP4, the form WhatsApp wants for GIFs (it plays
 * them as looping videos). The GIF is drawn frame by frame onto the encoder's input
 * surface; the muxer gets our own timestamps, so drawing faster than real time is fine.
 */
object GifToMp4 {
    private const val FPS = 15
    private const val MAX_SIDE = 480
    private const val MAX_MS = 15_000

    class Result(val file: File, val durationMs: Int)

    @Suppress("DEPRECATION")
    fun convert(gif: File, out: File): Result {
        val movie = gif.inputStream().use { Movie.decodeStream(it) } ?: error("not a GIF")
        val srcW = movie.width().coerceAtLeast(1)
        val srcH = movie.height().coerceAtLeast(1)
        val scale = minOf(1f, MAX_SIDE.toFloat() / maxOf(srcW, srcH))
        // H.264 encoders want even (often 16-aligned) sizes.
        val w = ((srcW * scale).toInt() / 16 * 16).coerceAtLeast(16)
        val h = ((srcH * scale).toInt() / 16 * 16).coerceAtLeast(16)
        val total = movie.duration().let { if (it <= 0) 1000 else it }.coerceAtMost(MAX_MS)
        // A GIF of one loop under a second plays several times so it shows as a GIF.
        val loops = if (total < 1000) (1000 / total + 1) else 1
        val frames = (total * loops * FPS / 1000).coerceAtLeast(1)

        val fmt = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, w, h).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
            setInteger(MediaFormat.KEY_BIT_RATE, 600_000)
            setInteger(MediaFormat.KEY_FRAME_RATE, FPS)
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1)
        }
        val enc = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
        enc.configure(fmt, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
        val input = enc.createInputSurface()
        enc.start()
        val muxer = MediaMuxer(out.absolutePath, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4)
        var track = -1
        var written = 0
        val info = MediaCodec.BufferInfo()
        fun drain(end: Boolean) {
            while (true) {
                val i = enc.dequeueOutputBuffer(info, if (end) 10_000 else 0)
                when {
                    i == MediaCodec.INFO_TRY_AGAIN_LATER -> if (!end) return
                    i == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED -> { track = muxer.addTrack(enc.outputFormat); muxer.start() }
                    i >= 0 -> {
                        val buf = enc.getOutputBuffer(i)!!
                        if (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG == 0 && info.size > 0 && track >= 0) {
                            info.presentationTimeUs = written * 1_000_000L / FPS
                            muxer.writeSampleData(track, buf, info)
                            written++
                        }
                        val eos = info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0
                        enc.releaseOutputBuffer(i, false)
                        if (eos) return
                    }
                }
            }
        }
        try {
            for (f in 0 until frames) {
                movie.setTime(((f * 1000L / FPS) % total).toInt())
                val c = input.lockHardwareCanvas()
                try {
                    c.drawColor(Color.WHITE)
                    c.scale(w.toFloat() / srcW, h.toFloat() / srcH)
                    movie.draw(c, 0f, 0f)
                } finally {
                    input.unlockCanvasAndPost(c)
                }
                drain(false)
                Thread.sleep(5) // let the encoder keep up with the surface
            }
            enc.signalEndOfInputStream()
            drain(true)
        } finally {
            runCatching { enc.stop() }
            enc.release()
            input.release()
            if (track >= 0) runCatching { muxer.stop() }
            muxer.release()
        }
        if (written == 0) error("the GIF could not be encoded")
        return Result(out, frames * 1000 / FPS)
    }
}
