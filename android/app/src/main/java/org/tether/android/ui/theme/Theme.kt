// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.ui.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext

private val Teal = Color(0xFF1B6B7D)
private val TealDark = Color(0xFF8FD3E3)

private val LightScheme = lightColorScheme(primary = Teal, secondary = Color(0xFF4A6268))
private val DarkScheme = darkColorScheme(primary = TealDark, secondary = Color(0xFFB1CBD1))

@Composable
fun TetherTheme(useDynamicColor: Boolean = true, content: @Composable () -> Unit) {
    val dark = isSystemInDarkTheme()
    val scheme = when {
        useDynamicColor -> {
            val ctx = LocalContext.current
            if (dark) dynamicDarkColorScheme(ctx) else dynamicLightColorScheme(ctx)
        }
        dark -> DarkScheme
        else -> LightScheme
    }
    MaterialTheme(colorScheme = scheme, content = content)
}
