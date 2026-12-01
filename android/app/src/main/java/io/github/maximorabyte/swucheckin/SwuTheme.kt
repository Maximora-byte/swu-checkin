package io.github.maximorabyte.swucheckin

import android.app.Activity
import androidx.core.view.WindowCompat
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val LightColors = lightColorScheme(
    primary = Color(0xFF005CB8), onPrimary = Color.White,
    primaryContainer = Color(0xFFDBEAFF), onPrimaryContainer = Color(0xFF103560),
    secondary = Color(0xFF45617C), onSecondary = Color.White,
    secondaryContainer = Color(0xFFEAF1FB), onSecondaryContainer = Color(0xFF28405C),
    tertiary = Color(0xFF8A652C), tertiaryContainer = Color(0xFFFFEDCE),
    onTertiaryContainer = Color(0xFF624819),
    background = Color(0xFFF3F6FB), onBackground = Color(0xFF172C43),
    surface = Color(0xFFFFFFFF), onSurface = Color(0xFF172C43),
    surfaceVariant = Color(0xFFEAF0F7), onSurfaceVariant = Color(0xFF53657A),
    outline = Color(0xFF718398), outlineVariant = Color(0xFFD8E2EE),
    surfaceContainer = Color(0xFFEAF0F7), surfaceContainerHigh = Color(0xFFE5ECF5),
    error = Color(0xFFAD3E38), errorContainer = Color(0xFFFFE9E5),
    onErrorContainer = Color(0xFF7A2D28),
)

private val DarkColors = darkColorScheme(
    primary = Color(0xFFA4CAFF), onPrimary = Color(0xFF002F60),
    primaryContainer = Color(0xFF173C68), onPrimaryContainer = Color(0xFFD8E9FF),
    secondary = Color(0xFFB3CCE8), onSecondary = Color(0xFF193149),
    secondaryContainer = Color(0xFF293B50), onSecondaryContainer = Color(0xFFDDEBFA),
    tertiary = Color(0xFFDFC394), tertiaryContainer = Color(0xFF4A3B22),
    onTertiaryContainer = Color(0xFFF4DEB6),
    background = Color(0xFF101821), onBackground = Color(0xFFE2ECF8),
    surface = Color(0xFF1A2735), onSurface = Color(0xFFE2ECF8),
    surfaceVariant = Color(0xFF233447), onSurfaceVariant = Color(0xFFB5C5D8),
    outline = Color(0xFF8799AD), outlineVariant = Color(0xFF35485C),
    surfaceContainer = Color(0xFF1A2735), surfaceContainerHigh = Color(0xFF233447),
    error = Color(0xFFFFB4A8), errorContainer = Color(0xFF50302B),
    onErrorContainer = Color(0xFFFFDAD3),
)

private val SwuTypography = Typography(
    headlineMedium = TextStyle(fontFamily = FontFamily.SansSerif, fontWeight = FontWeight.Bold,
        fontSize = 28.sp, lineHeight = 36.sp),
    titleLarge = TextStyle(fontFamily = FontFamily.SansSerif, fontWeight = FontWeight.SemiBold,
        fontSize = 21.sp, lineHeight = 29.sp),
    titleMedium = TextStyle(fontFamily = FontFamily.SansSerif, fontWeight = FontWeight.SemiBold,
        fontSize = 17.sp, lineHeight = 25.sp),
    bodyLarge = TextStyle(fontFamily = FontFamily.SansSerif, fontSize = 15.sp, lineHeight = 23.sp),
    bodyMedium = TextStyle(fontFamily = FontFamily.SansSerif, fontSize = 14.sp, lineHeight = 22.sp),
    bodySmall = TextStyle(fontFamily = FontFamily.SansSerif, fontSize = 12.sp, lineHeight = 19.sp),
    labelLarge = TextStyle(fontFamily = FontFamily.SansSerif, fontWeight = FontWeight.Medium,
        fontSize = 15.sp, lineHeight = 22.sp),
)

@Composable
internal fun SwuTheme(darkTheme: Boolean = isSystemInDarkTheme(), content: @Composable () -> Unit) {
    val view = LocalView.current
    SideEffect {
        (view.context as? Activity)?.let { activity ->
            WindowCompat.getInsetsController(activity.window, view).apply {
                isAppearanceLightStatusBars = !darkTheme
                isAppearanceLightNavigationBars = !darkTheme
            }
        }
    }
    MaterialTheme(
        colorScheme = if (darkTheme) DarkColors else LightColors,
        typography = SwuTypography,
        shapes = Shapes(small = RoundedCornerShape(12.dp), medium = RoundedCornerShape(18.dp),
            large = RoundedCornerShape(26.dp), extraLarge = RoundedCornerShape(30.dp)),
        content = content,
    )
}
