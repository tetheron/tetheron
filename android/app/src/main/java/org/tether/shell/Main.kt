// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.shell

import android.annotation.SuppressLint
import android.media.MediaCodecList
import android.media.MediaFormat
import android.graphics.PixelFormat
import android.media.ImageReader
import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.system.Os
import org.tether.android.BuildConfig
import org.tether.proto.v1.DisplayPower
import org.tether.proto.v1.MirrorConfigure
import org.tether.proto.v1.MirrorEnded
import org.tether.proto.v1.MirrorStart
import org.tether.proto.v1.ShellChannel
import org.tether.proto.v1.ShellClipboard
import org.tether.proto.v1.ShellConnect
import org.tether.proto.v1.ShellEnvelope
import org.tether.proto.v1.ShellHello
import org.tether.proto.v1.ShellResult
import org.tether.proto.v1.VideoCodec
import java.io.EOFException
import java.io.IOException
import java.io.OutputStream
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.system.exitProcess

/**
 * Entry point of the enhanced-tier shell helper (ADR-0017), started by the desktop as
 *
 *     adb shell CLASSPATH=<base.apk> app_process / org.tether.shell.Main tether_<nonce>
 *
 * with the one-time token as the first line of stdin. Runs as uid 2000 without an
 * Application, resources or the app's process; speaks proto/tether/v1/shell.proto over
 * the abstract socket named in args[0] (an `adb reverse` tunnel to the daemon).
 * Exits when stdin or the control connection closes.
 */
object Main {
    private const val EXIT_OK = 0
    private const val EXIT_CRASH = 1
    private const val EXIT_USAGE = 2
    private const val EXIT_CONNECT = 3

    @JvmStatic
    fun main(args: Array<String>) {
        Thread.setDefaultUncaughtExceptionHandler { thread, error ->
            ShellLog.e("uncaught exception on ${thread.name}", error)
            Runtime.getRuntime().halt(EXIT_CRASH)
        }
        val status = try {
            Helper().run(args)
        } catch (t: Throwable) {
            ShellLog.e("fatal", t)
            EXIT_CRASH
        }
        // Framework classes start non-daemon threads; returning from main is not enough.
        exitProcess(status)
    }

    @SuppressLint("PrivateApi", "DiscouragedPrivateApi")
    private class Helper {
        private lateinit var socketName: String
        private lateinit var token: String
        private lateinit var controlOut: OutputStream
        private val exiting = AtomicBoolean(false)

        private val requests = Executors.newSingleThreadExecutor { r -> Thread(r, "control-requests").apply { isDaemon = true } }
        private val grantsWorker = Executors.newSingleThreadExecutor { r -> Thread(r, "grants").apply { isDaemon = true } }
        private val timer = Executors.newSingleThreadScheduledExecutor { r -> Thread(r, "timer").apply { isDaemon = true } }

        private val abilities = LinkedHashSet<String>()
        private var clipboard: ClipboardBridge? = null
        private var grants: Grants? = null

        // Guarded by `this`.
        private var mirror: MirrorSession? = null
        private var mirrorWantsPanelOff = false
        private var panelForcedOff = false
        private var showTouchesSet = false
        private var awakeTicker: ScheduledFuture<*>? = null
        private val cleanUp = CleanUp.Child()

        fun run(args: Array<String>): Int {
            if (args.isEmpty() || !args[0].matches(Regex("[A-Za-z0-9_.-]{1,96}"))) {
                ShellLog.e("usage: Main <abstract socket name>, token on the first line of stdin")
                return EXIT_USAGE
            }
            socketName = args[0]
            token = readTokenLine()
            if (token.isEmpty()) {
                ShellLog.e("no token on stdin")
                return EXIT_USAGE
            }
            // A rooted adbd starts us as uid 0; system_server only accepts the
            // com.android.shell identity (and the clipboard) from uid 2000.
            if (Process.myUid() == 0) {
                try {
                    Os.setgid(Process.SHELL_UID)
                    Os.setuid(Process.SHELL_UID)
                } catch (e: Exception) {
                    ShellLog.w("cannot drop root", e)
                }
            }

            prepareMainLooper()
            Workarounds.apply()
            Thread(::watchStdin, "stdin").apply { isDaemon = true }.start()

            val control = try {
                connect(ShellChannel.SHELL_CHANNEL_CONTROL, "")
            } catch (e: IOException) {
                ShellLog.e("cannot connect to localabstract:$socketName", e)
                return EXIT_CONNECT
            }
            controlOut = control.outputStream
            val hello = probe()
            send(ShellEnvelope(hello = hello))
            ShellLog.i(
                "ready: sdk ${hello.sdk} ${hello.manufacturer} ${hello.model}, abilities ${hello.abilities}, " +
                    "display ${hello.display_width}x${hello.display_height} rot ${hello.display_rotation} dpi ${hello.display_dpi}" +
                    if (Workarounds.failed.isEmpty()) "" else ", failed workarounds ${Workarounds.failed}",
            )

            Thread({ readControl(control) }, "control-reader").apply { isDaemon = true }.start()
            Looper.loop()
            return EXIT_OK
        }

