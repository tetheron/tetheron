// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.shell

import org.tether.proto.v1.CameraFacing

/** What the helper knows about one camera; the source of `CameraInfo`. */
data class CameraDescription(
    val id: String,
    val facing: CameraFacing,
    val sensorOrientation: Int,
    /** Sizes the camera delivers to a video encoder and the encoder accepts, largest first. */
    val sizes: List<Size>,
    /** Fixed frame rates, ascending. */
    val fps: List<Int>,
    val torch: Boolean,
    val maxZoom: Float,
)

/** Choices and mappings of a camera capture (shell.proto, "Camera"). Pure JVM code (unit tested). */
object CameraSelect {
    const val DEFAULT_WIDTH = 1280
    const val DEFAULT_HEIGHT = 720
    const val DEFAULT_FPS = 30
    const val DEFAULT_BITRATE = 4_000_000
    const val MIN_BITRATE = 100_000
    const val MAX_BITRATE = 50_000_000

    const val REASON_STOPPED = "stopped"
    const val REASON_DISCONNECTED = "camera_disconnected"
    const val REASON_DISABLED = "camera_disabled"
    const val REASON_CAMERA_ERROR = "camera_error"
    const val REASON_ENCODER_ERROR = "encoder_error"
    const val REASON_SOCKET_CLOSED = "socket_closed"

    // CameraDevice.StateCallback.ERROR_*
    private const val DEVICE_ERROR_IN_USE = 1
    private const val DEVICE_ERROR_MAX_IN_USE = 2
    private const val DEVICE_ERROR_DISABLED = 3

    // CameraAccessException.*
    private const val ACCESS_DISABLED = 1
    private const val ACCESS_DISCONNECTED = 2
    private const val ACCESS_IN_USE = 4
    private const val ACCESS_MAX_IN_USE = 5

    /**
     * The camera a `CameraStart` means: [deviceCamera] when given (null if it is not
     * listed), else the first camera with [facing], where unspecified means back.
     */
    fun camera(cameras: List<CameraDescription>, deviceCamera: String, facing: CameraFacing): CameraDescription? {
        if (deviceCamera.isNotEmpty()) return cameras.firstOrNull { it.id == deviceCamera }
        val wanted = if (facing == CameraFacing.CAMERA_FACING_UNSPECIFIED) CameraFacing.CAMERA_FACING_BACK else facing
        return cameras.firstOrNull { it.facing == wanted }
    }

    /**
     * The supported size closest to the wanted one (0 = 1280 x 720), or null when
     * [sizes] is empty.
     *
     * - A size larger than asked (in either direction) is only taken when no size fits
     *   inside the request; then it is the smallest one.
     * - Among the sizes that fit, the largest one with the asked aspect ratio wins,
     *   unless it has less than half the pixels of the largest one of any ratio (a
     *   thumbnail-sized match is worse than a different shape).
     */
    fun size(sizes: List<Size>, wantWidth: Int, wantHeight: Int): Size? {
        val valid = sizes.filter { it.width > 0 && it.height > 0 }
        if (valid.isEmpty()) return null
        val w = if (wantWidth > 0 && wantHeight > 0) wantWidth else DEFAULT_WIDTH
        val h = if (wantWidth > 0 && wantHeight > 0) wantHeight else DEFAULT_HEIGHT
        val fitting = valid.filter { it.width <= w && it.height <= h }
        if (fitting.isEmpty()) {
            val sameAspect = valid.filter { sameAspect(it, w, h) }
            val smallest = valid.minByOrNull { area(it) }!!
            val smallestSame = sameAspect.minByOrNull { area(it) }
            return if (smallestSame != null && area(smallestSame) <= 2 * area(smallest)) smallestSame else smallest
        }
        val largest = fitting.maxByOrNull { area(it) }!!
        val largestSame = fitting.filter { sameAspect(it, w, h) }.maxByOrNull { area(it) }
        return if (largestSame != null && 2 * area(largestSame) >= area(largest)) largestSame else largest
    }

    /**
     * The supported rate closest to [want] (0 = 30); the lower one on a tie. 0 when the
     * camera lists no fixed rate, which means "leave the rate to the camera".
     */
    fun fps(rates: List<Int>, want: Int): Int {
        val target = if (want > 0) want else DEFAULT_FPS
        return rates.filter { it > 0 }.sorted().minByOrNull { kotlin.math.abs(it - target) } ?: 0
    }

    /** 0, NaN and anything below 1 mean no zoom; the rest is clamped to the camera's maximum. */
    fun zoom(want: Float, maxZoom: Float): Float {
        if (want.isNaN() || want <= 1f) return 1f
        return if (maxZoom > 1f) minOf(want, maxZoom) else 1f
    }

    fun bitrate(want: Int): Int = if (want > 0) want.coerceIn(MIN_BITRATE, MAX_BITRATE) else DEFAULT_BITRATE

    /** `CameraDevice.StateCallback.onError` code -> CameraEnded reason. */
    fun reasonForDeviceError(code: Int): String = when (code) {
        DEVICE_ERROR_IN_USE, DEVICE_ERROR_MAX_IN_USE -> REASON_DISCONNECTED
        DEVICE_ERROR_DISABLED -> REASON_DISABLED
        else -> REASON_CAMERA_ERROR
    }

    /** `CameraAccessException.getReason()` -> CameraEnded reason. */
    fun reasonForAccessError(code: Int): String = when (code) {
        ACCESS_DISABLED -> REASON_DISABLED
        ACCESS_DISCONNECTED, ACCESS_IN_USE, ACCESS_MAX_IN_USE -> REASON_DISCONNECTED
        else -> REASON_CAMERA_ERROR
    }

    private fun area(s: Size): Long = s.width.toLong() * s.height

    /** Within 2 %, so 1920 x 1088 counts as 16:9. */
    private fun sameAspect(s: Size, w: Int, h: Int): Boolean {
        val a = s.width.toLong() * h
        val b = s.height.toLong() * w
        return kotlin.math.abs(a - b) * 50 <= maxOf(a, b)
    }
}
