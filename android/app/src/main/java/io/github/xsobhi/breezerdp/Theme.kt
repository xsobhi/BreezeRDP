package io.github.xsobhi.breezerdp

import androidx.compose.animation.core.tween
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** The blue of the icon. The same in both themes, always under white. */
val Brand = Color(0xFF1C55D3)

/** What floats over a foreign desktop is dark in both themes: it must hold on any picture. */
val Ink = Color(0xFF111927)

private val light = lightColorScheme(
    primary = Brand, onPrimary = Color.White,
    primaryContainer = Color(0xFFDCE6FC), onPrimaryContainer = Color(0xFF0B2C73),
    secondary = Color(0xFF45536B), onSecondary = Color.White,
    secondaryContainer = Color(0xFFDCE6FC), onSecondaryContainer = Color(0xFF0B2C73),
    tertiary = Color(0xFF0B7587), onTertiary = Color.White,
    background = Color(0xFFF6F8FB), onBackground = Color(0xFF101828),
    surface = Color(0xFFF6F8FB), onSurface = Color(0xFF101828),
    surfaceVariant = Color(0xFFE6EBF3), onSurfaceVariant = Color(0xFF526079),
    surfaceContainerLowest = Color.White, surfaceContainerLow = Color.White,
    surfaceContainer = Color(0xFFECF0F6), surfaceContainerHigh = Color(0xFFE6EBF3),
    surfaceContainerHighest = Color(0xFFDEE5EF),
    inverseSurface = Ink, inverseOnSurface = Color(0xFFE9EEF6), inversePrimary = Color(0xFF9DBDFF),
    outline = Color(0xFF7685A0), outlineVariant = Color(0xFFD3DBE7),
    error = Color(0xFFB9271E), onError = Color.White,
    errorContainer = Color(0xFFFCE5E2), onErrorContainer = Color(0xFF6B150F),
    surfaceTint = Color.Transparent,
)

private val dark = darkColorScheme(
    primary = Color(0xFF9DBDFF), onPrimary = Color(0xFF06225C),
    primaryContainer = Color(0xFF1E3F8C), onPrimaryContainer = Color(0xFFDDE7FF),
    secondary = Color(0xFFB3C0D6), onSecondary = Color(0xFF1B2638),
    secondaryContainer = Color(0xFF1E3F8C), onSecondaryContainer = Color(0xFFDDE7FF),
    tertiary = Color(0xFF6FD3E3), onTertiary = Color(0xFF00363F),
    background = Color(0xFF0C121C), onBackground = Color(0xFFE6EBF4),
    surface = Color(0xFF0C121C), onSurface = Color(0xFFE6EBF4),
    surfaceVariant = Color(0xFF1D2738), onSurfaceVariant = Color(0xFF9FACC2),
    surfaceContainerLowest = Color(0xFF080D15), surfaceContainerLow = Color(0xFF141C29),
    surfaceContainer = Color(0xFF192231), surfaceContainerHigh = Color(0xFF1F2A3B),
    surfaceContainerHighest = Color(0xFF29364A),
    inverseSurface = Color(0xFFE6EBF4), inverseOnSurface = Ink, inversePrimary = Brand,
    outline = Color(0xFF74839D), outlineVariant = Color(0xFF2B374A),
    error = Color(0xFFFFB1A8), onError = Color(0xFF5E0F0A),
    errorContainer = Color(0xFF571A15), onErrorContainer = Color(0xFFFFDAD5),
    surfaceTint = Color.Transparent,
)

private val shapes = Shapes(
    extraSmall = RoundedCornerShape(10.dp), small = RoundedCornerShape(10.dp), medium = RoundedCornerShape(14.dp),
    large = RoundedCornerShape(18.dp), extraLarge = RoundedCornerShape(24.dp),
)

// The phone's own typeface, as its person set it up; even figures, so addresses and rates stand still.
private fun types(rightToLeft: Boolean): Typography {
    // The words are English for now: on a phone that reads from the right they stand there, but keep their own order.
    val align = if (rightToLeft) TextAlign.Right else TextAlign.Unspecified
    val direction = if (rightToLeft) TextDirection.ContentOrLtr else TextDirection.Unspecified
    fun type(size: Int, line: Int, weight: FontWeight, spacing: Double = 0.0) = TextStyle(
        fontSize = size.sp, lineHeight = line.sp, fontWeight = weight, letterSpacing = spacing.sp, fontFeatureSettings = "tnum",
        textAlign = align, textDirection = direction,
    )
    return Typography(
        displaySmall = type(34, 40, FontWeight.SemiBold, -0.6),
        headlineSmall = type(26, 32, FontWeight.SemiBold, -0.3),
        titleLarge = type(21, 27, FontWeight.SemiBold, -0.2),
        titleMedium = type(17, 23, FontWeight.Medium, -0.1),
        titleSmall = type(14, 20, FontWeight.SemiBold),
        bodyLarge = type(16, 23, FontWeight.Normal),
        bodyMedium = type(14, 20, FontWeight.Normal),
        bodySmall = type(13, 18, FontWeight.Normal),
        labelLarge = type(15, 20, FontWeight.SemiBold),
        labelMedium = type(13, 18, FontWeight.Medium),
        labelSmall = type(12, 16, FontWeight.Medium),
    )
}

private val typography = types(false)
private val mirrored = types(true)

/** Every movement of this app takes this long, or none at all with "remove animations". */
fun <T> quick() = tween<T>(180)

@Composable
fun BreezeTheme(content: @Composable () -> Unit) =
    MaterialTheme(if (isSystemInDarkTheme()) dark else light, shapes, if (LocalLayoutDirection.current == LayoutDirection.Rtl) mirrored else typography, content)