        /** Reads up to the first newline byte by byte, so nothing after it is swallowed. */
        private fun readTokenLine(): String {
            val sb = StringBuilder()
            while (sb.length < 256) {
                val b = try {
                    System.`in`.read()
                } catch (e: IOException) {
                    -1
                }
                if (b < 0 || b == '\n'.code) break
                if (b != '\r'.code) sb.append(b.toChar())
            }
            return sb.toString().trim()
        }

        /**
         * A main looper that can be quit: `Looper.prepareMainLooper()` would make it
         * non-quittable, so prepare a normal one and install it as `sMainLooper`.
         */
        private fun prepareMainLooper() {
            Looper.prepare()
            try {
                val field = Looper::class.java.getDeclaredField("sMainLooper")
                field.isAccessible = true
                field.set(null, Looper.myLooper())
            } catch (t: Throwable) {
                ShellLog.w("cannot install main looper", t)
            }
        }

        private fun watchStdin() {
            try {
                val buf = ByteArray(256)
                while (System.`in`.read(buf) >= 0) {
                    // Nothing is expected after the token; the daemon only holds the pipe open.
                }
            } catch (e: IOException) {
                // same as end of file
            }
            ShellLog.i("stdin closed")
            shutdown(EXIT_OK)
        }

        private fun connect(channel: ShellChannel, refId: String): LocalSocket {
            val socket = LocalSocket()
            try {
                socket.connect(LocalSocketAddress(socketName, LocalSocketAddress.Namespace.ABSTRACT))
                val first = ShellEnvelope(connect = ShellConnect(token = token, channel = channel, ref_id = refId))
                socket.outputStream.write(ShellProtocol.encodeFrame(first))
                return socket
            } catch (e: IOException) {
                try {
                    socket.close()
                } catch (ignored: IOException) {
                    // nothing to do
                }
                throw e
            }
        }

        private fun send(envelope: ShellEnvelope) {
            val frame = ShellProtocol.encodeFrame(envelope)
            try {
                synchronized(controlOut) {
                    controlOut.write(frame)
                    controlOut.flush()
                }
            } catch (e: IOException) {
                ShellLog.i("control connection lost")
                shutdown(EXIT_OK)
            }
        }

        private fun result(requestId: String, error: String = "") {
            if (requestId.isEmpty() && error.isEmpty()) return
            send(ShellEnvelope(result = ShellResult(request_id = requestId, ok = error.isEmpty(), error = error)))
        }

        // ---- probing ---------------------------------------------------------------------------

        /** Each ability is listed only when the real call behind it worked on this build. */
        private fun probe(): ShellHello {
            val context = try {
                FakeContext.get()
            } catch (t: Throwable) {
                ShellLog.w("no system context", t)
                null
            }
            val display = try {
                Displays.info(0)
            } catch (t: Throwable) {
                ShellLog.w("display info unavailable", t)
                null
            }
            if (display != null && probeMirror(display)) abilities += "mirror.main"

            if (context != null) {
                // Created on the main-looper thread on purpose (listener delivery).
                val bridge = try {
                    ClipboardBridge(context) { text ->
                        send(ShellEnvelope(clipboard = ShellClipboard(text = text, ts_ms = System.currentTimeMillis())))
                    }
                } catch (t: Throwable) {
                    ShellLog.w("clipboard manager unavailable", t)
                    null
                }
                if (bridge != null && bridge.probe()) {
                    clipboard = bridge
                    abilities += "clipboard"
                }
                if ("mirror.main" in abilities && InputInjector(null) {}.probe()) abilities += "mirror.input"
                val g = try {
                    Grants(context)
                } catch (t: Throwable) {
                    ShellLog.w("package manager unavailable", t)
                    null
                }
                if (g != null && g.probe()) {
                    grants = g
                    abilities += "grants"
                }
            }
            val panel = PanelPower.probe()
            if (panel != null) {
                abilities += "mirror.screen_off"
                ShellLog.i("panel power path: $panel")
            }
            // Fixed order, as listed in shell.proto.
            val ordered = listOf("mirror.main", "mirror.input", "mirror.screen_off", "clipboard", "grants")
                .filter { it in abilities }
            return ShellHello(
                protocol = ShellProtocol.VERSION,
                helper_version = BuildConfig.VERSION_CODE,
                sdk = Build.VERSION.SDK_INT,
                release = Build.VERSION.RELEASE.orEmpty(),
                manufacturer = Build.MANUFACTURER.orEmpty(),
                model = Build.MODEL.orEmpty(),
                abilities = ordered,
                display_width = display?.width ?: 0,
                display_height = display?.height ?: 0,
                display_rotation = display?.rotation ?: 0,
                display_dpi = display?.dpi ?: 0,
            )
        }

