// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.notifications

import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.graphics.drawable.Icon
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import android.util.LruCache
import androidx.core.app.NotificationCompat
import org.tether.android.core.Settings
import org.tether.android.core.TLog
import org.tether.android.features.blobs.BlobStore
import org.tether.proto.v1.NotificationAction
import org.tether.proto.v1.NotificationMessage
import org.tether.proto.v1.NotificationPosted

/**
 * Converts a [StatusBarNotification] to the wire [NotificationPosted] and applies the
 * filtering rules from docs/reference/protocol.md "Notification filtering on the phone".
 */
class NotificationMapper(private val context: Context, private val icons: BlobStore) {
    private val pm: PackageManager = context.packageManager
    private val appLabels = LruCache<String, String>(256)

    /** True if this notification must not be forwarded. */
    fun shouldSkip(sbn: StatusBarNotification, settings: Settings?): Boolean {
        val n = sbn.notification
        if (sbn.packageName == context.packageName) return true
        if (n.flags and Notification.FLAG_GROUP_SUMMARY != 0) return true
        if (n.category == Notification.CATEGORY_TRANSPORT) return true
        val includeOngoing = settings?.includeOngoing ?: false
        val ongoing = n.flags and Notification.FLAG_ONGOING_EVENT != 0 ||
            n.flags and Notification.FLAG_FOREGROUND_SERVICE != 0
        if (ongoing && !includeOngoing) return true
        if (settings != null && sbn.packageName in settings.blockedPackages) return true
        return false
    }

    fun map(sbn: StatusBarNotification, ranking: NotificationListenerService.Ranking?, update: Boolean): NotificationPosted {
        val n = sbn.notification
        val extras = n.extras
        fun text(key: String): String = extras.getCharSequence(key)?.toString().orEmpty()

        val messaging = runCatching { NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(n) }.getOrNull()
        val messages = messaging?.messages.orEmpty().map { m ->
            val sender = m.person?.name?.toString() ?: ""
            NotificationMessage(
                sender = sender,
                text = m.text?.toString().orEmpty(),
                ts_ms = m.timestamp,
                from_self = sender.isEmpty() || sender == messaging?.user?.name?.toString(),
            )
        }
        val conversationTitle = NotificationText.firstNonBlank(
            messaging?.conversationTitle?.toString(),
            text(Notification.EXTRA_CONVERSATION_TITLE),
            // Group chats of apps that target P+ keep the title here when the style hides it.
            text(EXTRA_HIDDEN_CONVERSATION_TITLE),
        )

        val actions = n.actions.orEmpty().mapIndexed { index, a ->
            val remoteInputs = a.remoteInputs.orEmpty()
            val free = remoteInputs.firstOrNull { it.allowFreeFormInput } ?: remoteInputs.firstOrNull()
            NotificationAction(
                index = index,
                title = a.title?.toString().orEmpty(),
                remote_input = free != null && free.allowFreeFormInput,
                result_key = free?.resultKey.orEmpty(),
                placeholder = free?.label?.toString().orEmpty(),
            )
        }

        // "Silent" = the channel will not make sound/vibrate (importance ≤ LOW) or the ranking says ambient.
        // Without a ranking (should not happen for a bound listener) assume alerting.
        val silent = ranking?.let { r ->
            r.isAmbient || (r.channel?.importance ?: NotificationManager.IMPORTANCE_DEFAULT) <= NotificationManager.IMPORTANCE_LOW
        } ?: false

        return NotificationPosted(
            key = sbn.key,
            package_ = sbn.packageName,
            app_name = appLabel(sbn),
            title = text(Notification.EXTRA_TITLE).ifEmpty { text(Notification.EXTRA_TITLE_BIG) },
            text = text(Notification.EXTRA_TEXT),
            big_text = text(Notification.EXTRA_BIG_TEXT),
            sub_text = text(Notification.EXTRA_SUB_TEXT),
            when_ms = if (n.`when` > 0) n.`when` else sbn.postTime,
            category = n.category.orEmpty(),
            ongoing = n.flags and Notification.FLAG_ONGOING_EVENT != 0,
            clearable = sbn.isClearable,
            silent = silent,
            conversation = messaging != null,
            icon_hash = notificationIconHash(sbn),
            app_icon_hash = appIconHash(sbn.packageName),
            actions = actions,
            messages = messages,
            has_content_intent = n.contentIntent != null,
            update = update,
            group_key = sbn.groupKey.orEmpty(),
            conversation_title = conversationTitle,
        )
    }

