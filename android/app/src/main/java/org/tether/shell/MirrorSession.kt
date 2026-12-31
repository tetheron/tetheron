// SPDX-License-Identifier: GPL-3.0-or-later
// Encoder settings and the restart-on-change loop follow scrcpy's SurfaceEncoder
// (Apache-2.0); own implementation.
package org.tether.shell

import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.net.LocalSocket
import android.os.Bundle
import android.os.Looper
import android.os.SystemClock
import android.view.Surface
import org.tether.proto.v1.InputEvent
import org.tether.proto.v1.MirrorMeta
import org.tether.proto.v1.MirrorStart
import org.tether.proto.v1.VideoCodec
import java.io.EOFException
import java.io.IOException
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/**
 * One mirror: a MediaCodec H.264 surface encoder fed by a [CaptureTarget] (the main display
 * or an app's own display), written to its own connection as kind/length records, and the
 * input events read back from the same connection and injected into that display.
 *
 * The encoder is torn down and rebuilt whenever the display's size or rotation changes
 * (or `max_size` / the app display's size is reconfigured); each run starts with
 * MirrorMeta, then the codec config, then a key frame.
 */
internal class MirrorSession(
    val id: String,
    private val socket: LocalSocket,
    start: MirrorStart,
    val target: CaptureTarget,
    private val input: InputInjector,
    /** Called once, from whichever thread ended the mirror. */
    private val onEnded: (MirrorSession, String) -> Unit,
) {
    /** Set once the daemon was told the mirror started; only then is MirrorEnded owed. */
    @Volatile var announced = false

    @Volatile private var bitrate = if (start.bitrate > 0) start.bitrate else DEFAULT_BITRATE
    @Volatile private var maxSize = start.max_size
    private val maxFps = start.max_fps

    private val out = socket.outputStream
    private val ended = AtomicBoolean(false)
    @Volatile private var stopped = false
    @Volatile private var resetRequested = false
    @Volatile private var keyFrameDeadline = 0L
    @Volatile private var codec: MediaCodec? = null
    @Volatile private var currentDisplay: DisplayState? = null
    @Volatile private var geometry: FrameGeometry? = null

    private val firstRun = CompletableFuture<String>()
    private var packet = ByteArray(256 * 1024)
    private var sentFrame = false
    private val watcher = DisplayWatcher(::onDisplayChanged)
    @Volatile private var targetEnd: String? = null
    private var lastTargetPoll = 0L
    private var watcherRegistered = false
    private var lastPoll = 0L

    /** Window-listener deliveries seen; logged at the end as evidence the listener works on this build. */
    @Volatile private var displayEvents = 0

    private class SocketGone(cause: IOException) : Exception(cause)

    /** Starts the threads and waits for the first encoder run. Returns "" or a ShellResult error. */
    fun start(): String {
        watcherRegistered = target.followsDisplay && watcher.register()
        Thread(::encodeLoop, "mirror-encoder").start()
        Thread(::inputLoop, "mirror-input").apply { isDaemon = true }.start()
        return try {
            firstRun.get(START_TIMEOUT_MS, TimeUnit.MILLISECONDS)
        } catch (e: Exception) {
            end("encoder_error")
            "encoder_error: start timed out"
        }
    }

    fun stop() = end("stopped")

    /** A new-display mirror got a new size: the next encoder run resizes the display. */
    fun restart() {
        resetRequested = true
    }

    fun configure(newBitrate: Int, newMaxSize: Int, keyFrame: Boolean) {
        if (newBitrate > 0 && newBitrate != bitrate) {
            bitrate = newBitrate
            setParameter { putInt(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, newBitrate) }
        }
        if (newMaxSize > 0 && newMaxSize != maxSize) {
            maxSize = newMaxSize
            resetRequested = true // a new run starts with config + key frame anyway
        } else if (keyFrame) {
            // The encoder only honours a sync request on the next frame it gets, and a
            // still screen produces none after the repeat-frame budget is spent. If no key
            // frame shows up in time, restart the encoder, which always yields one.
            setParameter { putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0) }
            keyFrameDeadline = SystemClock.uptimeMillis() + KEY_FRAME_WAIT_MS
        }
    }

    private fun setParameter(fill: Bundle.() -> Unit) {
        try {
            codec?.setParameters(Bundle().apply(fill))
        } catch (e: Exception) {
            ShellLog.w("setParameters failed", e)
        }
    }

    private fun onDisplayChanged() {
        displayEvents++
        if (!target.followsDisplay) return
        val now = try {
            target.display()
        } catch (t: Throwable) {
            null
        } ?: return
        val current = currentDisplay ?: return
        if (now.width != current.width || now.height != current.height || now.rotation != current.rotation) {
            resetRequested = true
        }
    }

    private fun end(reason: String) {
        if (!ended.compareAndSet(false, true)) return
        stopped = true
        geometry = null
        if (watcherRegistered) watcher.unregister()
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
        input.reset()
        if (!firstRun.isDone) firstRun.complete(reason)
        onEnded(this, reason)
    }

    // ---- video -----------------------------------------------------------------------------

    private fun encodeLoop() {
        // Some vendor codecs deadlock when the thread that drives them has no looper.
        Looper.prepare()
        var reason = "stopped"
        var failures = 0
        var sizeCap = 0 // set after the encoder refused a size
        try {
            while (!stopped) {
                val display = target.display() ?: throw IllegalStateException("no display info")
                val cap = if (sizeCap > 0 && (maxSize == 0 || sizeCap < maxSize)) sizeCap else maxSize
                try {
                    encodeOnce(display, cap)
                    failures = 0
                    targetEnd?.let { reason = it }
                } catch (e: SocketGone) {
                    reason = "socket_closed"
                    break
                } catch (e: Exception) {
                    ShellLog.w("encoder run failed (${display.width}x${display.height}, cap $cap)", e)
                    if (!sentFrame) {
                        // Never produced a frame: the size is the usual suspect, step down.
                        val next = Geometry.nextLowerSize(Geometry.videoSize(display.width, display.height, cap))
                        if (next == 0) {
                            reason = "encoder_error"
                            break
                        }
                        sizeCap = next
                    } else if (++failures > 3) {
                        reason = "encoder_error"
                        break
                    } else {
                        Thread.sleep(50)
                    }
                }
            }
        } catch (t: Throwable) {
            ShellLog.e("mirror $id failed", t)
            reason = "encoder_error"
        }
        if (!firstRun.isDone) firstRun.complete(if (reason == "stopped") "internal: stopped during start" else reason)
        ShellLog.i(
            "mirror $id: encoder finished" + when {
                !target.followsDisplay -> ""
                watcherRegistered -> ", $displayEvents display events"
                else -> ", $displayEvents display polls"
            },
        )
        end(reason)
        try {
            target.release()
        } catch (t: Throwable) {
            ShellLog.w("mirror $id: display release failed", t)
        }
    }

    private fun encodeOnce(display: DisplayState, cap: Int) {
        resetRequested = false
        currentDisplay = display
        var encoder: MediaCodec? = null
        var surface: Surface? = null
        var attached = false
        try {
            encoder = MediaCodec.createEncoderByType(MIME)
            val caps = encoder.codecInfo.getCapabilitiesForType(MIME).videoCapabilities
                ?: throw IllegalStateException("the H.264 encoder reports no video capabilities")
            val size = Geometry.videoSize(display.width, display.height, cap, caps.widthAlignment, caps.heightAlignment)
            encoder.configure(format(size), null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            surface = encoder.createInputSurface()
            target.attach(surface, size)
            attached = true
            encoder.start()
            codec = encoder

            val meta = MirrorMeta(
                codec = VideoCodec.VIDEO_CODEC_H264,
                width = size.width,
                height = size.height,
                rotation = display.rotation,
                display_id = target.displayId,
            )
            write(ShellProtocol.encodeRecord(ShellProtocol.KIND_META, MirrorMeta.ADAPTER.encode(meta)))
            // An app display always has the encoded size, whatever was asked for.
            geometry = FrameGeometry(size, if (target.followsDisplay) display.size else size)
            if (!firstRun.isDone) {
                ShellLog.i(
                    "mirror $id: ${encoder.name} ${size.width}x${size.height} from ${display.width}x${display.height} " +
                        "rot ${display.rotation} display ${target.displayId}",
                )
                firstRun.complete("")
            }
            drain(encoder)
        } finally {
            geometry = null
            codec = null
            try {
                encoder?.stop()
            } catch (e: Exception) {
                // not started or already in error state
            }
            if (attached) target.detach()
            surface?.release()
            encoder?.release()
        }
    }

    private fun format(size: Size): MediaFormat = MediaFormat().apply {
        setString(MediaFormat.KEY_MIME, MIME)
        setInteger(MediaFormat.KEY_WIDTH, size.width)
        setInteger(MediaFormat.KEY_HEIGHT, size.height)
        setInteger(MediaFormat.KEY_BIT_RATE, bitrate)
        // Required by configure(); the real rate follows the display.
        setInteger(MediaFormat.KEY_FRAME_RATE, 60)
        setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
        setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED)
        setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 10)
        // Emit the last frame again when nothing changes; also what makes the first frame
        // of a still screen appear.
        setLong(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, 100_000)
        setInteger(MediaFormat.KEY_PRIORITY, 0) // real time
        setInteger(MediaFormat.KEY_LATENCY, 1)
        if (maxFps > 0) setFloat("max-fps-to-encoder", maxFps.toFloat())
    }

    private fun drain(encoder: MediaCodec) {
        val info = MediaCodec.BufferInfo()
        var eosAt = 0L
        while (true) {
            val now = SystemClock.uptimeMillis()
            if (eosAt == 0L) {
                val deadline = keyFrameDeadline
                if (deadline != 0L && now > deadline) {
                    keyFrameDeadline = 0
                    resetRequested = true
                }
                // Safety net when the window listener could not be registered.
                if (!watcherRegistered && now - lastPoll > 1_000) {
                    lastPoll = now
                    onDisplayChanged()
                }
                if (now - lastTargetPoll > 500) {
                    lastTargetPoll = now
                    val reason = target.poll()
                    if (reason != null) {
                        targetEnd = reason
                        stopped = true
                    }
                }
                if (stopped || resetRequested) {
                    encoder.signalEndOfInputStream()
                    eosAt = now
                }
            } else if (now - eosAt > 1_000) {
                return // the codec never delivered end-of-stream; tear down anyway
            }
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
                    if (key) keyFrameDeadline = 0
                    if (!config) sentFrame = true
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

    // ---- input -----------------------------------------------------------------------------

    private fun inputLoop() {
        try {
            val stream = socket.inputStream
            while (!stopped) {
                val record = ShellProtocol.readRecord(stream)
                if (record.kind != ShellProtocol.KIND_INPUT) continue
                val event = try {
                    InputEvent.ADAPTER.decode(record.payload)
                } catch (e: IOException) {
                    continue
                }
                input.handle(event, geometry)
            }
        } catch (e: EOFException) {
            end("socket_closed")
        } catch (e: IOException) {
            end("socket_closed")
        } catch (t: Throwable) {
            ShellLog.e("mirror $id input failed", t)
            end("socket_closed")
        }
    }

    private companion object {
        const val MIME = MediaFormat.MIMETYPE_VIDEO_AVC
        const val DEFAULT_BITRATE = 8_000_000
        const val START_TIMEOUT_MS = 10_000L
        const val KEY_FRAME_WAIT_MS = 300L
    }
}
