// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.messages

import android.app.Activity
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.telephony.SmsManager
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.tether.android.core.TLog
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

/** Outcome of a send, mapped to `SendMessageResult`. */
data class SendOutcome(val ok: Boolean, val error: String = "", val messageId: String = "")

/**
 * Sends (multipart) SMS through [SmsManager] for the requested subscription and resolves
 * the result from the sent PendingIntents (ADR-0011). The platform stores the sent
 * message in the provider on our behalf because Tether is not the default SMS app.
 */
class SmsSender(private val context: Context, private val repo: SmsRepository) {
    private class Pending(val parts: Int) {
        val results = IntArray(parts) { Int.MIN_VALUE }
        val done = CompletableDeferred<Int>()
    }

    private val pending = ConcurrentHashMap<String, Pending>()

    suspend fun send(requestId: String, address: String, body: String, subId: Int): SendOutcome {
        val dest = Addresses.forWire(address)
        if (dest.isEmpty()) return SendOutcome(false, "no recipient")
        if (body.isEmpty()) return SendOutcome(false, "empty message")
        val sm = try {
            smsManager(subId)
        } catch (e: Exception) {
            return SendOutcome(false, "no SIM for subscription $subId")
        }
        val parts = try {
            sm.divideMessage(body)
        } catch (e: Exception) {
            arrayListOf(body)
        }
        val entry = Pending(parts.size)
        pending[requestId] = entry
        val startedAt = System.currentTimeMillis()
        try {
            val sentIntents = ArrayList<PendingIntent>(parts.size)
            for (i in parts.indices) {
                val intent = Intent(context, SmsSentReceiver::class.java)
                    .setAction(ACTION_SENT)
                    .putExtra(EXTRA_REQUEST, requestId)
                    .putExtra(EXTRA_PART, i)
                // Mutable so the platform can attach its errorCode extra; the target is explicit.
                sentIntents += PendingIntent.getBroadcast(
                    context, requestCodes.incrementAndGet(), intent,
                    PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                )
            }
            TLog.i(TAG, "sending ${parts.size}-part SMS for $requestId on sub $subId")
            if (parts.size == 1) {
                sm.sendTextMessage(dest, null, parts[0], sentIntents[0], null)
            } else {
                sm.sendMultipartTextMessage(dest, null, parts, sentIntents, null)
            }
        } catch (e: SecurityException) {
            pending.remove(requestId)
            return SendOutcome(false, "SEND_SMS permission missing")
        } catch (e: Exception) {
            pending.remove(requestId)
            return SendOutcome(false, "send failed: ${e.message}")
        }
        val code = withTimeoutOrNull(SEND_TIMEOUT_MS) { entry.done.await() }
        pending.remove(requestId)
        return when (code) {
            null -> SendOutcome(false, "timeout")
            Activity.RESULT_OK -> {
                val id = withContext(Dispatchers.IO) { repo.findSentSms(dest, body, startedAt) }
                SendOutcome(true, messageId = id?.let { MessageDiff.smsId(it) }.orEmpty())
            }
            else -> SendOutcome(false, describe(code))
        }
    }

    /** Called by [SmsSentReceiver]. */
    fun onResult(requestId: String, part: Int, resultCode: Int) {
        val entry = pending[requestId] ?: return
        if (part !in 0 until entry.parts) return
        synchronized(entry) {
            entry.results[part] = resultCode
            val failure = entry.results.firstOrNull { it != Int.MIN_VALUE && it != Activity.RESULT_OK }
            if (failure != null) {
                entry.done.complete(failure)
            } else if (entry.results.none { it == Int.MIN_VALUE }) {
                entry.done.complete(Activity.RESULT_OK)
            }
        }
    }

    private fun smsManager(subId: Int): SmsManager {
        val base = context.getSystemService(SmsManager::class.java)
        return if (subId >= 0) base.createForSubscriptionId(subId) else base
    }

    companion object {
        private const val TAG = "SmsSend"
        const val ACTION_SENT = "org.tether.android.action.SMS_SENT"
        const val EXTRA_REQUEST = "request_id"
        const val EXTRA_PART = "part"
        const val SEND_TIMEOUT_MS = 60_000L
        private val requestCodes = AtomicInteger(1000)

        fun describe(code: Int): String = when (code) {
            SmsManager.RESULT_ERROR_GENERIC_FAILURE -> "generic failure"
            SmsManager.RESULT_ERROR_RADIO_OFF -> "radio off"
            SmsManager.RESULT_ERROR_NULL_PDU -> "null PDU"
            SmsManager.RESULT_ERROR_NO_SERVICE -> "no service"
            SmsManager.RESULT_ERROR_LIMIT_EXCEEDED -> "sending limit exceeded"
            SmsManager.RESULT_ERROR_SHORT_CODE_NOT_ALLOWED -> "short code not allowed"
            SmsManager.RESULT_ERROR_SHORT_CODE_NEVER_ALLOWED -> "short code blocked"
            SmsManager.RESULT_NETWORK_REJECT -> "rejected by network"
            SmsManager.RESULT_INVALID_ARGUMENTS -> "invalid arguments"
            SmsManager.RESULT_NO_MEMORY -> "no memory"
            SmsManager.RESULT_INVALID_SMS_FORMAT -> "invalid SMS format"
            SmsManager.RESULT_SYSTEM_ERROR -> "system error"
            SmsManager.RESULT_MODEM_ERROR -> "modem error"
            SmsManager.RESULT_NETWORK_ERROR -> "network error"
            SmsManager.RESULT_ENCODING_ERROR -> "encoding error"
            SmsManager.RESULT_INVALID_SMSC_ADDRESS -> "invalid SMSC"
            SmsManager.RESULT_OPERATION_NOT_ALLOWED -> "operation not allowed"
            SmsManager.RESULT_INTERNAL_ERROR -> "internal error"
            SmsManager.RESULT_NO_RESOURCES -> "no resources"
            SmsManager.RESULT_CANCELLED -> "cancelled"
            SmsManager.RESULT_REQUEST_NOT_SUPPORTED -> "not supported"
            SmsManager.RESULT_RIL_SMS_SEND_FAIL_RETRY -> "network asked to retry"
            else -> "error $code"
        }
    }
}

/** Receives the sent PendingIntents; the process-wide [SmsSender] resolves the request. */
class SmsSentReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != SmsSender.ACTION_SENT) return
        val requestId = intent.getStringExtra(SmsSender.EXTRA_REQUEST) ?: return
        val part = intent.getIntExtra(SmsSender.EXTRA_PART, -1)
        org.tether.android.AppGraph.smsSender.onResult(requestId, part, resultCode)
    }
}