    /**
     * `app_name` is never empty: the app's label; else the label of the `ApplicationInfo`
     * the system attaches to every notification (covers apps this user cannot look up,
     * e.g. a work profile); else the package name.
     */
    fun appLabel(sbn: StatusBarNotification): String {
        val pkg = sbn.packageName
        appLabels.get(pkg)?.let { return it }
        val fromPm = try {
            pm.getApplicationLabel(pm.getApplicationInfo(pkg, 0)).toString()
        } catch (_: PackageManager.NameNotFoundException) {
            null
        }
        val fromNotification = if (fromPm.isNullOrBlank()) {
            runCatching {
                sbn.notification.extras.getParcelable(EXTRA_BUILDER_APPLICATION_INFO, ApplicationInfo::class.java)
                    ?.let { pm.getApplicationLabel(it).toString() }
            }.getOrNull()
        } else null
        val label = NotificationText.appName(fromPm, fromNotification, pkg)
        // The package name is a stopgap, not a label: look again next time.
        if (label != pkg) appLabels.put(pkg, label)
        return label
    }

    /** largeIcon → smallIcon (tinted) → app icon. Empty if nothing could be rendered. */
    private fun notificationIconHash(sbn: StatusBarNotification): String {
        val n = sbn.notification
        n.getLargeIcon()?.let { icon ->
            renderIcon(icon, sbn.packageName, tint = null)?.let { return it }
        }
        n.smallIcon?.let { icon ->
            val tint = if (n.color != 0) n.color else DEFAULT_SMALL_TINT
            renderIcon(icon, sbn.packageName, tint)?.let { return it }
        }
        return appIconHash(sbn.packageName)
    }

    private fun renderIcon(icon: Icon, pkg: String, tint: Int?): String? {
        val stableKey = when (icon.type) {
            Icon.TYPE_RESOURCE -> "res:${icon.resPackage}:${icon.resId}:${tint ?: 0}"
            Icon.TYPE_URI, Icon.TYPE_URI_ADAPTIVE_BITMAP -> "uri:${icon.uri}:${tint ?: 0}"
            else -> null
        }
        stableKey?.let { icons.hashForKey(it) }?.let { return it }
        return try {
            val drawable = icon.loadDrawable(context) ?: return null
            if (tint != null) drawable.setTint(tint)
            val png = icons.render(drawable.mutate())
            icons.put(png).also { hash -> stableKey?.let { icons.rememberKey(it, hash) } }
        } catch (e: Exception) {
            TLog.d(TAG, "icon render failed for $pkg: ${e.message}")
            null
        }
    }

    fun appIconHash(pkg: String): String {
        val key = "app:$pkg"
        icons.hashForKey(key)?.let { return it }
        return try {
            val drawable = pm.getApplicationIcon(pkg)
            icons.put(icons.render(drawable)).also { icons.rememberKey(key, it) }
        } catch (e: Exception) {
            ""
        }
    }

    private companion object {
        const val TAG = "NotifMap"
        const val DEFAULT_SMALL_TINT = 0xFF5F6368.toInt()

        // Notification.EXTRA_BUILDER_APPLICATION_INFO / EXTRA_HIDDEN_CONVERSATION_TITLE (hidden constants, stable keys).
        const val EXTRA_BUILDER_APPLICATION_INFO = "android.appInfo"
        const val EXTRA_HIDDEN_CONVERSATION_TITLE = "android.hiddenConversationTitle"
    }
}

/** Text rules of the notification mirror, platform-free for unit tests. */
object NotificationText {
    /** The app's label, never empty: [label], else [labelFromNotification], else the package name. */
    fun appName(label: String?, labelFromNotification: String?, packageName: String): String =
        firstNonBlank(label, labelFromNotification).ifEmpty { packageName }

    fun firstNonBlank(vararg candidates: String?): String =
        candidates.firstOrNull { !it.isNullOrBlank() }?.trim().orEmpty()
}
