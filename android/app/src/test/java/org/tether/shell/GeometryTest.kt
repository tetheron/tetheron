// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.shell

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test

class GeometryTest {

    @Test
    fun `native size is kept when no limit is set`() {
        assertEquals(Size(1080, 2340), Geometry.videoSize(1080, 2340, 0))
        assertEquals(Size(1080, 2340), Geometry.videoSize(1080, 2340, 4000))
        assertEquals(Size(1080, 2340), Geometry.videoSize(1080, 2340, 2340))
    }

    @Test
    fun `longest side is limited and aspect kept`() {
        // As measured on the Galaxy A55: 1080x2340 with max_size 1280 and 800.
        assertEquals(Size(590, 1280), Geometry.videoSize(1080, 2340, 1280))
        assertEquals(Size(368, 800), Geometry.videoSize(1080, 2340, 800))
        assertEquals(Size(1280, 590), Geometry.videoSize(2340, 1080, 1280))
    }

    @Test
    fun `sides are rounded down to the encoder alignment`() {
        assertEquals(Size(584, 1280), Geometry.videoSize(1080, 2340, 1280, 8, 8))
        assertEquals(Size(1072, 2336), Geometry.videoSize(1080, 2340, 0, 16, 16))
        assertEquals(Size(1081, 2341), Geometry.videoSize(1081, 2341, 0, 1, 1))
        // A side never rounds down to zero.
        assertEquals(Size(96, 16), Geometry.videoSize(4000, 10, 100, 16, 16))
    }

    @Test
    fun `fallback ladder steps down and ends`() {
        assertEquals(1920, Geometry.nextLowerSize(Size(1080, 2340)))
        assertEquals(1600, Geometry.nextLowerSize(Size(886, 1920)))
        assertEquals(800, Geometry.nextLowerSize(Size(1024, 472)))
        assertEquals(0, Geometry.nextLowerSize(Size(368, 800)))
    }

    @Test
    fun `points scale from frame to display`() {
        val geometry = FrameGeometry(video = Size(590, 1280), display = Size(1080, 2340))
        val p = Geometry.toDisplay(295f, 640f, 590, 1280, geometry)
        assertNotNull(p)
        assertArrayEquals(floatArrayOf(540f, 1170f), p, 0.01f)
        assertArrayEquals(floatArrayOf(0f, 0f), Geometry.toDisplay(0f, 0f, 590, 1280, geometry), 0.01f)
    }

    @Test
    fun `identity when the frame is the display`() {
        val geometry = FrameGeometry(Size(1080, 2340), Size(1080, 2340))
        assertArrayEquals(floatArrayOf(3f, 2000.5f), Geometry.toDisplay(3f, 2000.5f, 1080, 2340, geometry), 0.001f)
    }

    @Test
    fun `points outside the frame are clamped into the display`() {
        val geometry = FrameGeometry(Size(590, 1280), Size(1080, 2340))
        val p = Geometry.toDisplay(-5f, 5000f, 590, 1280, geometry)!!
        assertEquals(0f, p[0], 0.001f)
        assertEquals(1279f * 2340 / 1280, p[1], 0.01f)
    }

    @Test
    fun `stale frame size is rejected`() {
        val portrait = FrameGeometry(Size(590, 1280), Size(1080, 2340))
        // Produced against the landscape frame from before a rotation.
        assertNull(Geometry.toDisplay(10f, 10f, 1280, 590, portrait))
        assertNull(Geometry.toDisplay(10f, 10f, 592, 1280, portrait))
        assertNull(Geometry.toDisplay(10f, 10f, 0, 0, portrait))
        // No encoder run at the moment (restarting).
        assertNull(Geometry.toDisplay(10f, 10f, 590, 1280, null))
    }
}
