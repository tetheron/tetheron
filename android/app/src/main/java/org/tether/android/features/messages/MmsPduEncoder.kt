// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.messages

import java.io.ByteArrayOutputStream

/**
 * Minimal M-Send.req encoder (OMA-TS-MMS_ENC + WSP 8.4 header encoding) for
 * `SmsManager.sendMultimediaMessage`. Produces a `application/vnd.wap.multipart.related`
 * body with a SMIL presentation part first, or `multipart.mixed` when SMIL is off.
 * Pure Kotlin so the byte layout is unit-testable.
 */
object MmsPduEncoder {
    /** One body part. [contentId] without angle brackets; [name] doubles as Content-Location. */
    class Part(val contentType: String, val name: String, val data: ByteArray, val contentId: String = name, val charsetUtf8: Boolean = false)

    class SendRequest(
        val transactionId: String,
        val to: List<String>,
        val subject: String? = null,
        val parts: List<Part>,
        val dateSeconds: Long = System.currentTimeMillis() / 1000,
        val withSmil: Boolean = true,
        /** Address-present-token value; null emits Insert-address-token (the network fills it in). */
        val from: String? = null,
    )

    // Header field names (0x80 | assigned number).
    private const val H_CONTENT_TYPE = 0x84
    private const val H_DATE = 0x85
    private const val H_DELIVERY_REPORT = 0x86
    private const val H_FROM = 0x89
    private const val H_MESSAGE_CLASS = 0x8A
    private const val H_MESSAGE_TYPE = 0x8C
    private const val H_MMS_VERSION = 0x8D
    private const val H_PRIORITY = 0x8F
    private const val H_READ_REPORT = 0x90
    private const val H_SUBJECT = 0x96
    private const val H_TO = 0x97
    private const val H_TRANSACTION_ID = 0x98

    private const val MSG_TYPE_SEND_REQ = 0x80
    private const val MMS_VERSION_1_2 = 0x92
    private const val ADDRESS_PRESENT_TOKEN = 0x80
    private const val INSERT_ADDRESS_TOKEN = 0x81
    private const val MESSAGE_CLASS_PERSONAL = 0x80
    private const val PRIORITY_NORMAL = 0x81
    private const val NO = 0x81
    private const val CHARSET_UTF8 = 106

    // WSP well-known parameters (0x80 | code) and part headers.
    private const val P_CHARSET = 0x81
    private const val P_NAME = 0x85
    private const val P_TYPE = 0x89
    private const val P_START = 0x8A
    private const val PH_CONTENT_LOCATION = 0x8E
    private const val PH_CONTENT_ID = 0xC0

    private val WELL_KNOWN_TYPES = mapOf(
        "text/plain" to 0x03,
        "text/x-vcard" to 0x07,
        "image/gif" to 0x1D,
        "image/jpeg" to 0x1E,
        "image/png" to 0x20,
        "application/vnd.wap.multipart.mixed" to 0x23,
        "application/vnd.wap.multipart.related" to 0x33,
    )

    const val SMIL_CONTENT_ID = "smil"
    const val SMIL_NAME = "smil.xml"

    fun encode(req: SendRequest): ByteArray {
        require(req.to.isNotEmpty()) { "at least one recipient" }
        val out = ByteArrayOutputStream(1024 + req.parts.sumOf { it.data.size })

        out.write(H_MESSAGE_TYPE); out.write(MSG_TYPE_SEND_REQ)
        out.write(H_TRANSACTION_ID); writeTextString(out, req.transactionId.ifEmpty { "T${req.dateSeconds}" })
        out.write(H_MMS_VERSION); out.write(MMS_VERSION_1_2)
        out.write(H_DATE); writeLongInteger(out, req.dateSeconds)
        out.write(H_FROM)
        if (req.from == null) {
            writeValueLength(out, 1); out.write(INSERT_ADDRESS_TOKEN)
        } else {
            val enc = encodedString(toAddress(req.from))
            writeValueLength(out, 1 + enc.size); out.write(ADDRESS_PRESENT_TOKEN); out.write(enc)
        }
        for (addr in req.to) {
            out.write(H_TO); out.write(encodedString(toAddress(addr)))
        }
        req.subject?.takeIf { it.isNotBlank() }?.let { subject ->
            out.write(H_SUBJECT); out.write(encodedString(subject, utf8 = true))
        }
        out.write(H_MESSAGE_CLASS); out.write(MESSAGE_CLASS_PERSONAL)
        out.write(H_PRIORITY); out.write(PRIORITY_NORMAL)
        out.write(H_DELIVERY_REPORT); out.write(NO)
        out.write(H_READ_REPORT); out.write(NO)

        val parts = if (req.withSmil) listOf(smilPart(req.parts)) + req.parts else req.parts
        out.write(H_CONTENT_TYPE)
        val ct = ByteArrayOutputStream()
        if (req.withSmil) {
            ct.write(WELL_KNOWN_TYPES.getValue("application/vnd.wap.multipart.related") or 0x80)
            ct.write(P_TYPE); writeTextString(ct, "application/smil")
            ct.write(P_START); writeTextString(ct, "<$SMIL_CONTENT_ID>")
        } else {
            ct.write(WELL_KNOWN_TYPES.getValue("application/vnd.wap.multipart.mixed") or 0x80)
        }
        writeValueLength(out, ct.size()); out.write(ct.toByteArray())

        writeUintvar(out, parts.size)
        for (p in parts) {
            val headers = ByteArrayOutputStream()
            headers.write(partContentType(p))
            headers.write(PH_CONTENT_ID); writeQuotedString(headers, "<${p.contentId}>")
            headers.write(PH_CONTENT_LOCATION); writeTextString(headers, p.name)
            writeUintvar(out, headers.size())
            writeUintvar(out, p.data.size)
            out.write(headers.toByteArray())
            out.write(p.data)
        }
        return out.toByteArray()
    }

