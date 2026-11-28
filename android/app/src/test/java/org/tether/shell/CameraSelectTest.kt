// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.shell

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.tether.proto.v1.CameraFacing
import org.tether.proto.v1.CameraMeta
import org.tether.proto.v1.CameraStart
import org.tether.proto.v1.ShellEnvelope
import org.tether.proto.v1.VideoCodec
import java.io.ByteArrayInputStream

class CameraSelectTest {
    private val typical = listOf(
        Size(4080, 3060), Size(3840, 2160), Size(1920, 1080), Size(1440, 1080), Size(1280, 720),
        Size(1088, 1088), Size(960, 720), Size(720, 480), Size(640, 480), Size(640, 360), Size(320, 240), Size(176, 144),
    )

    private fun cam(id: String, facing: CameraFacing) =
        CameraDescription(id, facing, 90, listOf(Size(1280, 720)), listOf(30), false, 1f)

    @Test
    fun `exact size is taken and zero means 720p`() {
        assertEquals(Size(1280, 720), CameraSelect.size(typical, 1280, 720))
        assertEquals(Size(1280, 720), CameraSelect.size(typical, 0, 0))
        assertEquals(Size(1280, 720), CameraSelect.size(typical, 0, 1080))
        assertEquals(Size(1920, 1080), CameraSelect.size(typical, 1920, 1080))
    }

    @Test
    fun `never larger than asked when something fits`() {
        // 1600x900: 16:9 below it is 1280x720; 1440x1080 is too tall.
        assertEquals(Size(1280, 720), CameraSelect.size(typical, 1600, 900))
        assertEquals(Size(640, 360), CameraSelect.size(typical, 800, 450))
        // 4:3 request
        assertEquals(Size(960, 720), CameraSelect.size(typical, 1024, 768))
        assertEquals(Size(1440, 1080), CameraSelect.size(typical, 1600, 1200))
        for (want in listOf(Size(1000, 1000), Size(700, 500), Size(2000, 1100), Size(5000, 5000), Size(200, 150))) {
            val got = CameraSelect.size(typical, want.width, want.height)!!
            assert(got.width <= want.width && got.height <= want.height) { "$want -> $got" }
        }
    }

    @Test
    fun `same aspect is preferred unless it is far smaller`() {
        // Square request: 1088x1088 fits 1100x1100 and has the asked shape.
        assertEquals(Size(1088, 1088), CameraSelect.size(typical, 1100, 1100))
        // 16:9 at 320x180 would be under half of 1440x1080: take the bigger 4:3.
        val sparse = listOf(Size(1440, 1080), Size(320, 180))
        assertEquals(Size(1440, 1080), CameraSelect.size(sparse, 1920, 1080))
        // 1280x720 against 1440x1080 is above half: the asked shape wins.
        assertEquals(Size(1280, 720), CameraSelect.size(listOf(Size(1440, 1080), Size(1280, 720)), 1920, 1080))
        // 1920x1088 counts as 16:9.
        assertEquals(Size(1920, 1088), CameraSelect.size(listOf(Size(1920, 1088), Size(1440, 1080)), 1920, 1090))
    }

    @Test
    fun `the smallest size is taken when nothing fits`() {
        assertEquals(Size(176, 144), CameraSelect.size(typical, 100, 100))
        // Same shape preferred when it is not much larger than the smallest.
        assertEquals(Size(640, 360), CameraSelect.size(listOf(Size(1920, 1080), Size(640, 360), Size(640, 480)), 320, 180))
        assertEquals(Size(320, 240), CameraSelect.size(listOf(Size(1920, 1080), Size(320, 240)), 160, 90))
        assertNull(CameraSelect.size(emptyList(), 1280, 720))
        assertNull(CameraSelect.size(listOf(Size(0, 0)), 1280, 720))
    }

    @Test
    fun `closest frame rate, lower on a tie`() {
        val rates = listOf(15, 24, 30, 60)
        assertEquals(30, CameraSelect.fps(rates, 0))
        assertEquals(30, CameraSelect.fps(rates, 30))
        assertEquals(24, CameraSelect.fps(rates, 25))
        assertEquals(24, CameraSelect.fps(rates, 27)) // tie between 24 and 30
        assertEquals(60, CameraSelect.fps(rates, 120))
        assertEquals(15, CameraSelect.fps(rates, 1))
        assertEquals(30, CameraSelect.fps(listOf(60, 30, 15), 40))
        assertEquals(0, CameraSelect.fps(emptyList(), 30))
    }

    @Test
    fun `camera by id or by facing`() {
        val cams = listOf(
            cam("0", CameraFacing.CAMERA_FACING_BACK), cam("1", CameraFacing.CAMERA_FACING_FRONT),
            cam("2", CameraFacing.CAMERA_FACING_BACK), cam("3", CameraFacing.CAMERA_FACING_FRONT),
        )
        assertEquals("0", CameraSelect.camera(cams, "", CameraFacing.CAMERA_FACING_UNSPECIFIED)?.id)
        assertEquals("0", CameraSelect.camera(cams, "", CameraFacing.CAMERA_FACING_BACK)?.id)
        assertEquals("1", CameraSelect.camera(cams, "", CameraFacing.CAMERA_FACING_FRONT)?.id)
        assertEquals("2", CameraSelect.camera(cams, "2", CameraFacing.CAMERA_FACING_FRONT)?.id)
        assertNull(CameraSelect.camera(cams, "9", CameraFacing.CAMERA_FACING_BACK))
        assertNull(CameraSelect.camera(cams, "", CameraFacing.CAMERA_FACING_EXTERNAL))
        assertNull(CameraSelect.camera(emptyList(), "", CameraFacing.CAMERA_FACING_UNSPECIFIED))
    }

