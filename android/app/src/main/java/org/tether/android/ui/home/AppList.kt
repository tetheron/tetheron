// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.ui.home

import android.content.Intent
import android.content.pm.PackageManager
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.material3.Card
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.core.graphics.drawable.toBitmap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.tether.android.R

data class AppEntry(val packageName: String, val label: String, val recent: Boolean)

/** Launchable apps plus any package that posted a notification recently, with per-app switches. */
fun LazyListScope.appListItems(
    blocked: Set<String>,
    recent: Set<String>,
    onToggle: (String, Boolean) -> Unit,
) {
    item(key = "apps") {
        val context = LocalContext.current
        val apps by produceState<List<AppEntry>?>(initialValue = null, recent) {
            value = withContext(Dispatchers.IO) { loadApps(context.packageManager, recent) }
        }
        val list = apps
        if (list == null) {
            LinearProgressIndicator(Modifier.fillMaxWidth())
        } else {
            Card(Modifier.fillMaxWidth()) {
                Column {
                    list.forEachIndexed { index, app ->
                        AppRow(app, enabled = app.packageName !in blocked, onToggle = { onToggle(app.packageName, it) })
                        if (index < list.lastIndex) androidx.compose.material3.HorizontalDivider()
                    }
                }
            }
        }
    }
}

@Composable
private fun AppRow(app: AppEntry, enabled: Boolean, onToggle: (Boolean) -> Unit) {
    val context = LocalContext.current
    val icon by produceState<ImageBitmap?>(initialValue = null, app.packageName) {
        value = withContext(Dispatchers.IO) {
            runCatching { context.packageManager.getApplicationIcon(app.packageName).toBitmap(96, 96).asImageBitmap() }.getOrNull()
        }
    }
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        icon?.let { Image(it, contentDescription = null, modifier = Modifier.size(32.dp)) } ?: Spacer(Modifier.size(32.dp))
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(app.label, style = MaterialTheme.typography.bodyLarge)
            if (app.recent) Text(stringResource(R.string.home_app_recent), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Switch(checked = enabled, onCheckedChange = onToggle)
    }
}

private fun loadApps(pm: PackageManager, recent: Set<String>): List<AppEntry> {
    val launcher = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
    val launchable = pm.queryIntentActivities(launcher, PackageManager.ResolveInfoFlags.of(0))
        .map { it.activityInfo.packageName }
        .toSet()
    val packages = (launchable + recent).filter { it != "org.tether.android" }
    return packages.map { pkg ->
        val label = try {
            pm.getApplicationLabel(pm.getApplicationInfo(pkg, 0)).toString()
        } catch (_: PackageManager.NameNotFoundException) {
            pkg
        }
        AppEntry(pkg, label, recent = pkg in recent)
    }.sortedWith(compareByDescending<AppEntry> { it.recent }.thenBy { it.label.lowercase() })
}
