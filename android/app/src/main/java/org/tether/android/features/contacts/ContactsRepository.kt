// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.contacts

import android.content.ContentResolver
import android.content.ContentUris
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.provider.ContactsContract
import org.tether.android.core.TLog
import java.io.ByteArrayOutputStream

/**
 * Reads the contacts provider into [VCardWriter.Contact]s. uid = lookup key, version =
 * `CONTACT_LAST_UPDATED_TIMESTAMP`. Blocking; call on Dispatchers.IO.
 */
class ContactsRepository(context: Context) {
    private val cr: ContentResolver = context.contentResolver

    class Summary(val contactId: Long, val lookup: String, val version: Long, val displayName: String, val starred: Boolean, val hasPhoto: Boolean)

    /** Every visible contact with a display name, keyed by lookup key. */
    fun summaries(): Map<String, Summary> {
        val out = LinkedHashMap<String, Summary>()
        val projection = arrayOf(
            ContactsContract.Contacts._ID,
            ContactsContract.Contacts.LOOKUP_KEY,
            ContactsContract.Contacts.CONTACT_LAST_UPDATED_TIMESTAMP,
            ContactsContract.Contacts.DISPLAY_NAME_PRIMARY,
            ContactsContract.Contacts.STARRED,
            ContactsContract.Contacts.PHOTO_ID,
        )
        try {
            cr.query(ContactsContract.Contacts.CONTENT_URI, projection, null, null, null)?.use { c ->
                while (c.moveToNext()) {
                    val lookup = c.getString(1) ?: continue
                    val name = c.getString(3) ?: continue
                    out[lookup] = Summary(
                        contactId = c.getLong(0), lookup = lookup, version = c.getLong(2), displayName = name,
                        starred = c.getInt(4) != 0, hasPhoto = !c.isNull(5) && c.getLong(5) > 0,
                    )
                }
            }
        } catch (e: SecurityException) {
            TLog.w(TAG, "contacts query denied: ${e.message}")
        }
        return out
    }

    /**
     * Loads phones, e-mails, structured names, organisations and notes for [contactIds]
     * in batches of one IN-query each and builds the vCard models with a thumbnail.
     */
    fun load(summaries: Collection<Summary>): List<VCardWriter.Contact> {
        if (summaries.isEmpty()) return emptyList()
        val byId = summaries.associateBy { it.contactId }
        val tels = HashMap<Long, MutableList<VCardWriter.Tel>>()
        val emails = HashMap<Long, MutableList<VCardWriter.Email>>()
        val names = HashMap<Long, VCardWriter.Name>()
        val orgs = HashMap<Long, String>()
        val notes = HashMap<Long, String>()
        val projection = arrayOf(
            ContactsContract.Data.CONTACT_ID, ContactsContract.Data.MIMETYPE,
            ContactsContract.Data.DATA1, ContactsContract.Data.DATA2, ContactsContract.Data.DATA3,
            ContactsContract.Data.DATA4, ContactsContract.Data.DATA5, ContactsContract.Data.DATA6,
        )
        for (chunk in byId.keys.chunked(400)) {
            val sel = "${ContactsContract.Data.CONTACT_ID} IN (${chunk.joinToString(",")}) AND ${ContactsContract.Data.MIMETYPE} IN (?,?,?,?,?)"
            val args = arrayOf(PHONE, EMAIL, NAME, ORG, NOTE)
            try {
                cr.query(ContactsContract.Data.CONTENT_URI, projection, sel, args, null)?.use { c ->
                    while (c.moveToNext()) {
                        val id = c.getLong(0)
                        val d1 = c.getString(2).orEmpty()
                        when (c.getString(1)) {
                            PHONE -> if (d1.isNotBlank()) {
                                tels.getOrPut(id) { ArrayList() } += VCardWriter.Tel(d1.trim(), VCardWriter.telTypes(c.getInt(3), c.getString(4)))
                            }
                            EMAIL -> if (d1.isNotBlank()) {
                                emails.getOrPut(id) { ArrayList() } += VCardWriter.Email(d1.trim(), VCardWriter.emailTypes(c.getInt(3), c.getString(4)))
                            }
                            NAME -> names[id] = VCardWriter.Name(
                                family = c.getString(4).orEmpty(), given = c.getString(3).orEmpty(), middle = c.getString(6).orEmpty(),
                                prefix = c.getString(5).orEmpty(), suffix = c.getString(7).orEmpty(),
                            )
                            ORG -> if (d1.isNotBlank()) orgs[id] = d1.trim()
                            NOTE -> if (d1.isNotBlank()) notes[id] = d1.trim()
                        }
                    }
                }
            } catch (e: SecurityException) {
                TLog.w(TAG, "contacts data query denied: ${e.message}")
                return emptyList()
            }
        }
        return summaries.map { s ->
            VCardWriter.Contact(
                uid = s.lookup,
                displayName = s.displayName,
                name = names[s.contactId]?.takeIf { it.family.isNotEmpty() || it.given.isNotEmpty() },
                tels = tels[s.contactId].orEmpty().distinctBy { it.number },
                emails = emails[s.contactId].orEmpty().distinctBy { it.address.lowercase() },
                photoJpeg = if (s.hasPhoto) photo(s.contactId) else null,
                starred = s.starred,
                organisation = orgs[s.contactId].orEmpty(),
                note = notes[s.contactId].orEmpty(),
            )
        }
    }

    /** Thumbnail scaled to ≤ [PHOTO_PX] px as JPEG q85, or null. */
    private fun photo(contactId: Long): ByteArray? = try {
        val uri = ContentUris.withAppendedId(ContactsContract.Contacts.CONTENT_URI, contactId)
        ContactsContract.Contacts.openContactPhotoInputStream(cr, uri, false)?.use { input ->
            val bmp = BitmapFactory.decodeStream(input) ?: return null
            val scale = PHOTO_PX.toFloat() / maxOf(bmp.width, bmp.height).coerceAtLeast(1)
            val scaled = if (scale < 1f) Bitmap.createScaledBitmap(bmp, (bmp.width * scale).toInt().coerceAtLeast(1), (bmp.height * scale).toInt().coerceAtLeast(1), true) else bmp
            val out = ByteArrayOutputStream(16 * 1024)
            scaled.compress(Bitmap.CompressFormat.JPEG, 85, out)
            if (scaled !== bmp) scaled.recycle()
            bmp.recycle()
            out.toByteArray()
        }
    } catch (e: Exception) {
        null
    }

    private companion object {
        const val TAG = "ContactsRepo"
        const val PHOTO_PX = 256
        const val PHONE = ContactsContract.CommonDataKinds.Phone.CONTENT_ITEM_TYPE
        const val EMAIL = ContactsContract.CommonDataKinds.Email.CONTENT_ITEM_TYPE
        const val NAME = ContactsContract.CommonDataKinds.StructuredName.CONTENT_ITEM_TYPE
        const val ORG = ContactsContract.CommonDataKinds.Organization.CONTENT_ITEM_TYPE
        const val NOTE = ContactsContract.CommonDataKinds.Note.CONTENT_ITEM_TYPE
    }
}
