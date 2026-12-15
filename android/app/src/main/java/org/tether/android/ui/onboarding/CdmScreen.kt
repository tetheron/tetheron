// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.ui.onboarding

import android.companion.AssociationInfo
import android.companion.AssociationRequest
import android.companion.CompanionDeviceManager
import android.content.IntentSender
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.IntentSenderRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Devices
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import org.tether.android.AppGraph
import org.tether.android.R
import org.tether.android.core.TLog
import org.tether.android.ui.components.StepScaffold

/**
 * Self-managed CompanionDeviceManager association. It exempts the notification listener
 * from Android 15 OTP redaction and improves background eligibility. Failure is tolerated.
 */
@Composable
fun CdmScreen(onNext: () -> Unit) {
    val context = LocalContext.current
    val trusted by AppGraph.trust.desktops.collectAsStateWithLifecycle()
    val desktopName = trusted.maxByOrNull { it.pairedAt }?.name ?: stringResource(R.string.cdm_fallback_pc)
    val cdm = remember { context.getSystemService(CompanionDeviceManager::class.java) }
    var result by remember { mutableStateOf<String?>(null) }
    var done by remember { mutableStateOf(alreadyAssociated(cdm, desktopName)) }
    var busy by remember { mutableStateOf(false) }

    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.StartIntentSenderForResult()) { res ->
        busy = false
        if (res.resultCode == android.app.Activity.RESULT_OK) {
            done = true
            result = context.getString(R.string.cdm_linked)
        } else {
            result = context.getString(R.string.cdm_cancelled)
        }
    }

    // REQUEST_COMPANION_SELF_MANAGED is signature|privileged on some builds (seen on Android 16 /
    // One UI 8.5), so a sideloaded app cannot create a self-managed association there.
    val selfManagedAllowed = remember {
        ContextCompat.checkSelfPermission(context, "android.permission.REQUEST_COMPANION_SELF_MANAGED") ==
            android.content.pm.PackageManager.PERMISSION_GRANTED
    }

    fun associate() {
        if (cdm == null || !selfManagedAllowed) {
            result = context.getString(R.string.cdm_unavailable)
            return
        }
        busy = true
        val request = AssociationRequest.Builder()
            .setSelfManaged(true)
            .setDisplayName(desktopName)
            .build()
        try {
            cdm.associate(
                request,
                ContextCompat.getMainExecutor(context),
                object : CompanionDeviceManager.Callback() {
                    override fun onAssociationPending(intentSender: IntentSender) {
                        launcher.launch(IntentSenderRequest.Builder(intentSender).build())
                    }

                    override fun onAssociationCreated(associationInfo: AssociationInfo) {
                        busy = false
                        done = true
                        result = context.getString(R.string.cdm_linked)
                    }

                    override fun onFailure(error: CharSequence?) {
                        busy = false
                        TLog.w("Cdm", "association failed: $error")
                        result = context.getString(R.string.cdm_failed_reason, error ?: context.getString(R.string.cdm_error_unknown))
                    }
                },
            )
        } catch (e: SecurityException) {
            busy = false
            TLog.w("Cdm", "self-managed association not permitted on this build: ${e.message}")
            result = context.getString(R.string.cdm_unavailable)
        } catch (e: Exception) {
            busy = false
            TLog.w("Cdm", "associate threw", e)
            result = context.getString(R.string.cdm_failed)
        }
    }

    StepScaffold(
        title = stringResource(R.string.cdm_title, desktopName),
        icon = Icons.Filled.Devices,
        body = stringResource(if (selfManagedAllowed) R.string.cdm_body else R.string.cdm_body_unavailable),
        primaryLabel = stringResource(if (done || !selfManagedAllowed) R.string.common_continue else R.string.cdm_register),
        primaryEnabled = !busy,
        onPrimary = { if (done || !selfManagedAllowed) onNext() else associate() },
        secondaryLabel = if (done || !selfManagedAllowed) null else stringResource(R.string.cdm_skip),
        onSecondary = if (done || !selfManagedAllowed) null else onNext,
    ) {
        result?.let { Text(it, color = if (done) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant) }
    }
}

private fun alreadyAssociated(cdm: CompanionDeviceManager?, name: String): Boolean = try {
    // AssociationInfo.isSelfManaged needs API 35; the display name is unique to our self-managed request anyway.
    cdm?.myAssociations?.any { it.displayName?.toString() == name } == true
} catch (_: Exception) {
    false
}
