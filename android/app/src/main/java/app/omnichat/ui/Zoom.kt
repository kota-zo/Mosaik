package app.omnichat.ui

import androidx.compose.animation.core.animate
import androidx.compose.animation.core.spring
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.zIndex
import kotlinx.coroutines.launch

/**
 * Pinch to zoom, drag to move once zoomed, double tap to zoom in or back out, as in the
 * apps' photo viewers. At normal size a one-finger swipe is left alone, so a pager around it
 * still turns pages; [onTap] gets the single taps.
 */
fun Modifier.zoomable(onTap: (() -> Unit)? = null): Modifier = composed {
    var scale by remember { mutableFloatStateOf(1f) }
    var offset by remember { mutableStateOf(Offset.Zero) }
    var size by remember { mutableStateOf(IntSize.Zero) }
    fun clamp(o: Offset, s: Float): Offset {
        val mx = size.width * (s - 1f) / 2f
        val my = size.height * (s - 1f) / 2f
        return Offset(o.x.coerceIn(-mx, mx), o.y.coerceIn(-my, my))
    }
    this
        .onSizeChanged { size = it }
        .pointerInput(Unit) {
            detectTapGestures(
                onDoubleTap = { p ->
                    if (scale > 1f) { scale = 1f; offset = Offset.Zero }
                    else {
                        // Zoom in on the tapped point.
                        val center = Offset(size.width / 2f, size.height / 2f)
                        scale = 2.5f
                        offset = clamp((center - p) * 1.5f, 2.5f)
                    }
                },
                onTap = { onTap?.invoke() },
            )
        }
        .pointerInput(Unit) {
            awaitEachGesture {
                awaitFirstDown(requireUnconsumed = false)
                do {
                    val event = awaitPointerEvent()
                    val fingers = event.changes.count { it.pressed }
                    if (fingers > 1 || scale > 1f) {
                        val zoom = event.calculateZoom()
                        val pan = event.calculatePan()
                        val center = Offset(size.width / 2f, size.height / 2f)
                        val c = event.calculateCentroid(useCurrent = true) - center
                        val ns = (scale * zoom).coerceIn(1f, 5f)
                        // The point under the fingers stays under them while zooming.
                        val moved = offset + (c - offset) * (1f - ns / scale) + pan
                        scale = ns
                        offset = if (ns <= 1f) Offset.Zero else clamp(moved, ns)
                        event.changes.forEach { if (it.positionChanged()) it.consume() }
                    }
                } while (event.changes.any { it.pressed })
            }
        }
        .graphicsLayer {
            scaleX = scale; scaleY = scale
            translationX = offset.x; translationY = offset.y
        }
}

/**
 * Pinch to look closer, as in Instagram's posts: the picture grows and follows two fingers,
 * and goes back to its place when they lift. A single finger is never taken, so the pager of
 * a carousel and the page's scroll around it keep every swipe (a zoom that stayed, as
 * [zoomable] does, kept the swipes for moving the picture instead). Taps are the caller's.
 */
fun Modifier.pinchPeek(): Modifier = composed {
    val scope = rememberCoroutineScope()
    var scale by remember { mutableFloatStateOf(1f) }
    var offset by remember { mutableStateOf(Offset.Zero) }
    var size by remember { mutableStateOf(IntSize.Zero) }
    this
        .onSizeChanged { size = it }
        .pointerInput(Unit) {
            awaitEachGesture {
                awaitFirstDown(requireUnconsumed = false)
                var pinched = false
                do {
                    val event = awaitPointerEvent()
                    val fingers = event.changes.count { it.pressed }
                    if (fingers > 1) {
                        pinched = true
                        val zoom = event.calculateZoom()
                        val pan = event.calculatePan()
                        val center = Offset(size.width / 2f, size.height / 2f)
                        val c = event.calculateCentroid(useCurrent = true) - center
                        val ns = (scale * zoom).coerceIn(1f, 4f)
                        // The point under the fingers stays under them while zooming.
                        offset = offset + (c - offset) * (1f - ns / scale) + pan
                        scale = ns
                    }
                    // Once pinched, the finger left on the screen is still the pinch's.
                    if (pinched) event.changes.forEach { if (it.positionChanged()) it.consume() }
                } while (event.changes.any { it.pressed })
                if (pinched) {
                    val (s0, o0) = scale to offset
                    scope.launch {
                        animate(0f, 1f, animationSpec = spring(stiffness = 600f)) { t, _ ->
                            scale = s0 + (1f - s0) * t
                            offset = o0 * (1f - t)
                        }
                    }
                }
            }
        }
        .zIndex(if (scale > 1f) 1f else 0f)
        .graphicsLayer {
            scaleX = scale; scaleY = scale
            translationX = offset.x; translationY = offset.y
        }
}