        /** An H.264 encoder exists and a mirror display of display 0 can actually be created. */
        private fun probeMirror(display: DisplayState): Boolean = try {
            val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, 1280, 720)
            if (MediaCodecList(MediaCodecList.REGULAR_CODECS).findEncoderForFormat(format) == null) {
                throw IllegalStateException("no H.264 encoder")
            }
            val reader = ImageReader.newInstance(64, 64, PixelFormat.RGBA_8888, 1)
            try {
                Displays.createMirror("tether-probe", 64, 64, 0, reader.surface).release()
            } finally {
                reader.close()
            }
            display.width > 0 && display.height > 0
        } catch (t: Throwable) {
            ShellLog.w("main-display mirroring unavailable", t)
            false
        }

        // ---- control channel -------------------------------------------------------------------

        private fun readControl(socket: LocalSocket) {
            try {
                val input = socket.inputStream
                while (true) {
                    val envelope = ShellProtocol.readFrame(input)
                    requests.execute {
                        try {
                            dispatch(envelope)
                        } catch (t: Throwable) {
                            // A feature that throws answers for itself where it can; never
                            // take the helper down for it.
                            ShellLog.e("request failed", t)
                        }
                    }
                }
            } catch (e: EOFException) {
                ShellLog.i("control connection closed")
            } catch (e: IOException) {
                ShellLog.i("control connection failed: ${e.message}")
            }
            shutdown(EXIT_OK)
        }

        private fun dispatch(envelope: ShellEnvelope) {
            when {
                envelope.mirror_start != null -> mirrorStart(envelope.mirror_start)
                envelope.mirror_configure != null -> mirrorConfigure(envelope.mirror_configure)
                envelope.mirror_stop != null -> currentMirror(envelope.mirror_stop.mirror_id)?.stop()
                envelope.clipboard_watch != null -> clipboard?.watch(envelope.clipboard_watch.on)
                envelope.clipboard != null -> clipboard?.set(envelope.clipboard.text)
                envelope.grant_request != null -> {
                    val request = envelope.grant_request
                    val handler = grants
                    if (handler == null) {
                        result(request.request_id, "unsupported")
                    } else {
                        // Dozens of process launches when applying; keep the control channel free.
                        grantsWorker.execute {
                            try {
                                send(ShellEnvelope(grant_result = handler.handle(request)))
                            } catch (t: Throwable) {
                                ShellLog.e("grant request failed", t)
                                result(request.request_id, "internal: ${ShellLog.describe(t)}")
                            }
                        }
                    }
                }
                envelope.display_power != null -> displayPower(envelope.display_power)
                // M4.2 and later: answered so the daemon does not wait.
                envelope.start_app != null -> result(envelope.start_app.request_id, "unsupported")
                else -> {} // unknown messages are ignored
            }
        }

        @Synchronized
        private fun currentMirror(id: String): MirrorSession? = mirror?.takeIf { it.id == id }

        private fun mirrorStart(start: MirrorStart) {
            val error = when {
                start.mirror_id.isEmpty() -> "bad_request: mirror_id"
                start.new_display != null -> "unsupported"
                "mirror.main" !in abilities -> "unsupported"
                start.codec != VideoCodec.VIDEO_CODEC_UNSPECIFIED && start.codec != VideoCodec.VIDEO_CODEC_H264 ->
                    "unsupported: codec"
                synchronized(this) { mirror != null } -> "busy"
                else -> ""
            }
            if (error.isNotEmpty()) {
                result(start.request_id, error)
                return
            }
            val socket = try {
                connect(ShellChannel.SHELL_CHANNEL_MIRROR, start.mirror_id)
            } catch (e: IOException) {
                result(start.request_id, "internal: mirror connection: ${e.message}")
                return
            }
            val injector = InputInjector(clipboard, ::onWakeKey)
            val session = MirrorSession(start.mirror_id, socket, start, injector, ::onMirrorEnded)
            synchronized(this) { mirror = session }
            val failure = session.start()
            if (failure.isNotEmpty()) {
                // onMirrorEnded already cleared the slot; the daemon gets the result only.
                result(start.request_id, if (failure.contains("encoder") || failure.contains(':')) failure else "encoder_error: $failure")
                return
            }
            synchronized(this) {
                if (mirror === session) {
                    if (start.screen_off && "mirror.screen_off" in abilities) {
                        mirrorWantsPanelOff = true
                        setPanel(false)
                    }
                    if (start.stay_awake) startAwakeTicker()
                    if (start.show_touches) setShowTouches(true)
                }
            }
            result(start.request_id)
            synchronized(this) { session.announced = true }
        }

