// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.shell

/** Pixel size. */
data class Size(val width: Int, val height: Int)

/** The encoded frame size and the display size it was taken from; one value per encoder run. */
data class FrameGeometry(val video: Size, val display: Size)

/** Sizing and coordinate mapping for a mirror. Pure JVM code (unit tested). */
object Geometry {
    /** Sizes tried, largest first, when the encoder refuses the first choice (scrcpy's ladder). */
    val FALLBACK_SIZES = intArrayOf(2560, 1920, 1600, 1280, 1024, 800)

    /**
     * Encoded size for a display of [displayW] x [displayH]: scaled down so the longest side
     * is at most [maxSize] (0 = native), keeping the aspect ratio, each side rounded down to
     * the encoder's alignment.
     */
    fun videoSize(displayW: Int, displayH: Int, maxSize: Int, alignW: Int = 2, alignH: Int = 2): Size {
        require(displayW > 0 && displayH > 0) { "bad display size ${displayW}x$displayH" }
        var w = displayW
        var h = displayH
        val longest = maxOf(w, h)
        if (maxSize in 1 until longest) {
            if (w >= h) {
                h = (h.toLong() * maxSize / w).toInt()
                w = maxSize
            } else {
                w = (w.toLong() * maxSize / h).toInt()
                h = maxSize
            }
        }
        val aw = maxOf(alignW, 1)
        val ah = maxOf(alignH, 1)
        return Size(maxOf(w - w % aw, aw), maxOf(h - h % ah, ah))
    }

    /**
     * Density for a new display of [width] x [height] when the request leaves it open: the
     * main display's density scaled by the ratio of the longer sides (scrcpy's rule), so an
     * app window lays out roughly like the phone screen shrunk to that size.
     */
    fun deriveDpi(width: Int, height: Int, mainWidth: Int, mainHeight: Int, mainDpi: Int): Int {
        val mainLongest = maxOf(mainWidth, mainHeight)
        if (mainLongest <= 0 || mainDpi <= 0) return DEFAULT_DPI
        val dpi = mainDpi.toLong() * maxOf(width, height) / mainLongest
        return dpi.toInt().coerceIn(MIN_DPI, MAX_DPI)
    }

    /** Density after [videoSize] shrank a display from [requestedWidth] to [actualWidth]. */
    fun scaleDpi(dpi: Int, requestedWidth: Int, actualWidth: Int): Int =
        if (requestedWidth <= 0) dpi else (dpi.toLong() * actualWidth / requestedWidth).toInt().coerceIn(MIN_DPI, MAX_DPI)

    const val MIN_DPI = 72
    const val MAX_DPI = 640
    const val DEFAULT_DPI = 160

    /** Bounds for a requested new-display side; anything outside is a bad request. */
    const val MIN_DISPLAY_SIDE = 64
    const val MAX_DISPLAY_SIDE = 4096

    /** The next entry of [FALLBACK_SIZES] below the longest side of [current], or 0 when exhausted. */
    fun nextLowerSize(current: Size): Int {
        val longest = maxOf(current.width, current.height)
        return FALLBACK_SIZES.firstOrNull { it < longest } ?: 0
    }

    /**
     * Maps a point given in a frame of [frameW] x [frameH] to display pixels. Returns null
     * when the frame size is not the one currently being encoded (the event was produced
     * against a frame from before a rotation or resize) and the event must be dropped.
     */
    fun toDisplay(x: Float, y: Float, frameW: Int, frameH: Int, geometry: FrameGeometry?): FloatArray? {
        if (geometry == null) return null
        val video = geometry.video
        if (frameW != video.width || frameH != video.height) return null
        val cx = x.coerceIn(0f, (frameW - 1).toFloat().coerceAtLeast(0f))
        val cy = y.coerceIn(0f, (frameH - 1).toFloat().coerceAtLeast(0f))
        return floatArrayOf(
            cx * geometry.display.width / video.width,
            cy * geometry.display.height / video.height,
        )
    }
}
