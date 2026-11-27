package com.buusfury.remaster.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

val SaiyanGold = Color(0xFFFCC838)
val KiCyan = Color(0xFF38B6FF)
val DeepTwilight = Color(0xFF0A0F22)
val CardNavy = Color(0xFF141E42)
val AccentAmber = Color(0xFFE89824)

private val BuusDarkColors = darkColorScheme(
    primary = SaiyanGold,
    onPrimary = Color(0xFF1E1400),
    secondary = KiCyan,
    onSecondary = Color(0xFF001C30),
    tertiary = AccentAmber,
    background = DeepTwilight,
    onBackground = Color(0xFFF0F4FF),
    surface = CardNavy,
    onSurface = Color(0xFFF0F4FF),
    surfaceVariant = Color(0xFF1D2C5C),
    onSurfaceVariant = Color(0xFFB8C8E8),
    outline = Color(0xFF5A78B8),
)

@Composable
fun BuusFuryTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = BuusDarkColors,
        content = content,
    )
}
