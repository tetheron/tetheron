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
 * mapping goes through `TelephonyManager.getSubscriptionId(PhoneAccountHandle)`.
 */
class SubIds(private val context: Context) {
    private val telephony = context.getSystemService(TelephonyManager::class.java)
    private val telecom = context.getSystemService(TelecomManager::class.java)
    private val cache = ConcurrentHashMap<String, Int>()

    fun subIdFor(handle: PhoneAccountHandle?): Int {
        handle ?: return -1
        return subIdFor(handle.componentName.flattenToString(), handle.id)
    }

    /** From the call log's PHONE_ACCOUNT_COMPONENT_NAME / PHONE_ACCOUNT_ID columns. */
    @SuppressLint("MissingPermission") // SecurityException falls back to the account id
    fun subIdFor(component: String?, accountId: String?): Int {
        if (accountId.isNullOrEmpty()) return -1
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
        val sub = resolved ?: accountId.toIntOrNull() ?: -1
        cache[key] = sub
        return sub
    }

    /** The SIM account for [subId]; null = let Telecom choose (default SIM or the system chooser). */
    @SuppressLint("MissingPermission") // guarded by Permissions.phoneState
    fun handleFor(subId: Int): PhoneAccountHandle? {
        if (subId < 0 || !Permissions.phoneState(context)) return null
        return try {
            telecom?.callCapablePhoneAccounts.orEmpty().firstOrNull { subIdFor(it) == subId }
        } catch (e: SecurityException) {
            null
        }
    }
}
