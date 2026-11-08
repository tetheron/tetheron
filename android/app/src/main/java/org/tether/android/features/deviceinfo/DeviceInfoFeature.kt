// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.deviceinfo

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.telephony.SubscriptionManager
import org.tether.android.core.TLog
import org.tether.android.transport.Feature
import org.tether.android.transport.Session
import org.tether.proto.v1.DeviceInfo
import org.tether.proto.v1.Envelope

/** Sends [DeviceInfo] once per paired connection. */
class DeviceInfoFeature(private val context: Context) : Feature {

    fun current(): DeviceInfo = DeviceInfo(
        model = Build.MODEL,
        manufacturer = Build.MANUFACTURER,
        os_version = "Android ${Build.VERSION.RELEASE}",
        sdk_int = Build.VERSION.SDK_INT,
        phone_number = phoneNumberIfPermitted(),
    )

    /** Only when READ_PHONE_NUMBERS was granted out of band (M1 never requests it). */
    private fun phoneNumberIfPermitted(): String {
        val granted = context.checkSelfPermission(Manifest.permission.READ_PHONE_NUMBERS) == PackageManager.PERMISSION_GRANTED
        if (!granted) return ""
        return try {
            val sm = context.getSystemService(Context.TELEPHONY_SUBSCRIPTION_SERVICE) as SubscriptionManager
            val subId = SubscriptionManager.getDefaultSubscriptionId()
            if (subId == SubscriptionManager.INVALID_SUBSCRIPTION_ID) "" else sm.getPhoneNumber(subId)
        } catch (e: SecurityException) {
            TLog.d(TAG, "phone number unavailable: ${e.message}")
            ""
        } catch (e: Exception) {
            ""
        }
    }

    override suspend fun onPaired(session: Session) {
        if (session.peer?.has("deviceinfo") != true) return
        val info = current()
        session.send { seq -> Envelope(seq = seq, device_info = info) }
    }

    private companion object {
        const val TAG = "DeviceInfo"
    }
}
