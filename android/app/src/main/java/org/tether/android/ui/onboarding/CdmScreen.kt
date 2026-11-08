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
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import org.tether.android.AppGraph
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
    val desktopName = trusted.maxByOrNull { it.pairedAt }?.name ?: "your PC"
    val cdm = remember { context.getSystemService(CompanionDeviceManager::class.java) }
    var result by remember { mutableStateOf<String?>(null) }
    var done by remember { mutableStateOf(alreadyAssociated(cdm, desktopName)) }
    var busy by remember { mutableStateOf(false) }

    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.StartIntentSenderForResult()) { res ->
        busy = false
        if (res.resultCode == android.app.Activity.RESULT_OK) {
            done = true
            result = "Linked as a companion device."
        } else {
            result = "Association was cancelled. You can continue without it."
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
            result = "Companion registration is reserved for system apps on this Android build. " +
                "Tether works without it; Bluetooth-based registration will be offered when calling is set up."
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
                        result = "Linked as a companion device."
                    }

                    override fun onFailure(error: CharSequence?) {
                        busy = false
                        TLog.w("Cdm", "association failed: $error")
                        result = "Could not register as a companion device (${error ?: "unknown"}). You can continue without it."
                    }
                },
            )
        } catch (e: SecurityException) {
            busy = false
            TLog.w("Cdm", "self-managed association not permitted on this build: ${e.message}")
            result = "Companion registration is reserved for system apps on this Android build. " +
                "Tether works without it; Bluetooth-based registration will be offered when calling is set up."
        } catch (e: Exception) {
            busy = false
            TLog.w("Cdm", "associate threw", e)
            result = "Could not register as a companion device. You can continue without it."
        }
    }

    StepScaffold(
        title = "Register $desktopName as a companion",
        icon = Icons.Filled.Devices,
        body = if (selfManagedAllowed) {
            "Android lets apps that manage a companion device run more reliably in the background " +
                "and lets Tether see one-time codes in notifications. Confirm the system dialog to finish."
        } else {
            "Companion registration is reserved for system apps on this Android build, so this step is " +
                "skipped. Tether still works; Bluetooth-based registration will be offered when calling is set up."
        },
        primaryLabel = if (done || !selfManagedAllowed) "Continue" else "Register companion device",
        primaryEnabled = !busy,
        onPrimary = { if (done || !selfManagedAllowed) onNext() else associate() },
        secondaryLabel = if (done || !selfManagedAllowed) null else "Skip",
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
