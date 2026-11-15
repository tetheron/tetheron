// SPDX-License-Identifier: GPL-3.0-or-later
// Capture set-up follows scrcpy's AudioDirectCapture / AudioPlaybackCapture (Apache-2.0);
// own implementation.
package org.tether.shell

import android.annotation.SuppressLint
import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.MediaCodec
import android.media.MediaCodecList
import android.media.MediaFormat
import android.net.LocalSocket
import android.os.Process
import org.tether.proto.v1.AudioMeta
import org.tether.proto.v1.AudioSource
import java.io.IOException
import java.nio.ByteBuffer
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/**
 * How the phone's playback is obtained as the shell uid (which holds RECORD_AUDIO,
 * CAPTURE_AUDIO_OUTPUT and MODIFY_AUDIO_ROUTING):
 *
 * - OUTPUT: an AudioRecord on `REMOTE_SUBMIX`. The whole mix; the phone's speaker goes
 *   silent while it records.
 * - PLAYBACK / PLAYBACK_DUP: a dynamic audio policy (hidden `android.media.audiopolicy`)
 *   with a loop-back mix; `LOOP_BACK` takes the matched playback away from the phone,
 *   `LOOP_BACK | RENDER` duplicates it. Apps that opt out of playback capture are missing.
 *
 * Both are undone by releasing the record / unregistering the policy; audioserver also
 * does that by itself when this process dies (the policy and the record are tied to our
 * binder), so a killed helper does not leave the phone silent.
 */
@SuppressLint("PrivateApi", "DiscouragedPrivateApi", "BlockedPrivateApi", "MissingPermission")
internal object AudioSources {
    const val SAMPLE_RATE = 48_000
    const val CHANNELS = 2
    const val FRAME_BYTES = CHANNELS * 2

    private const val REMOTE_SUBMIX = 8 // MediaRecorder.AudioSource.REMOTE_SUBMIX
    private const val MIX_ROLE_PLAYERS = 0
    private const val RULE_MATCH_ATTRIBUTE_USAGE = 1
    private const val RULE_MATCH_UID = 4
    private const val ROUTE_FLAG_RENDER = 1
    private const val ROUTE_FLAG_LOOP_BACK = 2

    /**
     * What a playback capture takes: media, games, navigation, assistant, UI sounds and
     * untagged streams. Ringtones, alarms, notification sounds and call audio stay on the
     * phone on purpose: with the silent variant they would otherwise ring on a PC that may
     * be muted (a missed alarm), and a VoIP call would lose its earpiece.
     */
    private val USAGES = intArrayOf(
        AudioAttributes.USAGE_MEDIA,
        AudioAttributes.USAGE_GAME,
        AudioAttributes.USAGE_UNKNOWN,
        AudioAttributes.USAGE_ASSISTANCE_NAVIGATION_GUIDANCE,
        AudioAttributes.USAGE_ASSISTANCE_SONIFICATION,
        AudioAttributes.USAGE_ASSISTANCE_ACCESSIBILITY,
        AudioAttributes.USAGE_ASSISTANT,
    )

    /** A capture and what has to be undone after it. */
    class Capture(val record: AudioRecord, private val policy: Any?) {
        fun release() {
            try {
                if (record.recordingState == AudioRecord.RECORDSTATE_RECORDING) record.stop()
            } catch (t: Throwable) {
                // already stopped
            }
            try {
                record.release()
            } catch (t: Throwable) {
                // nothing to do
            }
            if (policy != null) unregister(policy)
        }
    }

    val format: AudioFormat = AudioFormat.Builder()
        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
        .setSampleRate(SAMPLE_RATE)
        .setChannelMask(AudioFormat.CHANNEL_IN_STEREO)
        .build()

    fun ability(source: AudioSource): String? = when (source) {
        AudioSource.AUDIO_SOURCE_OUTPUT -> "audio.output"
        AudioSource.AUDIO_SOURCE_PLAYBACK -> "audio.playback"
        AudioSource.AUDIO_SOURCE_PLAYBACK_DUP -> "audio.playback_dup"
        else -> null
    }

