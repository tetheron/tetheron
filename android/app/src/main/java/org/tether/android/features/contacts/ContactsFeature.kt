// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.contacts

import android.content.Context
import android.database.ContentObserver
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.provider.ContactsContract
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.tether.android.core.Permissions
import org.tether.android.core.SettingsRepository
import org.tether.android.core.TLog
import org.tether.android.transport.EngineContext
import org.tether.android.transport.Feature
import org.tether.android.transport.Session
import org.tether.proto.v1.ContactUpsert
import org.tether.proto.v1.ContactsChanged
import org.tether.proto.v1.ContactsDelta
import org.tether.proto.v1.ContactsRequest
import org.tether.proto.v1.Envelope
import java.io.IOException

/**
 * Contacts sync (docs/reference/protocol.md "Contacts"): `ContactsRequest{known}` → one or more
 * `ContactsDelta` frames ≤ 2 MiB, `complete = true` and `deleted` on the last;
 * `ContactsChanged` pushed on provider change, throttled to one per 5 s.
 */
class ContactsFeature(
    private val context: Context,
    private val repo: ContactsRepository,
    private val settings: SettingsRepository,
    private val scope: CoroutineScope,
) : Feature {
    private var engine: EngineContext? = null
    private var observing = false
    private var lastPush = 0L
    private var pendingPush: Job? = null

    private val observer = object : ContentObserver(Handler(Looper.getMainLooper())) {
        override fun onChange(selfChange: Boolean, uri: Uri?) = schedulePush()
    }

    override fun attach(engine: EngineContext) {
        this.engine = engine
    }

    override suspend fun onPaired(session: Session) {
        if (!enabled(session)) return
        startObserving()
    }

    override suspend fun onClosed(session: Session) {
        if (engine?.pairedSessions()?.none { it.peer?.has("contacts") == true } == true) stopObserving()
    }

    override suspend fun onMessage(session: Session, envelope: Envelope): Boolean {
        val req = envelope.contacts_request ?: return false
        if (!enabled(session)) {
            session.send { seq -> Envelope(seq = seq, contacts_delta = ContactsDelta(complete = true)) }
            return true
        }
        scope.launch {
            try {
                answer(session, req)
            } catch (e: IOException) {
                TLog.d(TAG, "contacts delta to ${session.peer?.name} failed: ${e.message}")
            } catch (e: Exception) {
                TLog.e(TAG, "contacts delta crashed", e)
                runCatching { session.send { seq -> Envelope(seq = seq, contacts_delta = ContactsDelta(complete = true)) } }
            }
        }
        return true
    }

    private suspend fun answer(session: Session, req: ContactsRequest) {
        val known = req.known.associate { it.uid to it.version }
        val summaries = withContext(Dispatchers.IO) { repo.summaries() }
        val changed = summaries.values.filter { known[it.lookup] != it.version }
        val deleted = known.keys.filter { it !in summaries }
        TLog.i(TAG, "contacts: ${summaries.size} total, ${changed.size} changed, ${deleted.size} deleted for ${session.peer?.name}")

        var batch = ArrayList<ContactUpsert>()
        var batchBytes = 0
        suspend fun flush(complete: Boolean) {
            val frame = ContactsDelta(upserts = batch, deleted = if (complete) deleted else emptyList(), complete = complete)
            session.send { seq -> Envelope(seq = seq, contacts_delta = frame) }
            batch = ArrayList()
            batchBytes = 0
        }
        for (chunk in changed.chunked(LOAD_CHUNK)) {
            val contacts = withContext(Dispatchers.IO) { repo.load(chunk) }
            for ((i, c) in contacts.withIndex()) {
                val vcard = VCardWriter.write(c)
                val size = vcard.toByteArray(Charsets.UTF_8).size + 64 // frame budget is in wire bytes, not UTF-16 units
                if (batch.isNotEmpty() && batchBytes + size > FRAME_BUDGET) flush(complete = false)
                batch += ContactUpsert(uid = chunk[i].lookup, version = chunk[i].version, vcard = vcard)
                batchBytes += size
            }
        }
        flush(complete = true)
    }

    private fun startObserving() {
        if (observing || !Permissions.contacts(context)) return
        try {
            context.contentResolver.registerContentObserver(ContactsContract.Contacts.CONTENT_URI, true, observer)
            observing = true
        } catch (e: Exception) {
            TLog.w(TAG, "cannot observe contacts", e)
        }
    }

    private fun stopObserving() {
        if (!observing) return
        runCatching { context.contentResolver.unregisterContentObserver(observer) }
        observing = false
    }

    private fun schedulePush() {
        synchronized(this) {
            if (pendingPush?.isActive == true) return
            val wait = (lastPush + THROTTLE_MS - System.currentTimeMillis()).coerceAtLeast(0)
            pendingPush = scope.launch {
                delay(wait)
                lastPush = System.currentTimeMillis()
                for (s in engine?.pairedSessions().orEmpty().filter { enabled(it) }) {
                    try {
                        s.send { seq -> Envelope(seq = seq, contacts_changed = ContactsChanged()) }
                    } catch (e: IOException) {
                        TLog.d(TAG, "ContactsChanged to ${s.peer?.name} failed")
                    }
                }
            }
        }
    }

    private fun enabled(session: Session): Boolean =
        session.peer?.has("contacts") == true && settings.state.value?.syncContacts != false && Permissions.contacts(context)

    private companion object {
        const val TAG = "Contacts"
        const val THROTTLE_MS = 5_000L
        const val LOAD_CHUNK = 100
        /** Keep frames comfortably under the 2 MiB per-frame contract (vCards are UTF-8 text). */
        const val FRAME_BUDGET = 1_800_000
    }
}
