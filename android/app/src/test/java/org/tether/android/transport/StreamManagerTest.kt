// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.tether.proto.v1.Envelope
import org.tether.proto.v1.StreamOpen
import org.tether.proto.v1.StreamPurpose
import org.tether.proto.v1.TransferCancel
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.io.OutputStream
import java.io.PipedInputStream
import java.io.PipedOutputStream
import java.net.InetSocketAddress
import java.util.concurrent.atomic.AtomicBoolean

class StreamManagerTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    /** In-memory transport: what we "receive" comes from [inbound]; what we send lands in [outbound]. */
    private class MemoryTransport(private val inbound: InputStream, private val outbound: OutputStream) : ByteTransport {
        val closed = AtomicBoolean(false)
        override val input: InputStream get() = inbound
        override val output: OutputStream get() = outbound
        override val remoteAddress: InetSocketAddress? = null
        override val isClosed: Boolean get() = closed.get()
        override fun setReadTimeout(ms: Int) {}
        override fun shutdownOutput() { outbound.close() }
        override fun close() { closed.set(true) }
    }

    private class MemorySink : StreamSink {
        val bytes = ByteArrayOutputStream()
        val done = CompletableDeferred<String>() // "ok" or the failure reason
        var progressCalls = 0
        override fun open(open: StreamOpen): OutputStream = bytes
        override fun progress(bytes: Long, total: Long) { progressCalls++ }
        override fun complete() { done.complete("ok") }
        override fun fail(reason: String) { done.complete(reason) }
    }

    private fun inboundConnection(payload: ByteArray) =
        Connection(MemoryTransport(ByteArrayInputStream(payload), ByteArrayOutputStream()), outbound = false, peerFingerprint = PEER, peerCertificate = null)

    private fun manager(orphanHoldMs: Long = 10_000, dialer: suspend (String) -> Connection = { error("no dialer") }) =
        StreamManager(scope, engine = { null }, dialer = dialer, orphanHoldMs = orphanHoldMs)

    @After
    fun tearDown() = scope.cancel()

    @Test
    fun `StreamOpen frame matches the protocol test vector`() {
        val env = Envelope(
            seq = 1,
            stream_open = StreamOpen(purpose = StreamPurpose.STREAM_PURPOSE_FILE, ref_id = "t1", index = 0, size = 5, name = "a.txt"),
        )
        val expected = "08 01 e2 03 0f 08 01 12 02 74 31 20 05 2a 05 61 2e 74 78 74".split(" ").map { it.toInt(16).toByte() }.toByteArray()
        assertArrayEquals(expected, Envelope.ADAPTER.encode(env))
        val framed = Framing.encode(env)
        assertArrayEquals(byteArrayOf(0, 0, 0, 0x14), framed.copyOf(4))
        assertEquals(env, Framing.decode(framed))
    }

    @Test
    fun `control frame first, then the stream`() = runBlocking {
        val m = manager()
        val payload = ByteArray(200_000) { (it % 251).toByte() }
        val sink = MemorySink()
        m.expect(PEER, "req1", 0, payload.size.toLong(), sink)
        m.onInbound(PEER, StreamOpen(purpose = StreamPurpose.STREAM_PURPOSE_FILE, ref_id = "req1", index = 0, size = payload.size.toLong()), inboundConnection(payload))
        assertEquals("ok", withTimeout(5_000) { sink.done.await() })
        assertArrayEquals(payload, sink.bytes.toByteArray())
        assertTrue("progress reported at least at the end", sink.progressCalls >= 1)
    }

    @Test
    fun `stream first is parked until the control frame registers a sink`() = runBlocking {
        val m = manager()
        val payload = "hello".toByteArray()
        val conn = inboundConnection(payload)
        m.onInbound(PEER, StreamOpen(purpose = StreamPurpose.STREAM_PURPOSE_ATTACHMENT, ref_id = "att", index = 2, size = 5), conn)
        assertTrue(m.isActive(PEER, "att"))
        val sink = MemorySink()
        m.expect(PEER, "att", 2, 5, sink)
        assertEquals("ok", withTimeout(5_000) { sink.done.await() })
        assertArrayEquals(payload, sink.bytes.toByteArray())
    }

    @Test
    fun `unmatched stream is closed after the hold time`() = runBlocking {
        val m = manager(orphanHoldMs = 200)
        val transport = MemoryTransport(ByteArrayInputStream(ByteArray(3)), ByteArrayOutputStream())
        val conn = Connection(transport, outbound = false, peerFingerprint = PEER, peerCertificate = null)
        m.onInbound(PEER, StreamOpen(ref_id = "late", index = 0, size = 3), conn)
        withTimeout(5_000) { while (!transport.closed.get()) kotlinx.coroutines.delay(20) }
        assertTrue(transport.closed.get())
        assertTrue("the parked entry is gone", !m.isActive(PEER, "late"))
    }

    @Test
    fun `stream larger than announced is rejected`() = runBlocking {
        val m = manager()
        val sink = MemorySink()
        m.expect(PEER, "big", 0, expectedSize = 10, sink = sink)
        m.onInbound(PEER, StreamOpen(ref_id = "big", index = 0, size = 11), inboundConnection(ByteArray(11)))
        val reason = withTimeout(5_000) { sink.done.await() }
        assertTrue(reason, reason.startsWith("error:size"))
        assertEquals(0, sink.bytes.size())
    }

    @Test
    fun `truncated stream fails the sink`() = runBlocking {
        val m = manager()
        val sink = MemorySink()
        m.expect(PEER, "short", 0, 100, sink)
        m.onInbound(PEER, StreamOpen(ref_id = "short", index = 0, size = 100), inboundConnection(ByteArray(40)))
        val reason = withTimeout(5_000) { sink.done.await() }
        assertTrue(reason, reason.startsWith("error:truncated"))
    }

    @Test
    fun `peer cancel of the whole transfer fails pending sinks`() = runBlocking {
        val m = manager()
        val s0 = MemorySink()
        val s1 = MemorySink()
        m.expect(PEER, "xfer", 0, 10, s0)
        m.expect(PEER, "xfer", 1, 10, s1)
        m.onTransferCancel(PEER, TransferCancel(ref_id = "xfer", index = -1, reason = "user"))
        assertTrue(withTimeout(5_000) { s0.done.await() }.startsWith("cancelled by peer"))
        assertTrue(withTimeout(5_000) { s1.done.await() }.startsWith("cancelled by peer"))
        assertTrue(!m.isActive(PEER, "xfer"))
    }

    @Test
    fun `registration times out when no stream arrives`() = runBlocking {
        val m = manager()
        val sink = MemorySink()
        m.expect(PEER, "never", 0, 10, sink, timeoutMs = 150)
        assertEquals("timeout", withTimeout(5_000) { sink.done.await() })
    }

    @Test
    fun `outbound send writes StreamOpen then exactly size bytes`() = runBlocking {
        val peerReads = PipedInputStream(1 shl 20)
        val weWrite = PipedOutputStream(peerReads)
        val transport = MemoryTransport(ByteArrayInputStream(ByteArray(0)), weWrite)
        val m = manager { Connection(transport, outbound = true, peerFingerprint = PEER, peerCertificate = null) }
        val payload = ByteArray(300_000) { (it * 7).toByte() }
        val reader = scope.async(Dispatchers.IO) {
            val open = Framing.read(peerReads)!!
            val body = ByteArray(payload.size)
            java.io.DataInputStream(peerReads).readFully(body)
            val extra = peerReads.read()
            Triple(open, body, extra)
        }
        val result = m.send(PEER, StreamPurpose.STREAM_PURPOSE_MEDIA, "fetch", 0, payload.size.toLong(), "x.jpg", "image/jpeg", source = { ByteArrayInputStream(payload) })
        assertTrue(result.toString(), result.isSuccess)
        val (open, body, extra) = withTimeout(5_000) { reader.await() }
        assertEquals(1L, open.seq)
        assertEquals("fetch", open.stream_open?.ref_id)
        assertEquals(payload.size.toLong(), open.stream_open?.size)
        assertEquals("image/jpeg", open.stream_open?.mime)
        assertArrayEquals(payload, body)
        assertEquals("sender half-closed after the payload", -1, extra)
    }

    @Test
    fun `copyExactly stops at size and throws on early EOF`() {
        val out = ByteArrayOutputStream()
        StreamManager.copyExactly(ByteArrayInputStream(ByteArray(10) { it.toByte() }), out, 4)
        assertArrayEquals(byteArrayOf(0, 1, 2, 3), out.toByteArray())
        try {
            StreamManager.copyExactly(ByteArrayInputStream(ByteArray(2)), ByteArrayOutputStream(), 5)
            assertTrue("expected EOF", false)
        } catch (e: java.io.EOFException) {
            assertTrue(e.message!!.contains("2 of 5"))
        }
    }

    private companion object {
        val PEER = "ab".repeat(32)
    }
}
