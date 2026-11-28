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
import org.tether.proto.v1.AudioEnded
import org.tether.proto.v1.AudioSource
import org.tether.proto.v1.AudioStart
import org.tether.proto.v1.CameraConfigure
import org.tether.proto.v1.CameraEnded
import org.tether.proto.v1.CameraList
import org.tether.proto.v1.CameraListRequest
import org.tether.proto.v1.CameraStart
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
import org.tether.proto.v1.StartApp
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
 *
 * An optional second argument `only=<name>[,<name>]` (test tools) limits start-up probing
 * to the named groups: `mirror`, `clipboard`, `grants`, `display`, `apps`, `audio`,
 * `panel`, `camera`. Groups that are not probed are not offered.
 */
object Main {
    private const val EXIT_OK = 0
    private const val EXIT_CRASH = 1
    private const val EXIT_USAGE = 2
    private const val EXIT_CONNECT = 3

    private const val MAX_MIRRORS = 8
    private val DISPLAY_SIDES = Geometry.MIN_DISPLAY_SIDE..Geometry.MAX_DISPLAY_SIDE

    /** Order in which AUDIO_SOURCE_UNSPECIFIED picks, and in which the sources are probed. */
    private val AUDIO_ORDER = listOf(
        AudioSource.AUDIO_SOURCE_OUTPUT, AudioSource.AUDIO_SOURCE_PLAYBACK, AudioSource.AUDIO_SOURCE_PLAYBACK_DUP,
    )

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

        private var context: FakeContext? = null

        /** Probe groups to run; null = all (see the class comment of [Main]). */
        private var probeOnly: Set<String>? = null
        private var canWatchTasks = false

        // Guarded by `this`.
        private val mirrors = LinkedHashMap<String, MirrorSession>()
        private val panelOffWanted = HashSet<String>() // mirror ids
        private val awakeWanted = HashSet<String>()
        private val touchesWanted = HashSet<String>()
        private var audio: AudioSession? = null
        private var camera: CameraSession? = null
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
            if (args.size > 1 && args[1].startsWith("only=")) {
                probeOnly = args[1].removePrefix("only=").split(',').filter { it.isNotEmpty() }.toSet()
            }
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
        private fun wanted(group: String): Boolean = probeOnly?.contains(group) ?: true

