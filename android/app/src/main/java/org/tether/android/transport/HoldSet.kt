// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/** Who caused a hold; the home screen words the state differently. */
enum class HoldSource { LOCAL, PEER }

/**
 * One held desktop (docs/reference/protocol.md "Intentional disconnect and hold", ADR-0012).
 *
 * @property untilMs epoch ms when the hold expires on its own, or 0 for "until a user acts".
 * @property liftOnDiscovery a `reason = "shutdown"` hold: discovery seeing the peer again lifts it.
 */
data class Hold(
    val source: HoldSource,
    val reason: String,
    val sinceMs: Long,
    val untilMs: Long = 0L,
    val liftOnDiscovery: Boolean = false,
) {
    fun expired(nowMs: Long): Boolean = untilMs != 0L && nowMs >= untilMs
}

/**
 * In-memory hold table shared by the reconnect loop and the UI. Pure Kotlin so the
 * rules are unit-testable; the clock is injectable.
 */
class HoldSet(private val now: () -> Long = System::currentTimeMillis) {
    private val _holds = MutableStateFlow<Map<String, Hold>>(emptyMap())

    /** Current holds by desktop id. Expired entries may linger until the next query or [prune]. */
    val holds: StateFlow<Map<String, Hold>> = _holds.asStateFlow()

    /** Local user pressed Disconnect. */
    fun holdLocal(id: String, holdSeconds: Int = 0) {
        put(id, Hold(HoldSource.LOCAL, "user", now(), until(holdSeconds)))
    }

    /** Peer sent `Disconnect{hold_seconds, reason}`. */
    fun holdFromPeer(id: String, holdSeconds: Int, reason: String) {
        val shutdown = reason == "shutdown"
        put(id, Hold(HoldSource.PEER, reason.ifBlank { "user" }, now(), until(if (shutdown) 0 else holdSeconds), liftOnDiscovery = shutdown))
    }

    /** Connect tap, successful pairing, or the peer dialled in. */
    fun clear(id: String) {
        if (id in _holds.value) _holds.update { it - id }
    }

    fun clearAll() {
        if (_holds.value.isNotEmpty()) _holds.value = emptyMap()
    }

    /** Discovery saw [id]; lifts only `shutdown` holds (a user intent to stay apart survives). */
    fun onDiscovered(id: String) {
        val h = _holds.value[id] ?: return
        if (h.liftOnDiscovery) _holds.update { it - id }
    }

    fun isHeld(id: String): Boolean {
        val h = _holds.value[id] ?: return false
        if (h.expired(now())) {
            _holds.update { it - id }
            return false
        }
        return true
    }

    fun get(id: String): Hold? = _holds.value[id]?.takeUnless { it.expired(now()) }

    /** Ids currently held, dropping expired entries as a side effect. */
    fun heldIds(): Set<String> {
        prune()
        return _holds.value.keys
    }

    fun prune() {
        val t = now()
        if (_holds.value.values.any { it.expired(t) }) {
            _holds.update { m -> m.filterValues { !it.expired(t) } }
        }
    }

    private fun put(id: String, hold: Hold) = _holds.update { it + (id to hold) }

    private fun until(holdSeconds: Int): Long = if (holdSeconds <= 0) 0L else now() + holdSeconds * 1000L
}
