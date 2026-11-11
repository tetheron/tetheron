// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.photos

import android.app.Activity
import android.os.Bundle
import android.provider.MediaStore
import androidx.activity.ComponentActivity
import androidx.activity.result.IntentSenderRequest
import androidx.activity.result.contract.ActivityResultContracts
import org.tether.android.AppGraph
import org.tether.android.core.TLog

/**
 * Lightweight translucent activity that launches `MediaStore.createDeleteRequest` for a
 * pending `MediaDelete` and reports the user's answer back to [PhotosFeature].
 */
class MediaDeleteActivity : ComponentActivity() {
    private lateinit var requestId: String

    private val launcher = registerForActivityResult(ActivityResultContracts.StartIntentSenderForResult()) { res ->
        AppGraph.photos.onDeleteAnswered(requestId, res.resultCode == Activity.RESULT_OK)
        finish()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        requestId = intent?.getStringExtra(EXTRA_REQUEST) ?: run { finish(); return }
        val pending = AppGraph.photos.pendingDelete(requestId) ?: run { finish(); return }
        if (savedInstanceState != null) return // the system dialog is already up; wait for the result
        try {
            val uris = pending.ids.map { AppGraph.photosRepo.uriFor(it) }
            val pi = MediaStore.createDeleteRequest(contentResolver, uris)
            launcher.launch(IntentSenderRequest.Builder(pi.intentSender).build())
        } catch (e: Exception) {
            TLog.w("Photos", "createDeleteRequest failed", e)
            AppGraph.photos.onDeleteAnswered(requestId, false)
            finish()
        }
    }

    companion object {
        const val EXTRA_REQUEST = "request_id"
    }
}