    /** A simple one-slide SMIL presentation referencing every part by Content-Location. */
    fun smil(parts: List<Part>): String {
        val sb = StringBuilder()
        sb.append("<smil><head><layout><root-layout width=\"320px\" height=\"480px\"/>")
        sb.append("<region id=\"Image\" left=\"0\" top=\"0\" width=\"100%\" height=\"80%\" fit=\"meet\"/>")
        sb.append("<region id=\"Text\" left=\"0\" top=\"80%\" width=\"100%\" height=\"20%\" fit=\"scroll\"/>")
        sb.append("</layout></head><body><par dur=\"5000ms\">")
        for (p in parts) {
            val src = xmlEscape(p.name)
            when {
                p.contentType.startsWith("image/") -> sb.append("<img src=\"$src\" region=\"Image\"/>")
                p.contentType.startsWith("video/") -> sb.append("<video src=\"$src\" region=\"Image\"/>")
                p.contentType.startsWith("audio/") -> sb.append("<audio src=\"$src\"/>")
                p.contentType.startsWith("text/plain") -> sb.append("<text src=\"$src\" region=\"Text\"/>")
                else -> sb.append("<ref src=\"$src\"/>")
            }
        }
        sb.append("</par></body></smil>")
        return sb.toString()
    }

    private fun smilPart(parts: List<Part>) =
        Part("application/smil", SMIL_NAME, smil(parts).toByteArray(Charsets.UTF_8), contentId = SMIL_CONTENT_ID, charsetUtf8 = true)

    private fun partContentType(p: Part): ByteArray {
        val media = ByteArrayOutputStream()
        val wk = WELL_KNOWN_TYPES[p.contentType.lowercase()]
        if (wk != null) media.write(wk or 0x80) else writeTextString(media, p.contentType)
        if (p.charsetUtf8) {
            media.write(P_CHARSET); media.write(CHARSET_UTF8 or 0x80)
        }
        media.write(P_NAME); writeTextString(media, p.name)
        val out = ByteArrayOutputStream()
        writeValueLength(out, media.size())
        out.write(media.toByteArray())
        return out.toByteArray()
    }

    /** Numbers get the PLMN type suffix; e-mail and other ids are sent verbatim. */
    fun toAddress(raw: String): String {
        val w = Addresses.forWire(raw)
        return if (Addresses.looksNumeric(w)) "$w/TYPE=PLMN" else w
    }

    // ---- WSP primitives ---------------------------------------------------------------

    /** Text-string: bytes + NUL, with a 0x7F quote when the first byte is ≥ 0x80. */
    fun writeTextString(out: ByteArrayOutputStream, s: String) {
        val b = s.toByteArray(Charsets.UTF_8)
        if (b.isNotEmpty() && (b[0].toInt() and 0xFF) >= 0x80) out.write(0x7F)
        out.write(b)
        out.write(0)
    }

    /** Quoted-string: 0x22 + text + NUL (no closing quote on the wire). */
    fun writeQuotedString(out: ByteArrayOutputStream, s: String) {
        out.write(0x22)
        out.write(s.toByteArray(Charsets.UTF_8))
        out.write(0)
    }

    /** Encoded-string-value: plain text-string for ASCII, else Value-length + Char-set(utf-8) + text-string. */
    fun encodedString(s: String, utf8: Boolean = false): ByteArray {
        val out = ByteArrayOutputStream()
        val needsCharset = utf8 || s.any { it.code >= 0x80 }
        if (!needsCharset) {
            writeTextString(out, s)
        } else {
            val body = ByteArrayOutputStream()
            body.write(CHARSET_UTF8 or 0x80)
            writeTextString(body, s)
            writeValueLength(out, body.size())
            out.write(body.toByteArray())
        }
        return out.toByteArray()
    }

    /** Value-length: Short-length (0..30) or 0x1F + Uintvar. */
    fun writeValueLength(out: ByteArrayOutputStream, len: Int) {
        if (len <= 30) out.write(len) else {
            out.write(0x1F)
            writeUintvar(out, len)
        }
    }

    /** Long-integer: Short-length + big-endian bytes (no leading zeros). */
    fun writeLongInteger(out: ByteArrayOutputStream, value: Long) {
        var v = value
        val bytes = ArrayList<Int>()
        do {
            bytes.add(0, (v and 0xFF).toInt())
            v = v ushr 8
        } while (v != 0L)
        out.write(bytes.size)
        bytes.forEach { out.write(it) }
    }

    fun writeUintvar(out: ByteArrayOutputStream, value: Int) {
        require(value >= 0)
        val groups = ArrayList<Int>()
        var v = value
        do {
            groups.add(0, v and 0x7F)
            v = v ushr 7
        } while (v != 0)
        for (i in groups.indices) out.write(if (i < groups.size - 1) groups[i] or 0x80 else groups[i])
    }

    private fun xmlEscape(s: String) = s.replace("&", "&amp;").replace("<", "&lt;").replace("\"", "&quot;")
}
