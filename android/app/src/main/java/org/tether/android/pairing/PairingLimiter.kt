// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.pairing

import org.tether.android.transport.Protocol

/**
 * Limits on pairing requests that arrive from the network (docs/reference/protocol.md
 * "Limits before pairing", ADR-0020). Requests the user of this phone starts never pass
 * through here.
 *
 *  - at most [maxRequests] requests per [windowMs] from one remote address;
 *  - after a request that the user rejected, that timed out, or whose reveal did not match
 *    its commitment, further requests from that remote address and from that device id
 *    are refused for [cooldownMinMs], then twice as long after each further failure in a
 *    row, up to [cooldownMaxMs];
 *  - a completed pairing, or [forgetMs] without any request, clears the count.
 *
 * Pure: the clock is injected. Both tables are capped at [maxEntries].
 */
class PairingLimiter(
    private val now: () -> Long,
    private val maxRequests: Int = Protocol.PAIR_REQUESTS_PER_WINDOW,
    private val windowMs: Long = Protocol.PAIR_REQUEST_WINDOW_MS,
    private val cooldownMinMs: Long = Protocol.PAIR_COOLDOWN_MIN_MS,
    private val cooldownMaxMs: Long = Protocol.PAIR_COOLDOWN_MAX_MS,
    private val forgetMs: Long = Protocol.PAIR_COOLDOWN_FORGET_MS,
    private val maxEntries: Int = 256,
) {
    enum class Verdict { ALLOW, RATE }

    private class Penalty(var failures: Int, var untilMs: Long, var lastRequestMs: Long)

    /** Keyed "a:<address>" and "d:<device id>". */
    private val penalties = HashMap<String, Penalty>()
    private val windows = LinkedHashMap<String, ArrayDeque<Long>>()

    /** Call for every `PairRequest` from the network, before anything is shown. */
    @Synchronized
    fun onRequest(address: String?, deviceId: String): Verdict {
        val t = now()
        var cooling = false
        for (key in keys(address, deviceId)) {
            val p = penalties[key] ?: continue
            if (t >= p.untilMs && t - p.lastRequestMs >= forgetMs) {
                penalties.remove(key)
                continue
            }
            p.lastRequestMs = t
            if (t < p.untilMs) cooling = true
        }
        if (cooling) return Verdict.RATE
        if (address == null) return Verdict.ALLOW
        val window = windows.getOrPut(address) { ArrayDeque() }
        while (window.isNotEmpty() && t - window.first() >= windowMs) window.removeFirst()
        if (window.size >= maxRequests) return Verdict.RATE
        window.addLast(t)
        trimWindows(t)
        return Verdict.ALLOW
    }

    /** The user rejected the request, let it time out, or the reveal did not match. */
    @Synchronized
    fun onFailure(address: String?, deviceId: String) {
        val t = now()
        for (key in keys(address, deviceId)) {
            val p = penalties[key]?.takeUnless { t >= it.untilMs && t - it.lastRequestMs >= forgetMs }
                ?: Penalty(0, 0, t).also { penalties[key] = it }
            p.failures = (p.failures + 1).coerceAtMost(MAX_DOUBLINGS)
            p.untilMs = t + cooldownFor(p.failures)
            p.lastRequestMs = t
        }
        trimPenalties()
    }

    /** Pairing completed: the address and the device start from zero. */
    @Synchronized
    fun onPaired(address: String?, deviceId: String) {
        for (key in keys(address, deviceId)) penalties.remove(key)
        address?.let { windows.remove(it) }
    }

    /** Remaining waiting time for this pair of keys, 0 when requests are accepted. */
    @Synchronized
    fun cooldownRemainingMs(address: String?, deviceId: String): Long {
        val t = now()
        return keys(address, deviceId).maxOf { ((penalties[it]?.untilMs ?: 0L) - t).coerceAtLeast(0L) }
    }

    @get:Synchronized
    val trackedEntries: Int get() = penalties.size + windows.size

    /** 30 s, 60 s, 120 s, … capped. */
    private fun cooldownFor(failures: Int): Long {
        var d = cooldownMinMs
        repeat(failures - 1) {
            d *= 2
            if (d >= cooldownMaxMs) return cooldownMaxMs
        }
        return d.coerceAtMost(cooldownMaxMs)
    }

    private fun keys(address: String?, deviceId: String): List<String> =
        listOfNotNull(address?.let { "a:$it" }, "d:$deviceId")

    /** Over the cap: drop the entries whose waiting time ends first (expired ones go first). */
    private fun trimPenalties() {
        while (penalties.size > maxEntries) {
            val victim = penalties.minByOrNull { it.value.untilMs }?.key ?: return
            penalties.remove(victim)
        }
    }

    private fun trimWindows(t: Long) {
        if (windows.size <= maxEntries) return
        windows.values.removeAll { w -> w.isEmpty() || t - w.last() >= windowMs }
        val it = windows.keys.iterator()
        while (windows.size > maxEntries && it.hasNext()) {
            it.next()
            it.remove()
        }
    }

    private companion object {
        const val MAX_DOUBLINGS = 32
    }
}