    fun hasOpusEncoder(): Boolean = try {
        val f = MediaFormat.createAudioFormat(MediaFormat.MIMETYPE_AUDIO_OPUS, SAMPLE_RATE, CHANNELS)
        MediaCodecList(MediaCodecList.REGULAR_CODECS).findEncoderForFormat(f) != null
    } catch (t: Throwable) {
        false
    }

    fun open(context: Context, source: AudioSource): Capture = when (source) {
        AudioSource.AUDIO_SOURCE_OUTPUT -> Capture(submixRecord(context), null)
        AudioSource.AUDIO_SOURCE_PLAYBACK -> policyCapture(context, duplicate = false, probe = false)
        AudioSource.AUDIO_SOURCE_PLAYBACK_DUP -> policyCapture(context, duplicate = true, probe = false)
        else -> throw IllegalArgumentException("no source")
    }

    /**
     * Builds the real capture object for [source] and releases it without recording.
     * The policy probes match only playback of our own uid (nothing plays as shell), so
     * registering them does not interrupt music that is playing on the phone; the calls and
     * permissions exercised are the same as for the real rule.
     */
    fun probe(context: Context, source: AudioSource): Boolean = try {
        val capture = when (source) {
            AudioSource.AUDIO_SOURCE_OUTPUT -> Capture(submixRecord(context), null)
            AudioSource.AUDIO_SOURCE_PLAYBACK -> policyCapture(context, duplicate = false, probe = true)
            AudioSource.AUDIO_SOURCE_PLAYBACK_DUP -> policyCapture(context, duplicate = true, probe = true)
            else -> throw IllegalArgumentException("no source")
        }
        val ok = capture.record.state == AudioRecord.STATE_INITIALIZED
        capture.release()
        ok
    } catch (t: Throwable) {
        ShellLog.w("audio source $source unavailable", t)
        false
    }

    private fun submixRecord(context: Context): AudioRecord {
        val min = AudioRecord.getMinBufferSize(SAMPLE_RATE, AudioFormat.CHANNEL_IN_STEREO, AudioFormat.ENCODING_PCM_16BIT)
        // setContext is what makes the attribution uid 2000 / com.android.shell.
        return AudioRecord.Builder()
            .setContext(context)
            .setAudioSource(REMOTE_SUBMIX)
            .setAudioFormat(format)
            .setBufferSizeInBytes(8 * maxOf(min, 4096))
            .build()
    }

    private fun policyCapture(context: Context, duplicate: Boolean, probe: Boolean): Capture {
        val ruleBuilderClass = Class.forName("android.media.audiopolicy.AudioMixingRule\$Builder")
        val ruleBuilder = ruleBuilderClass.getConstructor().newInstance()
        ruleBuilderClass.getMethod("setTargetMixRole", Int::class.javaPrimitiveType).invoke(ruleBuilder, MIX_ROLE_PLAYERS)
        val addMixRule = ruleBuilderClass.getMethod("addMixRule", Int::class.javaPrimitiveType, Any::class.java)
        if (probe) {
            addMixRule.invoke(ruleBuilder, RULE_MATCH_UID, Process.myUid())
        } else {
            for (usage in USAGES) {
                addMixRule.invoke(ruleBuilder, RULE_MATCH_ATTRIBUTE_USAGE, AudioAttributes.Builder().setUsage(usage).build())
            }
        }
        val rule = ruleBuilderClass.getMethod("build").invoke(ruleBuilder)

        val mixBuilderClass = Class.forName("android.media.audiopolicy.AudioMix\$Builder")
        val mixBuilder = mixBuilderClass.getConstructor(rule.javaClass).newInstance(rule)
        mixBuilderClass.getMethod("setFormat", AudioFormat::class.java).invoke(mixBuilder, format)
        val flags = if (duplicate) ROUTE_FLAG_LOOP_BACK or ROUTE_FLAG_RENDER else ROUTE_FLAG_LOOP_BACK
        mixBuilderClass.getMethod("setRouteFlags", Int::class.javaPrimitiveType).invoke(mixBuilder, flags)
        val mix = mixBuilderClass.getMethod("build").invoke(mixBuilder)

        val policyBuilderClass = Class.forName("android.media.audiopolicy.AudioPolicy\$Builder")
        val policyBuilder = policyBuilderClass.getConstructor(Context::class.java).newInstance(context)
        policyBuilderClass.getMethod("addMix", mix.javaClass).invoke(policyBuilder, mix)
        val policy = policyBuilderClass.getMethod("build").invoke(policyBuilder)

        val register = AudioManager::class.java.getDeclaredMethod("registerAudioPolicyStatic", policy.javaClass)
        register.isAccessible = true
        val status = register.invoke(null, policy) as Int
        if (status != 0) throw IllegalStateException("registerAudioPolicy returned $status")
        try {
            val record = policy.javaClass.getMethod("createAudioRecordSink", mix.javaClass).invoke(policy, mix) as AudioRecord
            return Capture(record, policy)
        } catch (t: Throwable) {
            unregister(policy)
            throw t
        }
    }

