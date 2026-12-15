// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.calls

import android.annotation.SuppressLint
import android.content.ComponentName
import android.content.Context
import android.telecom.PhoneAccountHandle
import android.telecom.TelecomManager
import android.telephony.SubscriptionManager
import android.telephony.TelephonyManager
import org.tether.android.core.Permissions
import java.util.concurrent.ConcurrentHashMap

/**
 * Maps Telecom phone accounts to telephony subscription ids and back. On One UI the SIM
 * account id is the subscription id itself ("1"); AOSP builds have used the ICCID, so the
 * mapping goes through `TelephonyManager.getSubscriptionId(PhoneAccountHandle)` first and
 * the rules in [SimMapping] after that. Only subscription ids go on the wire.
 */
class SubIds(private val context: Context) {
    private val telephony = context.getSystemService(TelephonyManager::class.java)
    private val telecom = context.getSystemService(TelecomManager::class.java)
    private val subscriptions = context.getSystemService(SubscriptionManager::class.java)
    private val cache = ConcurrentHashMap<String, Int>()

    fun subIdFor(handle: PhoneAccountHandle?): Int {
        handle ?: return SimMapping.UNKNOWN
        return subIdFor(handle.componentName.flattenToString(), handle.id)
    }

    /** From the call log's PHONE_ACCOUNT_COMPONENT_NAME / PHONE_ACCOUNT_ID columns. */
    @SuppressLint("MissingPermission") // SecurityException falls back to the account id
    fun subIdFor(component: String?, accountId: String?): Int {
        if (accountId.isNullOrEmpty()) return SimMapping.UNKNOWN
        val key = "${component.orEmpty()}/$accountId"
        cache[key]?.let { return it }
        val cn = component?.let { ComponentName.unflattenFromString(it) }
        val resolved = if (cn != null) {
            try {
                telephony?.getSubscriptionId(PhoneAccountHandle(cn, accountId))?.takeIf { it != SubscriptionManager.INVALID_SUBSCRIPTION_ID }
            } catch (e: Exception) {
                null
            }
        } else null
        val active = activeSims()
        val sub = SimMapping.subIdForAccount(accountId, resolved, active)
        // A guess (permission missing right now, SIM not active) is not remembered: it can improve.
        if (SimMapping.isFirmMapping(accountId, resolved, active)) cache[key] = sub
        return sub
    }

    /** Active subscriptions (physical SIMs and enabled eSIM profiles); empty without READ_PHONE_STATE. */
    @SuppressLint("MissingPermission") // guarded by Permissions.phoneState
    private fun activeSims(): List<SimMapping.ActiveSim> {
        if (!Permissions.phoneState(context)) return emptyList()
        return try {
            subscriptions?.activeSubscriptionInfoList.orEmpty().map {
                // The ICCID is hidden from ordinary apps on current Android ("" or a SecurityException).
                SimMapping.ActiveSim(it.subscriptionId, runCatching { it.iccId }.getOrNull().orEmpty())
            }
        } catch (e: SecurityException) {
            emptyList()
        }
    }

    /** Call-capable phone accounts with their subscription ids; null when they cannot be read. */
    @SuppressLint("MissingPermission") // guarded by Permissions.phoneState
    fun callAccounts(): List<Pair<PhoneAccountHandle, Int>>? {
        if (!Permissions.phoneState(context)) return null
        return try {
            telecom?.callCapablePhoneAccounts?.map { it to subIdFor(it) }
        } catch (e: SecurityException) {
            null
        }
    }

    /** False when the phone asks which SIM to use for every call (and has more than one). */
    @SuppressLint("MissingPermission") // guarded by Permissions.phoneState
    fun hasDefaultCallAccount(): Boolean {
        if (!Permissions.phoneState(context)) return true
        return try {
            telecom?.getDefaultOutgoingPhoneAccount("tel") != null
        } catch (e: SecurityException) {
            true
        }
    }
}
