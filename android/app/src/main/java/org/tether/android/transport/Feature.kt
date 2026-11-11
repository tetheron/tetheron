// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

import org.tether.proto.v1.Envelope

/** What a feature can see of the engine. */
interface EngineContext {
    /** Sessions in the Paired state, snapshot. */
    fun pairedSessions(): List<Session>

    /** The live paired session with [peerId], if any. */
    fun sessionFor(peerId: String): Session? = pairedSessions().firstOrNull { it.peer?.deviceId == peerId }
}

/**
 * A protocol feature (battery, deviceinfo, notifications, blobs). Features only ever
 * see paired sessions; capability gating is the feature's own responsibility.
 */
interface Feature {
    fun attach(engine: EngineContext) {}

    /** The session just became paired (either trusted at Hello or pairing just completed). */
    suspend fun onPaired(session: Session) {}

    /** Return true if the frame was consumed. */
    suspend fun onMessage(session: Session, envelope: Envelope): Boolean = false

    suspend fun onClosed(session: Session) {}
}