    private fun unregister(policy: Any) {
        for (name in listOf("unregisterAudioPolicyStatic", "unregisterAudioPolicyAsyncStatic")) {
            try {
                val method = AudioManager::class.java.getDeclaredMethod(name, policy.javaClass)
                method.isAccessible = true
                method.invoke(null, policy)
                return
            } catch (e: NoSuchMethodException) {
                continue
            } catch (t: Throwable) {
                ShellLog.w("$name failed", t)
            }
        }
        ShellLog.w("audio policy could not be unregistered; it ends with this process")
    }
}

/**
 * One capture: AudioRecord → Opus (MediaCodec) → the AUDIO connection as records
 * (kind 1 AudioMeta, kind 2 packets, the first one the OpusHead with flag bit 0).
 */
internal class AudioSession(
    val id: String,
    private val socket: LocalSocket,
    private val context: Context,
    private val source: AudioSource,
    bitrate: Int,
    private val onEnded: (AudioSession, String) -> Unit,
) {
    private val bitrate = if (bitrate > 0) bitrate.coerceIn(6_000, 510_000) else DEFAULT_BITRATE
    private val out = socket.outputStream
    private val ended = AtomicBoolean(false)
    private val firstRun = CompletableFuture<String>()
    @Volatile private var stopped = false
    @Volatile var announced = false
    @Volatile private var capture: AudioSources.Capture? = null

    private class SocketGone(cause: IOException) : Exception(cause)
    private class CaptureFailed(message: String) : Exception(message)

    /** Returns "" or a ShellResult error. */
    fun start(): String {
        Thread(::run, "audio-$id").start()
        Thread(::watchSocket, "audio-socket").apply { isDaemon = true }.start()
        return try {
            firstRun.get(8, TimeUnit.SECONDS)
        } catch (e: Exception) {
            end("capture_error")
            "internal: audio start timed out"
        }
    }

    fun stop() = end("stopped")

    private fun end(reason: String) {
        if (!ended.compareAndSet(false, true)) return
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
        if (!firstRun.isDone) firstRun.complete(reason)
        onEnded(this, reason)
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
        end("socket_closed")
    }

    private fun run() {
        var reason = "stopped"
        var codec: MediaCodec? = null
        try {
            val opened = try {
                AudioSources.open(context, source)
            } catch (t: Throwable) {
                throw CaptureFailed(ShellLog.describe(t))
            }
            capture = opened
            val record = opened.record
            if (record.state != AudioRecord.STATE_INITIALIZED) throw CaptureFailed("AudioRecord not initialised")

            codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_AUDIO_OPUS)
            val format = MediaFormat.createAudioFormat(
                MediaFormat.MIMETYPE_AUDIO_OPUS, AudioSources.SAMPLE_RATE, AudioSources.CHANNELS,
            )
            format.setInteger(MediaFormat.KEY_BIT_RATE, bitrate)
            codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            codec.start()
            try {
                record.startRecording()
            } catch (t: Throwable) {
                throw CaptureFailed(ShellLog.describe(t))
            }
            if (record.recordingState != AudioRecord.RECORDSTATE_RECORDING) throw CaptureFailed("recording did not start")

            val meta = AudioMeta(codec = "opus", sample_rate = AudioSources.SAMPLE_RATE, channels = AudioSources.CHANNELS, source = source)
            write(ShellProtocol.encodeRecord(ShellProtocol.KIND_META, AudioMeta.ADAPTER.encode(meta)))
            ShellLog.i("audio $id: $source, ${codec.name}, $bitrate bit/s")
            firstRun.complete("")
            pump(record, codec)
        } catch (e: SocketGone) {
            reason = "socket_closed"
        } catch (e: CaptureFailed) {
            ShellLog.w("audio $id: capture failed: ${e.message}")
            reason = "capture_error"
            if (!firstRun.isDone) firstRun.complete("internal: capture: ${e.message}")
        } catch (t: Throwable) {
            ShellLog.w("audio $id: encoder failed", t)
            reason = "encoder_error"
            if (!firstRun.isDone) firstRun.complete("encoder_error: ${ShellLog.describe(t)}")
        } finally {
            // Give the phone its speaker back before anything else.
            capture?.release()
            capture = null
            try {
                codec?.stop()
            } catch (t: Throwable) {
                // not started
            }
            codec?.release()
        }
        if (!firstRun.isDone) firstRun.complete("internal: stopped during start")
        end(reason)
    }

    private fun pump(record: AudioRecord, codec: MediaCodec) {
        val info = MediaCodec.BufferInfo()
        var packet = ByteArray(4096)
        var frames = 0L
        var sentConfig = false
        val startUs = System.nanoTime() / 1000
        while (!stopped) {
            val inIndex = codec.dequeueInputBuffer(10_000)
            if (inIndex >= 0) {
                val buffer: ByteBuffer = codec.getInputBuffer(inIndex) ?: throw IllegalStateException("no input buffer")
                // 20 ms per read keeps latency low; the encoder regroups into Opus frames itself.
                val want = minOf(buffer.capacity(), READ_FRAMES * AudioSources.FRAME_BYTES)
                buffer.clear()
                val n = record.read(buffer, want)
                if (n < 0) {
                    codec.queueInputBuffer(inIndex, 0, 0, 0, 0)
                    throw CaptureFailed("AudioRecord.read returned $n")
                }
                val pts = startUs + frames * 1_000_000L / AudioSources.SAMPLE_RATE
                frames += n / AudioSources.FRAME_BYTES
                codec.queueInputBuffer(inIndex, 0, n, pts, 0)
            }
            while (true) {
                val outIndex = codec.dequeueOutputBuffer(info, 0)
                if (outIndex < 0) break
                try {
                    val buffer = codec.getOutputBuffer(outIndex)
                    if (buffer != null && info.size > 0) {
                        val config = info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0
                        var data = ByteArray(info.size)
                        buffer.position(info.offset)
                        buffer.get(data)
                        if (config) {
                            // Only the identification header travels; pre-skip/pre-roll blocks are dropped.
                            val head = if (sentConfig) null else OpusConfig.extractHead(data)
                            if (head == null) continue
                            data = head
                            sentConfig = true
                        }
                        val total = ShellProtocol.RECORD_HEADER + ShellProtocol.VIDEO_HEADER + data.size
                        if (packet.size < total) packet = ByteArray(total * 2)
                        ShellProtocol.putAudioHeader(
                            packet, 0, if (config) 0 else info.presentationTimeUs,
                            if (config) ShellProtocol.FLAG_CONFIG else 0, data.size,
                        )
                        System.arraycopy(data, 0, packet, ShellProtocol.RECORD_HEADER + ShellProtocol.VIDEO_HEADER, data.size)
                        write(packet, total)
                    }
                } finally {
                    codec.releaseOutputBuffer(outIndex, false)
                }
            }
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
        const val DEFAULT_BITRATE = 128_000
        const val READ_FRAMES = 960
    }
}
