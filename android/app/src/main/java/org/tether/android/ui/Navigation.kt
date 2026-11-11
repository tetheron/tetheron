// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.ui

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import kotlinx.coroutines.launch
import org.tether.android.AppGraph
import org.tether.android.pairing.PairingState
import org.tether.android.pairing.QrPairing
import org.tether.android.service.TetherService
import org.tether.android.ui.home.HomeScreen
import org.tether.android.ui.onboarding.BatteryOptimizationScreen
import org.tether.android.ui.onboarding.CallsScreen
import org.tether.android.ui.onboarding.CdmScreen
import org.tether.android.ui.onboarding.DoneScreen
import org.tether.android.ui.onboarding.FindPcScreen
import org.tether.android.ui.onboarding.MessagesContactsScreen
import org.tether.android.ui.onboarding.PhotosFilesScreen
import org.tether.android.ui.onboarding.NotificationAccessScreen
import org.tether.android.ui.onboarding.NotificationPermissionScreen
import org.tether.android.ui.onboarding.SamsungTipScreen
import org.tether.android.ui.onboarding.SasConfirmScreen
import org.tether.android.ui.onboarding.WelcomeScreen
import org.tether.android.ui.qr.QrScannerScreen
import org.tether.android.ui.settings.SettingsScreen

object Routes {
    const val WELCOME = "welcome"
    const val PERM_NOTIFICATIONS = "perm_notifications"
    const val NOTIF_ACCESS = "notif_access"
    const val BATTERY = "battery"
    const val SAMSUNG = "samsung"
    const val PERM_MESSAGES = "perm_messages"
    const val PERM_PHOTOS = "perm_photos"
    const val PERM_CALLS = "perm_calls"
    const val FIND_PC = "find_pc"
    const val QR_SCAN = "qr_scan"
    const val SAS = "sas"
    const val CDM = "cdm"
    const val DONE = "done"
    const val HOME = "home"
    const val SETTINGS = "settings"
}

@Composable
fun TetherNavHost(
    pendingQr: QrPairing?,
    onQrConsumed: () -> Unit,
    showPairing: Boolean,
    onPairingShown: () -> Unit,
) {
    val settings by AppGraph.settings.state.collectAsStateWithLifecycle()
    val current = settings
    if (current == null) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
        return
    }
    val nav = rememberNavController()
    val flows = remember { PairingFlowController(AppGraph.scope) }
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val onboarding = remember { !current.onboardingDone }
    val pairingState by AppGraph.pairing.state.collectAsStateWithLifecycle()
    val backStack by nav.currentBackStackEntryAsState()
    val route = backStack?.destination?.route

    // Any pairing in progress (ours or inbound from a desktop) takes over the screen.
    LaunchedEffect(pairingState, route) {
        val active = pairingState is PairingState.ShowSas || pairingState is PairingState.AwaitingResponse
        if (active && route != Routes.SAS && route != null) nav.navigate(Routes.SAS)
    }
    LaunchedEffect(showPairing) {
        if (showPairing) {
            onPairingShown()
            if (route != Routes.SAS) nav.navigate(Routes.SAS)
        }
    }
    // Deep link / system camera QR.
    LaunchedEffect(pendingQr) {
        val qr = pendingQr ?: return@LaunchedEffect
        onQrConsumed()
        TetherService.start(context)
        flows.pairWithQr(qr)
        if (route != Routes.SAS) nav.navigate(Routes.SAS)
    }
    // Keep the service alive whenever there is something to connect to.
    val trusted by AppGraph.trust.desktops.collectAsStateWithLifecycle()
    LaunchedEffect(trusted.isNotEmpty()) {
        if (trusted.isNotEmpty()) TetherService.start(context)
    }

    fun afterPairing() {
        AppGraph.pairing.reset()
        flows.clear()
        nav.navigate(Routes.CDM) { popUpTo(Routes.FIND_PC) { inclusive = true } }
    }

    NavHost(navController = nav, startDestination = if (onboarding) Routes.WELCOME else Routes.HOME) {
        composable(Routes.WELCOME) {
            WelcomeScreen(onNext = { nav.navigate(Routes.PERM_NOTIFICATIONS) })
        }
        composable(Routes.PERM_NOTIFICATIONS) {
            NotificationPermissionScreen(onNext = { nav.navigate(Routes.NOTIF_ACCESS) }, onBack = { nav.popBackStack() })
        }
        composable(Routes.NOTIF_ACCESS) {
            NotificationAccessScreen(onNext = { nav.navigate(Routes.BATTERY) }, onBack = { nav.popBackStack() })
        }
        composable(Routes.BATTERY) {
            BatteryOptimizationScreen(
                onNext = { nav.navigate(if (PlatformChecks.isSamsung) Routes.SAMSUNG else Routes.PERM_MESSAGES) },
                onBack = { nav.popBackStack() },
            )
        }
        composable(Routes.SAMSUNG) {
            SamsungTipScreen(onNext = { nav.navigate(Routes.PERM_MESSAGES) }, onBack = { nav.popBackStack() })
        }
        // Milestone 2 permission steps sit between the M1 steps and pairing; both can be skipped.
        composable(Routes.PERM_MESSAGES) {
            MessagesContactsScreen(onNext = { nav.navigate(Routes.PERM_PHOTOS) }, onBack = { nav.popBackStack() })
        }
        composable(Routes.PERM_PHOTOS) {
            PhotosFilesScreen(onNext = { nav.navigate(Routes.PERM_CALLS) }, onBack = { nav.popBackStack() })
        }
        composable(Routes.PERM_CALLS) {
            CallsScreen(onNext = { nav.navigate(Routes.FIND_PC) }, onBack = { nav.popBackStack() })
        }
        composable(Routes.FIND_PC) {
            FindPcScreen(
                flows = flows,
                onboarding = onboarding,
                onScanQr = { nav.navigate(Routes.QR_SCAN) },
                onConnectedToPaired = { nav.navigate(Routes.HOME) { popUpTo(0) { inclusive = true } } },
                onBack = if (onboarding) null else ({ nav.popBackStack() }),
            )
        }
        composable(Routes.QR_SCAN) {
            QrScannerScreen(
                onResult = { qr ->
                    nav.popBackStack()
                    TetherService.start(context)
                    flows.pairWithQr(qr)
                    nav.navigate(Routes.SAS)
                },
                onBack = { nav.popBackStack() },
            )
        }
        composable(Routes.SAS) {
            SasConfirmScreen(
                flows = flows,
                onDone = { afterPairing() },
                onCancel = {
                    AppGraph.pairing.reset()
                    flows.clear()
                    if (!nav.popBackStack()) nav.navigate(if (onboarding) Routes.FIND_PC else Routes.HOME)
                },
            )
        }
        composable(Routes.CDM) {
            CdmScreen(
                onNext = {
                    if (onboarding) nav.navigate(Routes.DONE) { popUpTo(0) { inclusive = true } }
                    else nav.navigate(Routes.HOME) { popUpTo(0) { inclusive = true } }
                },
            )
        }
        composable(Routes.DONE) {
            DoneScreen(onFinish = {
                scope.launch {
                    AppGraph.settings.setOnboardingDone(true)
                    nav.navigate(Routes.HOME) { popUpTo(0) { inclusive = true } }
                }
            })
        }
        composable(Routes.HOME) {
            HomeScreen(
                onAddPc = { nav.navigate(Routes.FIND_PC) },
                onSettings = { nav.navigate(Routes.SETTINGS) },
            )
        }
        composable(Routes.SETTINGS) {
            SettingsScreen(onBack = { nav.popBackStack() })
        }
    }
}
