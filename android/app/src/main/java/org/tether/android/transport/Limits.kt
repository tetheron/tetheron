// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

/*
 * Bookkeeping for docs/reference/protocol.md "Limits before pairing" (ADR-0020). Pure JVM,
 * no clocks or sockets, so the rules are unit-tested; TetherEngine applies them.
 */

/**
 * Accepted connections that are still in the TLS handshake or waiting for their first
 * frame: [maxTotal] in total and [maxPerAddress] per remote address. A connection that
 * does not get a slot is closed at once. The table never holds more than [maxTotal] keys.
 */
class HandshakeGate(
    private val maxTotal: Int = Protocol.MAX_PENDING_CONNECTIONS,
    private val maxPerAddress: Int = Protocol.MAX_PENDING_PER_ADDRESS,
) {
    private val perAddress = HashMap<String, Int>()
    private var total = 0

    @Synchronized
    fun tryEnter(address: String): Boolean {
        val mine = perAddress[address] ?: 0
        if (total >= maxTotal || mine >= maxPerAddress) return false
        perAddress[address] = mine + 1
        total++
        return true
    }

    @Synchronized
    fun leave(address: String) {
        val mine = perAddress[address] ?: return
        if (mine <= 1) perAddress.remove(address) else perAddress[address] = mine - 1
        total--
    }

    @get:Synchronized
    val inFlight: Int get() = total
}

/**
 * Accepted sessions past `Hello` whose peer is not trusted: [maxTotal] in total and
 * [maxPerAddress] per remote address. When a limit is reached the new session replaces
 * the oldest one (of that address for the per-address limit, of all for the total) that
 * has no pairing in progress; if every candidate is pairing the new session is refused.
 */
class UnpairedSessionTable<S : Any>(
    private val maxTotal: Int = Protocol.MAX_UNPAIRED_SESSIONS,
    private val maxPerAddress: Int = Protocol.MAX_UNPAIRED_PER_ADDRESS,
) {
    sealed interface Admission<out S> {
        /** The session is in; [evicted] (if any) must be closed by the caller. */
        data class Admitted<S>(val evicted: S?) : Admission<S>
        data object Refused : Admission<Nothing>
    }

    /** Insertion order = age, oldest first. */
    private val sessions = LinkedHashMap<S, String>()

    @Synchronized
    fun admit(session: S, address: String, isPairing: (S) -> Boolean): Admission<S> {
        if (session in sessions) return Admission.Admitted(null)
        var victim: S? = null
        val sameAddress = sessions.filterValues { it == address }.keys
        if (sameAddress.size >= maxPerAddress) {
            victim = sameAddress.firstOrNull { !isPairing(it) } ?: return Admission.Refused
        } else if (sessions.size >= maxTotal) {
            victim = sessions.keys.firstOrNull { !isPairing(it) } ?: return Admission.Refused
        }
        victim?.let { sessions.remove(it) }
        sessions[session] = address
        return Admission.Admitted(victim)
    }

    @Synchronized
    fun remove(session: S) {
        sessions.remove(session)
    }

    @Synchronized
    fun clear() = sessions.clear()

    @get:Synchronized
    val size: Int get() = sessions.size
}