    @Test
    fun `zoom and bitrate are clamped`() {
        assertEquals(1f, CameraSelect.zoom(0f, 8f))
        assertEquals(1f, CameraSelect.zoom(0.5f, 8f))
        assertEquals(1f, CameraSelect.zoom(Float.NaN, 8f))
        assertEquals(2.5f, CameraSelect.zoom(2.5f, 8f))
        assertEquals(8f, CameraSelect.zoom(20f, 8f))
        assertEquals(1f, CameraSelect.zoom(3f, 1f))
        assertEquals(4_000_000, CameraSelect.bitrate(0))
        assertEquals(100_000, CameraSelect.bitrate(5))
        assertEquals(50_000_000, CameraSelect.bitrate(Int.MAX_VALUE))
        assertEquals(2_000_000, CameraSelect.bitrate(2_000_000))
    }

    @Test
    fun `error codes map to the reasons of the protocol`() {
        // CameraDevice.StateCallback.ERROR_*
        assertEquals("camera_disconnected", CameraSelect.reasonForDeviceError(1)) // CAMERA_IN_USE
        assertEquals("camera_disconnected", CameraSelect.reasonForDeviceError(2)) // MAX_CAMERAS_IN_USE
        assertEquals("camera_disabled", CameraSelect.reasonForDeviceError(3)) // CAMERA_DISABLED
        assertEquals("camera_error", CameraSelect.reasonForDeviceError(4)) // CAMERA_DEVICE
        assertEquals("camera_error", CameraSelect.reasonForDeviceError(5)) // CAMERA_SERVICE
        assertEquals("camera_error", CameraSelect.reasonForDeviceError(99))
        // CameraAccessException
        assertEquals("camera_disabled", CameraSelect.reasonForAccessError(1)) // CAMERA_DISABLED
        assertEquals("camera_disconnected", CameraSelect.reasonForAccessError(2)) // CAMERA_DISCONNECTED
        assertEquals("camera_error", CameraSelect.reasonForAccessError(3)) // CAMERA_ERROR
        assertEquals("camera_disconnected", CameraSelect.reasonForAccessError(4)) // CAMERA_IN_USE
        assertEquals("camera_disconnected", CameraSelect.reasonForAccessError(5)) // MAX_CAMERAS_IN_USE
        assertEquals("camera_error", CameraSelect.reasonForAccessError(0))
    }

    @Test
    fun `camera connection framing matches the mirror records`() {
        val meta = CameraMeta(
            codec = VideoCodec.VIDEO_CODEC_H264, width = 1280, height = 720, fps = 30,
            device_camera = "1", facing = CameraFacing.CAMERA_FACING_FRONT, sensor_orientation = 270,
        )
        val record = ShellProtocol.encodeRecord(ShellProtocol.KIND_META, CameraMeta.ADAPTER.encode(meta))
        val data = byteArrayOf(0, 0, 0, 1, 0x65, 1, 2, 3)
        val packet = ByteArray(ShellProtocol.RECORD_HEADER + ShellProtocol.VIDEO_HEADER + data.size)
        ShellProtocol.putVideoHeader(packet, 0, 123_456_789L, ShellProtocol.FLAG_KEY_FRAME, data.size)
        System.arraycopy(data, 0, packet, ShellProtocol.RECORD_HEADER + ShellProtocol.VIDEO_HEADER, data.size)

        val input = ByteArrayInputStream(record + packet)
        val first = ShellProtocol.readRecord(input)
        assertEquals(ShellProtocol.KIND_META, first.kind)
        assertEquals(meta, CameraMeta.ADAPTER.decode(first.payload))
        val second = ShellProtocol.readRecord(input)
        assertEquals(ShellProtocol.KIND_VIDEO, second.kind)
        assertEquals(ShellProtocol.VIDEO_HEADER + data.size, second.payload.size)
        var pts = 0L
        for (i in 0 until 8) pts = (pts shl 8) or (second.payload[i].toLong() and 0xff)
        assertEquals(123_456_789L, pts)
        assertEquals(ShellProtocol.FLAG_KEY_FRAME, second.payload[8].toInt())
        assertArrayEquals(data, second.payload.copyOfRange(9, second.payload.size))
    }

    @Test
    fun `camera messages travel in the envelope`() {
        val start = CameraStart(request_id = "r", camera_id = "c1", facing = CameraFacing.CAMERA_FACING_FRONT, width = 1280, height = 720, fps = 30, zoom = 2f)
        val frame = ShellProtocol.encodeFrame(ShellEnvelope(camera_start = start))
        assertEquals(start, ShellProtocol.readFrame(ByteArrayInputStream(frame)).camera_start)
    }
}