        private fun mirrorConfigure(configure: MirrorConfigure) {
            val session = currentMirror(configure.mirror_id) ?: return
            session.configure(configure.bitrate, configure.max_size, configure.request_keyframe)
            if (configure.has_screen_off && "mirror.screen_off" in abilities) {
                synchronized(this) {
                    mirrorWantsPanelOff = configure.screen_off
                    setPanel(!configure.screen_off)
                }
            }
        }

        private fun onMirrorEnded(session: MirrorSession, reason: String) {
            val notify: Boolean
            synchronized(this) {
                if (mirror !== session) return
                mirror = null
                notify = session.announced
                awakeTicker?.cancel(false)
                awakeTicker = null
                if (mirrorWantsPanelOff) {
                    mirrorWantsPanelOff = false
                    setPanel(true)
                }
                if (showTouchesSet) setShowTouches(false)
            }
            ShellLog.i("mirror ${session.id} ended: $reason")
            if (notify && !exiting.get()) {
                send(ShellEnvelope(mirror_ended = MirrorEnded(mirror_id = session.id, reason = reason)))
            }
        }

        private fun displayPower(request: DisplayPower) {
            if ("mirror.screen_off" !in abilities) {
                result(request.request_id, "unsupported")
                return
            }
            val ok = synchronized(this) {
                if (request.on) mirrorWantsPanelOff = false
                setPanel(request.on)
            }
            result(request.request_id, if (ok) "" else "internal: display power")
        }

        /** Caller holds the lock. Tells the cleanup process first, so a kill in between is covered. */
        private fun setPanel(on: Boolean): Boolean {
            if (on && !panelForcedOff) return true
            if (!on) {
                panelForcedOff = true
                cleanUp.update(pendingMask())
            }
            val path = PanelPower.set(on)
            if (on && path != null) {
                panelForcedOff = false
                cleanUp.update(pendingMask())
            } else if (!on && path == null) {
                panelForcedOff = false
                cleanUp.update(pendingMask())
            }
            return path != null
        }

        private fun pendingMask(): Int =
            (if (panelForcedOff) CleanUp.RESTORE_PANEL else 0) or (if (showTouchesSet) CleanUp.RESTORE_SHOW_TOUCHES else 0)

        /** Caller holds the lock. Only touches the setting when it was off, and puts it back. */
        private fun setShowTouches(on: Boolean) {
            if (on) {
                val current = Exec.run(listOf("settings", "get", "system", "show_touches")).output.trim()
                if (current == "1") return
                showTouchesSet = true
                cleanUp.update(pendingMask())
                Exec.run(listOf("settings", "put", "system", "show_touches", "1"))
            } else {
                Exec.run(listOf("settings", "put", "system", "show_touches", "0"))
                showTouchesSet = false
                cleanUp.update(pendingMask())
            }
        }

        /**
         * `stay_awake`: poke user activity on display 0 so the screen timeout never fires
         * (works on battery, unlike stay_on_while_plugged_in). Does not wake a sleeping device.
         */
        private fun startAwakeTicker() {
            awakeTicker?.cancel(false)
            awakeTicker = timer.scheduleAtFixedRate({
                try {
                    Power.userActivity(0)
                } catch (t: Throwable) {
                    ShellLog.w("userActivity failed", t)
                    synchronized(this) {
                        awakeTicker?.cancel(false)
                        awakeTicker = null
                    }
                }
            }, 0, 4, TimeUnit.SECONDS)
        }

        /** An injected POWER/WAKEUP re-lights the panel; switch it off again shortly after. */
        private fun onWakeKey() {
            timer.schedule({
                synchronized(this) {
                    if (panelForcedOff && Power.isInteractive()) PanelPower.set(false)
                }
            }, 200, TimeUnit.MILLISECONDS)
        }

        // ---- exit --------------------------------------------------------------------------------

        private fun shutdown(status: Int) {
            if (!exiting.compareAndSet(false, true)) return
            // Whatever hangs below, the process ends.
            Thread {
                Thread.sleep(3_000)
                Runtime.getRuntime().halt(status)
            }.apply { isDaemon = true }.start()
            try {
                synchronized(this) { mirror }?.stop()
                synchronized(this) {
                    val mask = pendingMask()
                    if (mask != 0) CleanUp.restore(mask)
                    panelForcedOff = false
                    showTouchesSet = false
                }
                cleanUp.finish()
            } catch (t: Throwable) {
                ShellLog.w("cleanup failed", t)
            }
            Handler(Looper.getMainLooper()).post { Looper.myLooper()?.quitSafely() }
            exitProcess(status)
        }
    }
}
