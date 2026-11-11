// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.messages

import android.app.Activity
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.telephony.SmsManager
import androidx.core.content.FileProvider
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.tether.android.core.TLog
import org.tether.android.transport.Protocol
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

/**
 * Builds an M-Send.req PDU ([MmsPduEncoder]) and hands it to
 * [SmsManager.sendMultimediaMessage] through a FileProvider URI (ADR-0011). The platform
 * resolves the carrier APN; the result arrives on the sent PendingIntent.
 */
class MmsSender(private val context: Context) {
    class OutgoingPart(val file: File, val mime: String, val name: String)

    private val pending = ConcurrentHashMap<String, CompletableDeferred<Int>>()
    private val dir = File(context.cacheDir, "mms").apply { mkdirs() }

    suspend fun send(requestId: String, addresses: List<String>, body: String, subject: String?, subId: Int, attachments: List<OutgoingPart>): SendOutcome {
        if (!Protocol.isValidRefId(requestId)) return SendOutcome(false, "invalid request id")
        val to = Addresses.distinct(addresses)
        if (to.isEmpty()) return SendOutcome(false, "no recipient")
        val sm = try {
            if (subId >= 0) context.getSystemService(SmsManager::class.java).createForSubscriptionId(subId)
            else context.getSystemService(SmsManager::class.java)
        } catch (e: Exception) {
            return SendOutcome(false, "no SIM for subscription $subId")
        }
        val maxSize = maxMessageSize(sm)
        // Reading and re-encoding attachments is disk + CPU work: keep it off Default.
        val pdu = try {
            withContext(Dispatchers.IO) {
                val parts = buildParts(body, attachments, maxSize)
                if (parts.isEmpty()) return@withContext null
                MmsPduEncoder.encode(
                    MmsPduEncoder.SendRequest(transactionId = "T" + UUID.randomUUID().toString().take(16), to = to, subject = subject, parts = parts),
                )
            }
        } catch (e: OutOfMemoryError) {
            return SendOutcome(false, "attachments too large for memory")
        } catch (e: Exception) {
            return SendOutcome(false, "cannot read attachments: ${e.message}")
        } ?: return SendOutcome(false, "empty message")
        if (pdu.size > maxSize) return SendOutcome(false, "too_large: ${pdu.size} > $maxSize bytes")

        val file = File(dir, "$requestId.pdu")
        val deferred = CompletableDeferred<Int>()
        pending[requestId] = deferred
        try {
            withContext(Dispatchers.IO) { file.writeBytes(pdu) }
            val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", file)
            val intent = Intent(context, MmsSentReceiver::class.java)
                .setAction(ACTION_SENT)
                .putExtra(EXTRA_REQUEST, requestId)
            val sent = PendingIntent.getBroadcast(
                context, requestCodes.incrementAndGet(), intent,
                PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            TLog.i(TAG, "sending MMS $requestId: ${pdu.size} bytes, ${attachments.size} attachment(s), to ${to.size} recipient(s)")
            sm.sendMultimediaMessage(context, uri, null, null, sent)
        } catch (e: SecurityException) {
            pending.remove(requestId)
            file.delete()
            return SendOutcome(false, "SEND_SMS permission missing")
        } catch (e: Exception) {
            pending.remove(requestId)
            file.delete()
            return SendOutcome(false, "send failed: ${e.message}")
        }
        val code = withTimeoutOrNull(SEND_TIMEOUT_MS) { deferred.await() }
        pending.remove(requestId)
        file.delete()
        return when (code) {
            null -> SendOutcome(false, "timeout")
            Activity.RESULT_OK -> SendOutcome(true)
            else -> SendOutcome(false, describe(code))
        }
    }

    fun onResult(requestId: String, resultCode: Int) {
        pending[requestId]?.complete(resultCode)
    }

    private fun buildParts(body: String, attachments: List<OutgoingPart>, maxSize: Int): List<MmsPduEncoder.Part> {
        val parts = ArrayList<MmsPduEncoder.Part>()
        if (body.isNotBlank()) {
            parts += MmsPduEncoder.Part("text/plain", "text_0.txt", body.toByteArray(Charsets.UTF_8), contentId = "text_0", charsetUtf8 = true)
        }
        // Leave room for headers and the text; split the remaining budget across attachments.
        val budget = ((maxSize - 4096 - body.length * 2) / attachments.size.coerceAtLeast(1)).coerceAtLeast(16 * 1024)
        attachments.forEachIndexed { i, a ->
            var bytes = a.file.readBytes()
            var mime = a.mime.lowercase()
            var name = sanitiseName(a.name.ifBlank { "attachment_$i" })
            if (mime.startsWith("image/") && bytes.size > budget) {
                shrinkImage(bytes, budget)?.let { shrunk ->
                    bytes = shrunk
                    mime = "image/jpeg"
                    name = name.substringBeforeLast('.') + ".jpg"
                }
            }
            if (mime == "text/vcard" || mime == "text/x-vcard") mime = "text/x-vCard"
            parts += MmsPduEncoder.Part(mime, name, bytes, contentId = "part_$i")
        }
        return parts
    }

    /** Re-encodes an image as a smaller JPEG until it fits in [budget] bytes; null if undecodable. */
    private fun shrinkImage(src: ByteArray, budget: Int): ByteArray? {
        // Decode subsampled: a 50-megapixel photo must not be inflated to 200 MB of ARGB first.
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(src, 0, src.size, bounds)
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
        var sample = 1
        while (bounds.outWidth / sample > MAX_DECODE_PX || bounds.outHeight / sample > MAX_DECODE_PX) sample *= 2
        val opts = BitmapFactory.Options().apply {
            inSampleSize = sample
            inPreferredConfig = Bitmap.Config.RGB_565
        }
        var bitmap = BitmapFactory.decodeByteArray(src, 0, src.size, opts) ?: return null
        var quality = 85
        var result: ByteArray
        while (true) {
            val out = ByteArrayOutputStream()
            bitmap.compress(Bitmap.CompressFormat.JPEG, quality, out)
            result = out.toByteArray()
            if (result.size <= budget) break
            if (quality > 50) {
                quality -= 15
            } else {
                val w = (bitmap.width * 0.7f).toInt()
                val h = (bitmap.height * 0.7f).toInt()
                if (w < 64 || h < 64) break
                val scaled = Bitmap.createScaledBitmap(bitmap, w, h, true)
                if (scaled !== bitmap) bitmap.recycle()
                bitmap = scaled
                quality = 80
            }
        }
        bitmap.recycle()
        return result
    }

    private fun maxMessageSize(sm: SmsManager): Int = try {
        sm.carrierConfigValues.getInt(SmsManager.MMS_CONFIG_MAX_MESSAGE_SIZE, DEFAULT_MAX_SIZE).takeIf { it > 0 } ?: DEFAULT_MAX_SIZE
    } catch (e: Exception) {
        DEFAULT_MAX_SIZE
    }

    private fun sanitiseName(n: String): String = n.replace(Regex("[^A-Za-z0-9._-]"), "_").take(64).ifEmpty { "file" }

    companion object {
        private const val TAG = "MmsSend"
        const val ACTION_SENT = "org.tether.android.action.MMS_SENT"
        const val EXTRA_REQUEST = "request_id"
        const val SEND_TIMEOUT_MS = 60_000L
        private const val DEFAULT_MAX_SIZE = 300 * 1024
        private const val MAX_DECODE_PX = 2048
        private val requestCodes = AtomicInteger(5000)

        fun describe(code: Int): String = when (code) {
            SmsManager.MMS_ERROR_UNSPECIFIED -> "unspecified MMS error"
            SmsManager.MMS_ERROR_INVALID_APN -> "invalid APN"
            SmsManager.MMS_ERROR_UNABLE_CONNECT_MMS -> "cannot connect to MMS service"
            SmsManager.MMS_ERROR_HTTP_FAILURE -> "MMS HTTP failure"
            SmsManager.MMS_ERROR_IO_ERROR -> "MMS I/O error"
            SmsManager.MMS_ERROR_RETRY -> "MMS retry"
            SmsManager.MMS_ERROR_CONFIGURATION_ERROR -> "MMS configuration error"
            SmsManager.MMS_ERROR_NO_DATA_NETWORK -> "no data network"
            SmsManager.MMS_ERROR_INVALID_SUBSCRIPTION_ID -> "invalid subscription"
            SmsManager.MMS_ERROR_INACTIVE_SUBSCRIPTION -> "inactive subscription"
            SmsManager.MMS_ERROR_DATA_DISABLED -> "mobile data disabled"
            else -> "MMS error $code"
        }
    }
}

/** Receives the MMS sent PendingIntent. */
class MmsSentReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != MmsSender.ACTION_SENT) return
        val requestId = intent.getStringExtra(MmsSender.EXTRA_REQUEST) ?: return
        org.tether.android.AppGraph.mmsSender.onResult(requestId, resultCode)
    }
}
