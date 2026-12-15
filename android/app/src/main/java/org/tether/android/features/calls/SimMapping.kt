// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.calls

/**
 * SIM selection rules, platform-free for unit tests (SimMappingTest).
 *
 * Two id spaces meet here. The wire carries **subscription ids** (`SimInfo.sub_id`,
 * `Call.sub_id`, `CallLogEntry.sub_id`, `CallCommand.sub_id`; -1 = unknown / default).
 * Telecom and the call log name a SIM by a **phone account id**, which is the
 * subscription id as text on some builds (One UI) and the ICCID on others (AOSP).
 * The mapping happens on the phone, in [SubIds]; nothing but subscription ids is sent.
 */
object SimMapping {
    /** An active subscription as `SubscriptionManager` lists it. [iccId] is "" when the platform hides it. */
    data class ActiveSim(val subId: Int, val iccId: String = "")

    /**
     * Phone account id → subscription id.
     * [resolved] is what `TelephonyManager.getSubscriptionId(PhoneAccountHandle)` said (null
     * or negative when it could not tell: permission missing, account no longer registered).
     * Then: the id is an active subscription id as text; the id is an active SIM's ICCID;
     * the id is a small number (a subscription that is gone, e.g. an old call log entry).
     */
    fun subIdForAccount(accountId: String?, resolved: Int?, active: List<ActiveSim>): Int {
        if (resolved != null && resolved >= 0) return resolved
        val id = accountId?.trim().orEmpty()
        if (id.isEmpty()) return UNKNOWN
        active.firstOrNull { it.subId.toString() == id }?.let { return it.subId }
        val icc = normalizeIccId(id)
        active.firstOrNull { it.iccId.isNotEmpty() && normalizeIccId(it.iccId) == icc }?.let { return it.subId }
        // ICCIDs have 19–20 digits and never fit; what parses is a subscription id.
        return id.toIntOrNull()?.takeIf { it >= 0 } ?: UNKNOWN
    }

    /** True when [subIdForAccount] used the platform or the active list, i.e. the answer will not change. */
    fun isFirmMapping(accountId: String?, resolved: Int?, active: List<ActiveSim>): Boolean {
        if (resolved != null && resolved >= 0) return true
        val id = accountId?.trim().orEmpty()
        if (id.isEmpty()) return false
        val icc = normalizeIccId(id)
        return active.any { it.subId.toString() == id || (it.iccId.isNotEmpty() && normalizeIccId(it.iccId) == icc) }
    }

    /** ICCIDs are padded with a trailing F on some builds. */
    private fun normalizeIccId(s: String): String = s.trimEnd('F', 'f')

    sealed interface DialChoice {
        /** Place the call with the call-capable account at [index]. */
        data class Account(val index: Int) : DialChoice

        /** Pass no account: Telecom uses the user's default for calls (or the only SIM). */
        data object TelecomDefault : DialChoice

        /** Do not dial; [code] goes into `CallCommandResult.error`. */
        data class Refuse(val code: String) : DialChoice
    }

    /**
     * Which SIM a `CallCommand{DIAL}` uses.
     *
     * [accountSubIds]: subscription id of each call-capable phone account, in Telecom's
     * order; null when the accounts cannot be read (READ_PHONE_STATE missing).
     * [hasDefault]: Telecom has a default account for calls.
     *
     *  - `sub_id >= 0`: that SIM, or `unknown_sim` when no call-capable account maps to it.
     *    Never another SIM: the desktop's user picked one, and calls cost money.
     *  - `sub_id < 0` with a default, or with at most one SIM: Telecom's default.
     *  - `sub_id < 0`, several SIMs and the phone set to "ask every time": `choose_sim`.
     *    Dialling anyway would raise the SIM chooser on the phone, where nobody at the PC
     *    sees it; the desktop asks its user and sends the command again with a `sub_id`.
     */
    fun chooseForDial(requestedSubId: Int, accountSubIds: List<Int>?, hasDefault: Boolean): DialChoice {
        if (requestedSubId >= 0) {
            val index = accountSubIds?.indexOf(requestedSubId) ?: -1
            return if (index >= 0) DialChoice.Account(index) else DialChoice.Refuse(ERROR_UNKNOWN_SIM)
        }
        if (accountSubIds == null || hasDefault || accountSubIds.size <= 1) return DialChoice.TelecomDefault
        return DialChoice.Refuse(ERROR_CHOOSE_SIM)
    }

    /** `SimInfo.display_name`: the user's label, else the carrier, else "SIM n" by slot. Never empty. */
    fun displayName(label: String?, carrier: String?, slotIndex: Int, slotLabel: (Int) -> String): String {
        label?.trim()?.takeIf { it.isNotEmpty() }?.let { return it }
        carrier?.trim()?.takeIf { it.isNotEmpty() }?.let { return it }
        return slotLabel(if (slotIndex >= 0) slotIndex + 1 else 1)
    }

    const val UNKNOWN = -1
    const val ERROR_UNKNOWN_SIM = "unknown_sim"
    const val ERROR_CHOOSE_SIM = "choose_sim"
}