        private fun probe(): ShellHello {
            val context = try {
                FakeContext.get()
            } catch (t: Throwable) {
                ShellLog.w("no system context", t)
                null
            }
            this.context = context
            val display = try {
                Displays.info(0)
            } catch (t: Throwable) {
                ShellLog.w("display info unavailable", t)
                null
            }
            if (wanted("mirror") && display != null && probeMirror(display)) abilities += "mirror.main"

            if (context != null) {
                // Created on the main-looper thread on purpose (listener delivery).
                val bridge = if (!wanted("clipboard")) null else try {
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
                if ("mirror.main" in abilities && InputInjector({ 0 }, null) {}.probe()) abilities += "mirror.input"
                val g = if (!wanted("grants")) null else try {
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
            if (context != null && display != null) {
                if (wanted("display") && probeNewDisplay()) abilities += "display.new"
                if (wanted("apps") && probeAppStart()) abilities += "apps.start"
                if (!wanted("audio")) {
                    // not probed
                } else if (AudioSources.hasOpusEncoder()) {
                    for (source in AUDIO_ORDER) {
                        if (AudioSources.probe(context, source)) abilities += AudioSources.ability(source)!!
                    }
                } else {
                    ShellLog.w("no Opus encoder, audio capture unavailable")
                }
            }
            if (context != null && wanted("camera") && Cameras.supported && Cameras.probe(context)) abilities += "camera"
            val panel = if (wanted("panel")) PanelPower.probe() else null
            if (panel != null) {
                abilities += "mirror.screen_off"
                ShellLog.i("panel power path: $panel")
            }
            // Fixed order, as listed in shell.proto.
            val ordered = listOf(
                "mirror.main", "mirror.input", "mirror.screen_off", "clipboard", "grants",
                "display.new", "apps.start", "audio.output", "audio.playback", "audio.playback_dup", "camera",
            ).filter { it in abilities }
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

        /**
         * A real display with the flag set app mirrors use (trusted, own focus, ...), created
         * and removed again; also finds out whether its tasks can be listed, which is what
         * `app_closed` rests on.
         */
        private fun probeNewDisplay(): Boolean = try {
            val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, 1280, 720)
            if (MediaCodecList(MediaCodecList.REGULAR_CODECS).findEncoderForFormat(format) == null) {
                throw IllegalStateException("no H.264 encoder")
            }
            val reader = ImageReader.newInstance(64, 64, PixelFormat.RGBA_8888, 1)
            try {
                val display = AppDisplays.create("tether-probe", 64, 64, 160, reader.surface)
                try {
                    val id = display.display.displayId
                    if (id <= 0) throw IllegalStateException("display id $id")
                    canWatchTasks = try {
                        Tasks.onDisplay(id)
                        true
                    } catch (t: Throwable) {
                        ShellLog.w("tasks of a display cannot be listed, app_closed will not be reported", t)
                        false
                    }
                } finally {
                    display.release()
                }
            } finally {
                reader.close()
            }
            true
        } catch (t: Throwable) {
            ShellLog.w("new virtual displays unavailable", t)
            false
        }

        /** Launch intents resolve as the shell identity (the start itself cannot be tried without starting something). */
        private fun probeAppStart(): Boolean = try {
            Apps.launchIntent("com.android.settings") != null || Apps.launchIntent(GrantTable.PACKAGE) != null
        } catch (t: Throwable) {
            ShellLog.w("app start unavailable", t)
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
                envelope.mirror_stop != null -> mirrorById(envelope.mirror_stop.mirror_id)?.stop()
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
                envelope.start_app != null -> startApp(envelope.start_app)
                envelope.audio_start != null -> audioStart(envelope.audio_start)
                envelope.audio_stop != null -> synchronized(this) { audio?.takeIf { it.id == envelope.audio_stop.audio_id } }?.stop()
                envelope.camera_list_request != null -> cameraList(envelope.camera_list_request)
                envelope.camera_start != null -> cameraStart(envelope.camera_start)
                envelope.camera_configure != null -> cameraConfigure(envelope.camera_configure)
                envelope.camera_stop != null -> synchronized(this) { camera?.takeIf { it.id == envelope.camera_stop.camera_id } }?.stop()
                else -> {} // unknown messages are ignored
            }
        }

        @Synchronized
        private fun mirrorById(id: String): MirrorSession? = mirrors[id]

        private fun mirrorStart(start: MirrorStart) {
            val newDisplay = start.new_display
            val isApp = newDisplay != null
            val error = when {
                start.mirror_id.isEmpty() -> "bad_request: mirror_id"
                synchronized(this) { mirrors.containsKey(start.mirror_id) } -> "bad_request: mirror_id in use"
                isApp && "display.new" !in abilities -> "unsupported"
                !isApp && "mirror.main" !in abilities -> "unsupported"
                isApp && (newDisplay!!.width !in DISPLAY_SIDES || newDisplay.height !in DISPLAY_SIDES) ->
                    "bad_request: new_display size"
                start.start_package.isNotEmpty() && !Apps.PACKAGE_NAME.matches(start.start_package) ->
                    "bad_request: start_package"
                start.codec != VideoCodec.VIDEO_CODEC_UNSPECIFIED && start.codec != VideoCodec.VIDEO_CODEC_H264 ->
                    "unsupported: codec"
                // One mirror of the phone's own screen; app displays up to a sane number.
                !isApp && synchronized(this) { mirrors.values.any { it.target is MainDisplayTarget } } -> "busy"
                synchronized(this) { mirrors.size >= MAX_MIRRORS } -> "busy"
                else -> ""
            }
            if (error.isNotEmpty()) {
                result(start.request_id, error)
                return
            }
            val target: CaptureTarget = if (isApp) {
                val dpi = if (newDisplay!!.dpi > 0) {
                    newDisplay.dpi.coerceIn(Geometry.MIN_DPI, Geometry.MAX_DPI)
                } else {
                    val main = try {
                        Displays.info(0)
                    } catch (t: Throwable) {
                        null
                    }
                    Geometry.deriveDpi(newDisplay.width, newDisplay.height, main?.width ?: 0, main?.height ?: 0, main?.dpi ?: 0)
                }
                AppDisplayTarget("tether:${start.mirror_id}", newDisplay.width, newDisplay.height, dpi, canWatchTasks)
            } else {
                MainDisplayTarget()
            }
            val socket = try {
                connect(ShellChannel.SHELL_CHANNEL_MIRROR, start.mirror_id)
            } catch (e: IOException) {
                result(start.request_id, "internal: mirror connection: ${e.message}")
                return
            }
            val injector = InputInjector({ target.displayId }, clipboard, ::onWakeKey)
            val session = MirrorSession(start.mirror_id, socket, start, target, injector, ::onMirrorEnded)
            synchronized(this) { mirrors[start.mirror_id] = session }
            var failure = session.start()
            if (failure.isNotEmpty()) {
                // onMirrorEnded already cleared the slot; the daemon gets the result only.
                if (!failure.contains("encoder") && !failure.contains(':')) failure = "encoder_error: $failure"
                result(start.request_id, failure)
                return
            }
            if (start.start_package.isNotEmpty()) {
                failure = launch(start.start_package, target.displayId, verify = target is AppDisplayTarget)
                if (failure.isNotEmpty() && target is AppDisplayTarget) {
                    session.stop()
                    result(start.request_id, failure)
                    return
                }
                (target as? AppDisplayTarget)?.markLaunched()
            }
            if (target is AppDisplayTarget) ShellLog.i("mirror ${start.mirror_id}: display ${target.displayId}, ime ${target.imePolicy}")
            synchronized(this) {
                if (mirrors[start.mirror_id] === session) {
                    if (start.screen_off && "mirror.screen_off" in abilities) {
                        panelOffWanted += session.id
                        setPanel(false)
                    }
                    if (start.stay_awake) {
                        awakeWanted += session.id
                        startAwakeTicker()
                    }
                    if (start.show_touches) {
                        touchesWanted += session.id
                        if (!showTouchesSet) setShowTouches(true)
                    }
                }
            }
            result(start.request_id)
            synchronized(this) { session.announced = true }
        }

        /**
         * Starts [packageName] on a display. With [verify] (app displays) it also makes sure
         * a task really arrived there: an app that already runs on another display is
         * normally moved by the start itself; if not, its task is moved explicitly.
         */
        private fun launch(packageName: String, displayId: Int, verify: Boolean): String {
            if ("apps.start" !in abilities) return "unsupported: apps.start"
            val error = Apps.start(packageName, displayId)
            if (error.isNotEmpty() || !verify || !canWatchTasks) return error
            if (waitForTask(displayId, 2_500)) return ""
            val elsewhere = try {
                Tasks.all().firstOrNull { it.displayId != displayId && packageName in it.packages && it.children > 0 }
            } catch (t: Throwable) {
                null
            }
            if (elsewhere != null) {
                ShellLog.i("moving task ${elsewhere.taskId} of $packageName from display ${elsewhere.displayId} to $displayId")
                try {
                    Tasks.moveToDisplay(elsewhere.taskId, displayId)
                } catch (t: Throwable) {
                    ShellLog.w("moveRootTaskToDisplay failed", t)
                }
                if (waitForTask(displayId, 2_000)) return ""
            }
            return "internal: $packageName did not appear on display $displayId"
        }

        private fun waitForTask(displayId: Int, timeoutMs: Long): Boolean {
            val deadline = System.nanoTime() + timeoutMs * 1_000_000
            while (System.nanoTime() < deadline) {
                val there = try {
                    Tasks.onDisplay(displayId).any { it.children > 0 }
                } catch (t: Throwable) {
                    return true // cannot tell; do not fail the start for it
                }
                if (there) return true
                Thread.sleep(100)
            }
            return false
        }

        private fun startApp(request: StartApp) {
            if ("apps.start" !in abilities) {
                result(request.request_id, "unsupported")
                return
            }
            val target = synchronized(this) {
                mirrors.values.map { it.target }.filterIsInstance<AppDisplayTarget>().firstOrNull { it.displayId == request.display_id }
            }
            val exists = request.display_id == 0 || target != null || try {
                Displays.info(request.display_id) != null
            } catch (t: Throwable) {
                false
            }
            if (!exists) {
                result(request.request_id, "not_found: display ${request.display_id}")
                return
            }
            val error = launch(request.package_, request.display_id, verify = target != null)
            if (error.isEmpty()) target?.markLaunched()
            result(request.request_id, error)
        }

        private fun mirrorConfigure(configure: MirrorConfigure) {
            val session = mirrorById(configure.mirror_id) ?: return
            session.configure(configure.bitrate, configure.max_size, configure.request_keyframe)
            val resize = configure.resize
            val target = session.target
            if (resize != null && target is AppDisplayTarget &&
                resize.width in DISPLAY_SIDES && resize.height in DISPLAY_SIDES
            ) {
                // dpi 0 keeps the density: a bigger window shows more of the app, it does not zoom.
                target.resize(resize.width, resize.height, if (resize.dpi > 0) resize.dpi.coerceIn(Geometry.MIN_DPI, Geometry.MAX_DPI) else 0)
                session.restart()
            }
            if (configure.has_screen_off && "mirror.screen_off" in abilities) {
                synchronized(this) {
                    if (configure.screen_off) panelOffWanted += session.id else panelOffWanted -= session.id
                    setPanel(panelOffWanted.isEmpty())
                }
            }
        }

        private fun onMirrorEnded(session: MirrorSession, reason: String) {
            val notify: Boolean
            synchronized(this) {
                if (mirrors[session.id] !== session) return
                mirrors.remove(session.id)
                notify = session.announced
                awakeWanted -= session.id
                if (awakeWanted.isEmpty()) {
                    awakeTicker?.cancel(false)
                    awakeTicker = null
                }
                // Restored when the last mirror that asked for it is gone.
                if (panelOffWanted.remove(session.id) && panelOffWanted.isEmpty()) setPanel(true)
                if (touchesWanted.remove(session.id) && touchesWanted.isEmpty() && showTouchesSet) setShowTouches(false)
            }
            ShellLog.i("mirror ${session.id} ended: $reason")
            if (notify && !exiting.get()) {
                send(ShellEnvelope(mirror_ended = MirrorEnded(mirror_id = session.id, reason = reason)))
            }
        }

        // ---- audio -------------------------------------------------------------------------------

        private fun audioStart(start: AudioStart) {
            val ctx = context
            val source = if (start.source == AudioSource.AUDIO_SOURCE_UNSPECIFIED) {
                AUDIO_ORDER.firstOrNull { AudioSources.ability(it) in abilities }
            } else {
                start.source.takeIf { AudioSources.ability(it) in abilities }
            }
            val error = when {
                start.audio_id.isEmpty() -> "bad_request: audio_id"
                source == null || ctx == null -> "unsupported"
                synchronized(this) { audio != null } -> "busy"
                else -> ""
            }
            if (error.isNotEmpty()) {
                result(start.request_id, error)
                return
            }
            val socket = try {
                connect(ShellChannel.SHELL_CHANNEL_AUDIO, start.audio_id)
            } catch (e: IOException) {
                result(start.request_id, "internal: audio connection: ${e.message}")
                return
            }
            val session = AudioSession(start.audio_id, socket, ctx!!, source!!, start.bitrate, ::onAudioEnded)
            synchronized(this) { audio = session }
            val failure = session.start()
            if (failure.isNotEmpty()) {
                result(start.request_id, failure)
                return
            }
            result(start.request_id)
            session.announced = true
        }

        private fun onAudioEnded(session: AudioSession, reason: String) {
            synchronized(this) {
                if (audio !== session) return
                audio = null
            }
            ShellLog.i("audio ${session.id} ended: $reason")
            if (session.announced && !exiting.get()) {
                send(ShellEnvelope(audio_ended = AudioEnded(audio_id = session.id, reason = reason)))
            }
        }

        // ---- camera ------------------------------------------------------------------------------

        private fun cameraList(request: CameraListRequest) {
            val ctx = context
            if ("camera" !in abilities || ctx == null) {
                result(request.request_id, "unsupported")
                return
            }
            val cameras = try {
                Cameras.list(ctx)
            } catch (t: Throwable) {
                ShellLog.w("camera list failed", t)
                result(request.request_id, "internal: camera list: ${ShellLog.describe(t)}")
                return
            }
            send(ShellEnvelope(camera_list = CameraList(request_id = request.request_id, cameras = cameras.map(Cameras::info))))
        }

        private fun cameraStart(start: CameraStart) {
            val ctx = context
            var error = when {
                start.camera_id.isEmpty() -> "bad_request: camera_id"
                "camera" !in abilities || ctx == null -> "unsupported"
                start.codec != VideoCodec.VIDEO_CODEC_UNSPECIFIED && start.codec != VideoCodec.VIDEO_CODEC_H264 ->
                    "unsupported: codec"
                else -> ""
            }
            if (error.isEmpty()) {
                // A capture that was just stopped may still be closing its camera; a stop
                // followed directly by a start (camera switch) waits for that.
                val running = synchronized(this) { camera }
                if (running != null && !(running.ending && running.awaitEnd(3_000))) error = "busy"
            }
            var chosen: CameraDescription? = null
            var size: Size? = null
            if (error.isEmpty()) {
                try {
                    chosen = CameraSelect.camera(Cameras.list(ctx!!), start.device_camera, start.facing)
                    size = chosen?.let { CameraSelect.size(it.sizes, start.width, start.height) }
                    if (chosen == null || size == null) error = "not_found: camera"
                } catch (t: Throwable) {
                    ShellLog.w("camera list failed", t)
                    error = "${CameraSelect.REASON_CAMERA_ERROR}: ${ShellLog.describe(t)}"
                }
            }
            if (error.isNotEmpty()) {
                result(start.request_id, error)
                return
            }
            val socket = try {
                connect(ShellChannel.SHELL_CHANNEL_CAMERA, start.camera_id)
            } catch (e: IOException) {
                result(start.request_id, "internal: camera connection: ${e.message}")
                return
            }
            val session = CameraSession(
                start.camera_id, socket, Cameras.manager(ctx!!), chosen!!, size!!,
                CameraSelect.fps(chosen.fps, start.fps), start.bitrate, start.torch, start.zoom, ::onCameraEnded,
            )
            synchronized(this) { camera = session }
            val failure = session.start()
            if (failure.isNotEmpty()) {
                result(start.request_id, failure)
                return
            }
            // Under the lock, so a capture that ends right now reports after the result.
            synchronized(this) {
                result(start.request_id)
                session.announced = true
                if (camera !== session) {
                    // Ended between the start and here; onCameraEnded did not report it.
                    send(ShellEnvelope(camera_ended = CameraEnded(camera_id = session.id, reason = session.reason ?: CameraSelect.REASON_STOPPED)))
                }
            }
        }

        private fun cameraConfigure(configure: CameraConfigure) {
            val session = synchronized(this) { camera?.takeIf { it.id == configure.camera_id } } ?: return
            session.configure(configure.bitrate, configure.has_torch, configure.torch, configure.zoom, configure.request_keyframe)
        }

        private fun onCameraEnded(session: CameraSession, reason: String) {
            val notify: Boolean
            synchronized(this) {
                if (camera !== session) return
                camera = null
                notify = session.announced
            }
            ShellLog.i("camera ${session.id} ended: $reason")
            if (notify && !exiting.get()) {
                send(ShellEnvelope(camera_ended = CameraEnded(camera_id = session.id, reason = reason)))
            }
        }

        private fun displayPower(request: DisplayPower) {
            if ("mirror.screen_off" !in abilities) {
                result(request.request_id, "unsupported")
                return
            }
            val ok = synchronized(this) {
                if (request.on) panelOffWanted.clear()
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
                synchronized(this) { mirrors.values.toList() }.forEach { it.stop() }
                synchronized(this) { audio }?.stop()
                val cam = synchronized(this) { camera }
                cam?.stop()
                // Let the capture thread hand the speaker back and the displays go; process
                // death would do both as well, this is just the tidy order.
                Thread.sleep(150)
                // cameraserver closes the camera of a dead client too; this is the tidy order.
                cam?.awaitEnd(1_500)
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
