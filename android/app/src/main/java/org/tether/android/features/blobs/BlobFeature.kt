// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.blobs

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okio.ByteString.Companion.toByteString
import org.tether.android.transport.Feature
import org.tether.android.transport.Session
import org.tether.proto.v1.Blob
import org.tether.proto.v1.Envelope

/** Answers `BlobRequest` (icons, album art) from the content-addressed [BlobStore]. */
class BlobFeature(private val store: BlobStore) : Feature {
    override suspend fun onMessage(session: Session, envelope: Envelope): Boolean {
        val req = envelope.blob_request ?: return false
        if (session.peer?.has("blobs") != true) return true
        val hash = req.hash
        val entry = withContext(Dispatchers.IO) { store.get(hash) }
        session.send { seq ->
            Envelope(
                seq = seq,
                blob = if (entry != null) Blob(hash = hash, mime = entry.mime, data_ = entry.bytes.toByteString())
                else Blob(hash = hash, not_found = true),
            )
        }
        return true
    }
}
