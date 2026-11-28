// SPDX-License-Identifier: GPL-3.0-or-later
// Camera access from the shell uid follows scrcpy's CameraCapture (Apache-2.0);
// own implementation.
package org.tether.shell

import android.annotation.SuppressLint
import android.content.Context
import android.hardware.camera2.CameraAccessException
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CameraMetadata
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.CaptureResult
import android.hardware.camera2.TotalCaptureResult
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.media.MediaFormat
import android.net.LocalSocket
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.util.Range
import android.view.Surface
import org.tether.proto.v1.CameraFacing
import org.tether.proto.v1.CameraInfo
import org.tether.proto.v1.CameraMeta
import org.tether.proto.v1.CameraSize
import org.tether.proto.v1.VideoCodec
import java.io.IOException
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CountDownLatch
import java.util.concurrent.ExecutionException
import java.util.concurrent.Executor
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

/**
 * Camera2 as the shell uid (which holds android.permission.CAMERA): a `CameraManager`
 * from its hidden constructor on the fake context. On Android 16 reading the
 * characteristics goes through `ActivityManager`, which is why [FakeContext] patches that
 * manager's context.
 */
@SuppressLint("PrivateApi", "DiscouragedPrivateApi", "MissingPermission")
internal object Cameras {
    const val MIME = MediaFormat.MIMETYPE_VIDEO_AVC

    @Volatile private var manager: CameraManager? = null

    @Synchronized
    fun manager(context: Context): CameraManager = manager ?: run {
        val ctor = CameraManager::class.java.getDeclaredConstructor(Context::class.java)
        ctor.isAccessible = true
        ctor.newInstance(context).also { manager = it }
    }

    /** The camera list can be read (also when it is empty). */
    fun probe(context: Context): Boolean = try {
        val cameras = list(context)
        ShellLog.i("cameras: " + cameras.joinToString { "${it.id} ${it.facing.name.removePrefix("CAMERA_FACING_").lowercase()}" })
        true
    } catch (t: Throwable) {
        ShellLog.w("camera unavailable", t)
        false
    }

    /** Every camera whose characteristics can be read and that has a size an H.264 encoder takes. */
    fun list(context: Context): List<CameraDescription> {
        val manager = manager(context)
        val codecs = MediaCodecList(MediaCodecList.REGULAR_CODECS)
        return manager.cameraIdList.mapNotNull { id ->
            val c = manager.getCameraCharacteristics(id)
            val map = c.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
            val sizes = (map?.getOutputSizes(MediaCodec::class.java) ?: emptyArray())
                .map { Size(it.width, it.height) }
                .distinct()
                .filter { codecs.findEncoderForFormat(MediaFormat.createVideoFormat(MIME, it.width, it.height)) != null }
                .sortedByDescending { it.width.toLong() * it.height }
            if (sizes.isEmpty()) return@mapNotNull null
            val fps = (c.get(CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES) ?: emptyArray())
                .filter { it.lower == it.upper && it.lower > 0 }
                .map { it.lower }
                .distinct()
                .sorted()
            CameraDescription(
                id = id,
                facing = when (c.get(CameraCharacteristics.LENS_FACING)) {
                    CameraMetadata.LENS_FACING_FRONT -> CameraFacing.CAMERA_FACING_FRONT
                    CameraMetadata.LENS_FACING_BACK -> CameraFacing.CAMERA_FACING_BACK
                    CameraMetadata.LENS_FACING_EXTERNAL -> CameraFacing.CAMERA_FACING_EXTERNAL
                    else -> CameraFacing.CAMERA_FACING_UNSPECIFIED
                },
                sensorOrientation = c.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 0,
                sizes = sizes,
                fps = fps,
                torch = c.get(CameraCharacteristics.FLASH_INFO_AVAILABLE) == true,
                maxZoom = maxOf(1f, c.get(CameraCharacteristics.CONTROL_ZOOM_RATIO_RANGE)?.upper ?: 1f),
            )
        }
    }

    fun info(d: CameraDescription): CameraInfo = CameraInfo(
        id = d.id,
        facing = d.facing,
        sensor_orientation = d.sensorOrientation,
        sizes = d.sizes.map { CameraSize(width = it.width, height = it.height) },
        fps = d.fps,
        torch = d.torch,
        max_zoom = d.maxZoom,
    )

    /** Shell can open the camera from Android 12 on. */
    val supported: Boolean get() = Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
}

/**
 * One capture: camera -> MediaCodec input surface (H.264) -> the CAMERA connection as
 * records (kind 1 CameraMeta, kind 2 video packets, as on a MIRROR connection). No GL
 * stage: the encoder runs at a size the camera delivers, frames are as the sensor
 * produces them.
 *
 * [onEnded] is called once, from the capture thread, after the camera and the encoder
 * were released.
 */
