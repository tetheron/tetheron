// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.pairing

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.tether.android.pairing.PairingLimiter.Verdict.ALLOW
import org.tether.android.pairing.PairingLimiter.Verdict.RATE

/** docs/reference/protocol.md "Limits before pairing": request rate and the waiting time after a rejection. */
class PairingLimiterTest {
    private var t = 1_000_000L
    private val limiter = PairingLimiter(now = { t })
    private val addr = "192.168.1.50"
    private val dev = "ab".repeat(32)

    @Test
    fun `five requests per minute per address`() {
        repeat(5) { assertEquals(ALLOW, limiter.onRequest(addr, "dev$it")) }
        assertEquals(RATE, limiter.onRequest(addr, "dev5"))
        assertEquals("another address is not affected", ALLOW, limiter.onRequest("192.168.1.51", dev))
        t += 59_999
        assertEquals(RATE, limiter.onRequest(addr, "dev6"))
        t += 1
        assertEquals("the window slides", ALLOW, limiter.onRequest(addr, "dev7"))
    }

    @Test
    fun `cooldown starts at 30 s and doubles up to 10 min`() {
        val expected = listOf(30, 60, 120, 240, 480, 600, 600).map { it * 1_000L }
        for (wait in expected) {
            assertEquals(ALLOW, limiter.onRequest(addr, dev))
            limiter.onFailure(addr, dev)
            assertEquals(wait, limiter.cooldownRemainingMs(addr, dev))
            t += wait - 1
            assertEquals(RATE, limiter.onRequest(addr, dev))
            t += 1
            // Step past the request window too, so only the cooldown is under test.
            t += 60_000
        }
    }

    @Test
    fun `cooldown follows the address and the device id separately`() {
        limiter.onRequest(addr, dev)
        limiter.onFailure(addr, dev)
        assertEquals("same device, new address", RATE, limiter.onRequest("10.9.9.9", dev))
        assertEquals("same address, new device id", RATE, limiter.onRequest(addr, "cd".repeat(32)))
        assertEquals(ALLOW, limiter.onRequest("10.9.9.8", "ef".repeat(32)))
    }

    @Test
    fun `requests during the cooldown do not extend it`() {
        limiter.onRequest(addr, dev)
        limiter.onFailure(addr, dev)
        repeat(20) {
            t += 1_000
            assertEquals(RATE, limiter.onRequest(addr, dev))
        }
        t += 10_000
        assertEquals(ALLOW, limiter.onRequest(addr, dev))
    }

    @Test
    fun `completed pairing clears the count`() {
        repeat(3) {
            limiter.onRequest(addr, dev)
            limiter.onFailure(addr, dev)
            t += 600_000
        }
        limiter.onPaired(addr, dev)
        assertEquals(0, limiter.cooldownRemainingMs(addr, dev))
        assertEquals(ALLOW, limiter.onRequest(addr, dev))
        limiter.onFailure(addr, dev)
        assertEquals("back to the first step", 30_000, limiter.cooldownRemainingMs(addr, dev))
    }

    @Test
    fun `an hour without a request clears the count`() {
        repeat(3) {
            limiter.onRequest(addr, dev)
            limiter.onFailure(addr, dev)
            t += 600_000
        }
        t += 3_600_000
        assertEquals(ALLOW, limiter.onRequest(addr, dev))
        limiter.onFailure(addr, dev)
        assertEquals(30_000, limiter.cooldownRemainingMs(addr, dev))
    }

    @Test
    fun `a request within the hour keeps the count`() {
        limiter.onRequest(addr, dev)
        limiter.onFailure(addr, dev) // 30 s
        t += 3_000_000 // 50 min
        assertEquals(ALLOW, limiter.onRequest(addr, dev))
        t += 3_000_000 // 50 min after that request, 100 min after the failure
        assertEquals(ALLOW, limiter.onRequest(addr, dev))
        limiter.onFailure(addr, dev)
        assertEquals("second failure in a row", 60_000, limiter.cooldownRemainingMs(addr, dev))
    }

    @Test
    fun `tables stay bounded under a flood of addresses and device ids`() {
        val small = PairingLimiter(now = { t }, maxEntries = 16)
        repeat(5_000) { i ->
            small.onRequest("10.${i / 250}.${i % 250}.1", "dev$i")
            small.onFailure("10.${i / 250}.${i % 250}.1", "dev$i")
            t += 10
        }
        assertTrue("tracked ${small.trackedEntries}", small.trackedEntries <= 16 + 17)
    }

    @Test
    fun `no address still limits by device id`() {
        assertEquals(ALLOW, limiter.onRequest(null, dev))
        limiter.onFailure(null, dev)
        assertEquals(RATE, limiter.onRequest(null, dev))
        assertEquals(RATE, limiter.onRequest(addr, dev))
    }
}