@SuppressLint("MissingPermission")
internal class CameraSession(
    val id: String,
    private val socket: LocalSocket,
    private val manager: CameraManager,
    private val camera: CameraDescription,
    private val size: Size,
    private val fps: Int,
    bitrate: Int,
    torch: Boolean,
    zoom: Float,
    private val onEnded: (CameraSession, String) -> Unit,
) {
    /** Set once the daemon was told the capture started; only then is CameraEnded owed. */
    @Volatile var announced = false

    @Volatile private var bitrate = CameraSelect.bitrate(bitrate)
    @Volatile private var torch = torch && camera.torch
    @Volatile private var zoom = CameraSelect.zoom(zoom, camera.maxZoom)

    private val out = socket.outputStream
    private val endReason = AtomicReference<String?>(null)
    private val firstRun = CompletableFuture<String>()
    private val finished = CountDownLatch(1)
    @Volatile private var stopped = false
    @Volatile private var codec: MediaCodec? = null

    // Guarded by requestLock.
    private val requestLock = Any()
    private var device: CameraDevice? = null
    private var session: CameraCaptureSession? = null
    private var surface: Surface? = null
    private var handler: Handler? = null

    private class SocketGone(cause: IOException) : Exception(cause)
    private class CameraFailed(val reason: String, detail: String) : Exception(detail)

    /** True once something asked the capture to end; the camera may still be closing. */
    val ending: Boolean get() = endReason.get() != null

    /** Why the capture ends or ended; null while it runs. */
    val reason: String? get() = endReason.get()

    /** Starts the threads and waits until frames can flow. Returns "" or a ShellResult error. */
    fun start(): String {
        Thread(::run, "camera-encoder").start()
        Thread(::watchSocket, "camera-socket").apply { isDaemon = true }.start()
        return try {
            firstRun.get(START_TIMEOUT_MS, TimeUnit.MILLISECONDS)
        } catch (e: Exception) {
            finish(CameraSelect.REASON_CAMERA_ERROR)
            "${CameraSelect.REASON_CAMERA_ERROR}: start timed out"
        }
    }

    fun stop() = finish(CameraSelect.REASON_STOPPED)

    /** Waits for the camera and the encoder to be released. */
    fun awaitEnd(timeoutMs: Long): Boolean = finished.await(timeoutMs, TimeUnit.MILLISECONDS)

    fun configure(newBitrate: Int, hasTorch: Boolean, newTorch: Boolean, newZoom: Float, keyFrame: Boolean) {
        if (newBitrate > 0) {
            val value = CameraSelect.bitrate(newBitrate)
            if (value != bitrate) {
                bitrate = value
                setParameter { putInt(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, value) }
            }
        }
        var request = false
        if (hasTorch && camera.torch && newTorch != torch) {
            torch = newTorch
            request = true
        }
        if (newZoom > 0f) {
            val value = CameraSelect.zoom(newZoom, camera.maxZoom)
            if (value != zoom) {
                zoom = value
                request = true
            }
        }
        if (request) {
            try {
                applyRequest()
            } catch (t: Throwable) {
                ShellLog.w("camera $id: request change failed", t)
            }
        }
        // The camera delivers frames all the time, so the next one becomes the key frame.
        if (keyFrame) setParameter { putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0) }
    }

    private fun setParameter(fill: Bundle.() -> Unit) {
        try {
            codec?.setParameters(Bundle().apply(fill))
        } catch (e: Exception) {
            ShellLog.w("camera $id: setParameters failed", e)
        }
    }

    /** First reason wins. Only asks for the end; the capture thread releases and reports. */
    private fun finish(reason: String) {
        if (!endReason.compareAndSet(null, reason)) return
        stopped = true
        try {
            socket.shutdownInput()
        } catch (e: IOException) {
            // already closed
        }
        try {
            socket.close()
        } catch (e: IOException) {
            // already closed
        }
    }

    /** The desktop sends nothing on this connection; a read that returns means it closed it. */
    private fun watchSocket() {
        try {
            val input = socket.inputStream
            val buf = ByteArray(64)
            while (input.read(buf) >= 0) {
                // ignore
            }
        } catch (e: IOException) {
            // closed
        }
        finish(CameraSelect.REASON_SOCKET_CLOSED)
    }

    private fun run() {
        // Some vendor codecs deadlock when the thread that drives them has no looper.
        Looper.prepare()
        val thread = HandlerThread("camera-callbacks").apply { start() }
        val callbacks = Handler(thread.looper)
        var encoder: MediaCodec? = null
        var input: Surface? = null
        try {
            encoder = MediaCodec.createEncoderByType(Cameras.MIME)
            encoder.configure(format(), null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            input = encoder.createInputSurface()
            encoder.start()
            codec = encoder

            val opened = camera { open(callbacks) }
            synchronized(requestLock) {
                device = opened
                surface = input
                handler = callbacks
            }
            val captureSession = camera { createSession(opened, input, callbacks) }
            synchronized(requestLock) { session = captureSession }
            camera { applyRequest() }

            val meta = CameraMeta(
                codec = VideoCodec.VIDEO_CODEC_H264,
                width = size.width,
                height = size.height,
                fps = fps,
                device_camera = camera.id,
                facing = camera.facing,
                sensor_orientation = camera.sensorOrientation,
            )
            write(ShellProtocol.encodeRecord(ShellProtocol.KIND_META, CameraMeta.ADAPTER.encode(meta)))
            ShellLog.i(
                "camera $id: device ${camera.id} ${size.width}x${size.height} at $fps fps, ${encoder.name}, $bitrate bit/s" +
                    (if (torch) ", torch" else "") + (if (zoom != 1f) ", zoom $zoom" else ""),
            )
            firstRun.complete("")
            drain(encoder)
        } catch (e: SocketGone) {
            finish(CameraSelect.REASON_SOCKET_CLOSED)
        } catch (e: CameraFailed) {
            ShellLog.w("camera $id: ${e.reason}: ${e.message}")
            finish(e.reason)
            if (!firstRun.isDone) firstRun.complete("${e.reason}: ${e.message}")
        } catch (t: Throwable) {
            ShellLog.w("camera $id: encoder failed", t)
            finish(CameraSelect.REASON_ENCODER_ERROR)
            if (!firstRun.isDone) firstRun.complete("${CameraSelect.REASON_ENCODER_ERROR}: ${ShellLog.describe(t)}")
        } finally {
            // The camera first: that is what the phone shows the privacy indicator for.
            val (oldSession, oldDevice) = synchronized(requestLock) {
                val pair = session to device
                session = null
                device = null
                surface = null
                handler = null
                pair
            }
            quietly { oldSession?.close() }
            quietly { oldDevice?.close() }
            codec = null
            quietly { encoder?.stop() }
            quietly { input?.release() }
            quietly { encoder?.release() }
            thread.quitSafely()
        }
        val reason = endReason.get() ?: CameraSelect.REASON_STOPPED
        if (!firstRun.isDone) firstRun.complete("internal: $reason during start")
        finish(reason)
        try {
            onEnded(this, reason)
        } finally {
            finished.countDown()
        }
    }

    private inline fun quietly(block: () -> Unit) {
        try {
            block()
        } catch (t: Throwable) {
            // not started, already closed or in an error state
        }
    }

    /** Runs a camera step; whatever it throws becomes a [CameraFailed] with the right reason. */
    private inline fun <T> camera(step: () -> T): T = try {
        step()
    } catch (e: CameraFailed) {
        throw e
    } catch (e: CameraAccessException) {
        throw CameraFailed(CameraSelect.reasonForAccessError(e.reason), ShellLog.describe(e))
    } catch (t: Throwable) {
        // A reason set by a callback (disconnected, disabled) explains the failure better.
        throw CameraFailed(endReason.get()?.takeIf { it.startsWith("camera_") } ?: CameraSelect.REASON_CAMERA_ERROR, ShellLog.describe(t))
    }

    private fun open(callbacks: Handler): CameraDevice {
        val future = CompletableFuture<CameraDevice>()
        manager.openCamera(
            camera.id,
            object : CameraDevice.StateCallback() {
                override fun onOpened(device: CameraDevice) {
                    if (!future.complete(device)) device.close()
                }

                override fun onDisconnected(device: CameraDevice) {
                    ShellLog.i("camera $id: disconnected")
                    future.completeExceptionally(CameraFailed(CameraSelect.REASON_DISCONNECTED, "disconnected while opening"))
                    finish(CameraSelect.REASON_DISCONNECTED)
                }

                override fun onError(device: CameraDevice, error: Int) {
                    val reason = CameraSelect.reasonForDeviceError(error)
                    ShellLog.w("camera $id: device error $error")
                    future.completeExceptionally(CameraFailed(reason, "device error $error"))
                    finish(reason)
                }
            },
            callbacks,
        )
        return await(future, "open")
    }

    private fun createSession(device: CameraDevice, target: Surface, callbacks: Handler): CameraCaptureSession {
        val future = CompletableFuture<CameraCaptureSession>()
        val executor = Executor { callbacks.post(it) }
        device.createCaptureSession(
            SessionConfiguration(
                SessionConfiguration.SESSION_REGULAR,
                listOf(OutputConfiguration(target)),
                executor,
                object : CameraCaptureSession.StateCallback() {
                    override fun onConfigured(session: CameraCaptureSession) {
                        future.complete(session)
                    }

                    override fun onConfigureFailed(session: CameraCaptureSession) {
                        future.completeExceptionally(
                            CameraFailed(CameraSelect.REASON_CAMERA_ERROR, "session for ${size.width}x${size.height} refused"),
                        )
                    }
                },
            ),
        )
        return await(future, "session")
    }

    private fun <T> await(future: CompletableFuture<T>, what: String): T = try {
        future.get(STEP_TIMEOUT_MS, TimeUnit.MILLISECONDS)
    } catch (e: ExecutionException) {
        throw e.cause ?: e
    } catch (e: java.util.concurrent.TimeoutException) {
        throw CameraFailed(CameraSelect.REASON_CAMERA_ERROR, "$what timed out")
    }

    /** (Re)sends the repeating request with the current rate, torch and zoom. */
    private fun applyRequest() {
        synchronized(requestLock) {
            val device = device ?: return
            val session = session ?: return
            val target = surface ?: return
            val builder = device.createCaptureRequest(CameraDevice.TEMPLATE_RECORD)
            builder.addTarget(target)
            if (fps > 0) builder.set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, Range(fps, fps))
            if (camera.torch) {
                builder.set(
                    CaptureRequest.FLASH_MODE,
                    if (torch) CameraMetadata.FLASH_MODE_TORCH else CameraMetadata.FLASH_MODE_OFF,
                )
            }
            if (camera.maxZoom > 1f) builder.set(CaptureRequest.CONTROL_ZOOM_RATIO, zoom)
            // The first result of every (re)sent request is logged: what the camera really applied.
            val report = object : CameraCaptureSession.CaptureCallback() {
                private var logged = false

                override fun onCaptureCompleted(session: CameraCaptureSession, request: CaptureRequest, result: TotalCaptureResult) {
                    if (logged) return
                    logged = true
                    ShellLog.i(
                        "camera $id: applied fps ${result.get(CaptureResult.CONTROL_AE_TARGET_FPS_RANGE)}, " +
                            "flash mode ${result.get(CaptureResult.FLASH_MODE)} state ${result.get(CaptureResult.FLASH_STATE)}, " +
                            "zoom ${result.get(CaptureResult.CONTROL_ZOOM_RATIO)}",
                    )
                }
            }
            session.setRepeatingRequest(builder.build(), report, handler)
        }
    }

    private fun format(): MediaFormat = MediaFormat().apply {
        setString(MediaFormat.KEY_MIME, Cameras.MIME)
        setInteger(MediaFormat.KEY_WIDTH, size.width)
        setInteger(MediaFormat.KEY_HEIGHT, size.height)
        setInteger(MediaFormat.KEY_BIT_RATE, bitrate)
        setInteger(MediaFormat.KEY_FRAME_RATE, if (fps > 0) fps else CameraSelect.DEFAULT_FPS)
        setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
        setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED)
        setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, I_FRAME_INTERVAL_S)
        setInteger(MediaFormat.KEY_PRIORITY, 0) // real time
        setInteger(MediaFormat.KEY_LATENCY, 1)
    }

    private fun drain(encoder: MediaCodec) {
        val info = MediaCodec.BufferInfo()
        var packet = ByteArray(256 * 1024)
        while (!stopped) {
            val index = encoder.dequeueOutputBuffer(info, 100_000)
            if (index < 0) continue
            try {
                if (info.size > 0 && !stopped) {
                    val buffer = encoder.getOutputBuffer(index) ?: continue
                    val config = info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0
                    val key = info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0
                    var flags = 0
                    if (config) flags = flags or ShellProtocol.FLAG_CONFIG
                    if (key) flags = flags or ShellProtocol.FLAG_KEY_FRAME
                    val total = ShellProtocol.RECORD_HEADER + ShellProtocol.VIDEO_HEADER + info.size
                    if (packet.size < total) packet = ByteArray(total + total / 2)
                    ShellProtocol.putVideoHeader(packet, 0, if (config) 0 else info.presentationTimeUs, flags, info.size)
                    buffer.position(info.offset)
                    buffer.get(packet, ShellProtocol.RECORD_HEADER + ShellProtocol.VIDEO_HEADER, info.size)
                    write(packet, total)
                }
            } finally {
                encoder.releaseOutputBuffer(index, false)
            }
            if (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) return
        }
    }

    private fun write(bytes: ByteArray, length: Int = bytes.size) {
        try {
            out.write(bytes, 0, length)
        } catch (e: IOException) {
            throw SocketGone(e)
        }
    }

    private companion object {
        const val START_TIMEOUT_MS = 12_000L
        const val STEP_TIMEOUT_MS = 5_000L
        const val I_FRAME_INTERVAL_S = 2
    }
}
