package io.github.maximorabyte.swucheckin

import androidx.annotation.DrawableRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone

@Composable
internal fun HomePage(state: CheckinUiState, actions: CheckinUiActions, openAccount: () -> Unit) {
    val timestamp = currentShanghaiTimestamp()
    val status = if (state.statusDay == shanghaiDay(timestamp)) state.status else DayStatus.Unknown
    val colors = MaterialTheme.colorScheme
    val hasUsername = state.username.isNotBlank()
    val hasPassword = state.password.isNotEmpty()
    val hasAccount = hasUsername && hasPassword
    val accountSummary = when {
        hasAccount -> "已填写"
        hasUsername || hasPassword -> "待补全"
        else -> "尚未填写"
    }
    Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
        DateLabel(timestamp)
        Text("今日查寝", style = MaterialTheme.typography.headlineMedium)
    }
    Surface(Modifier.fillMaxWidth().testTag("status-card"), shape = RoundedCornerShape(28.dp),
        color = colors.surface, border = BorderStroke(1.dp, colors.outlineVariant)) {
        Column {
            val dark = colors.background.luminance() < 0.5f
            val sky = if (dark) listOf(Color(0xFF19334C), Color(0xFF243E4B))
                else listOf(Color(0xFFE0EEFF), Color(0xFFEEF4ED))
            BoxWithConstraints(Modifier.fillMaxWidth().background(Brush.linearGradient(sky))) {
                val largeText = LocalDensity.current.fontScale >= 1.6f
                if (maxWidth >= 540.dp && !largeText) {
                    Row(Modifier.fillMaxWidth().padding(start = 26.dp, end = 12.dp, top = 14.dp, bottom = 14.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        StatusCopy(state, status, Modifier.weight(1f).padding(end = 12.dp))
                        CampusArtwork(Modifier.weight(1.1f).aspectRatio(2f))
                    }
                } else {
                    val artHeight = if (largeText) 88.dp else (maxWidth * 0.43f).coerceAtMost(184.dp)
                    Column(Modifier.fillMaxWidth()) {
                        StatusCopy(state, status, Modifier.padding(start = 20.dp, end = 20.dp, top = 20.dp))
                        CampusArtwork(Modifier.fillMaxWidth().height(artHeight))
                    }
                }
            }
            OverviewActions(state, actions, hasAccount, status == DayStatus.Pending, openAccount)
        }
    }
    ResultCard(state)
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val account: @Composable (Modifier) -> Unit = { modifier ->
            QuickLink(R.drawable.ic_person, "校园账号", accountSummary,
                modifier, true, openAccount)
        }
        val tools: @Composable (Modifier) -> Unit = { modifier ->
            QuickLink(R.drawable.ic_device, "运行环境", "本地与网络检测", modifier, !state.busy, actions.environment)
        }
        if (maxWidth < 340.dp || LocalDensity.current.fontScale >= 1.6f) {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                account(Modifier.fillMaxWidth())
                tools(Modifier.fillMaxWidth())
            }
        } else {
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                account(Modifier.weight(1f))
                tools(Modifier.weight(1f))
            }
        }
    }
}

@Composable
private fun CampusArtwork(modifier: Modifier) {
    Image(painterResource(R.drawable.campus_scene), contentDescription = null, modifier = modifier.testTag("campus-art"),
        contentScale = ContentScale.Fit)
}

@Composable
private fun StatusCopy(state: CheckinUiState, status: DayStatus, modifier: Modifier) {
    val colors = MaterialTheme.colorScheme
    val dark = colors.background.luminance() < 0.5f
    val (badge, ink) = when {
        state.checking -> colors.surface to colors.primary
        status == DayStatus.Pending -> colors.tertiaryContainer to colors.onTertiaryContainer
        status == DayStatus.Failed -> colors.errorContainer to colors.onErrorContainer
        status == DayStatus.Complete && dark -> Color(0xFF254A37) to Color(0xFFB2F1CC)
        status == DayStatus.Complete -> Color(0xFFCDEEDC) to Color(0xFF185836)
        else -> colors.surface to colors.primary
    }
    Column(modifier, verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Surface(shape = RoundedCornerShape(50), color = badge, contentColor = ink) {
            Row(Modifier.padding(horizontal = 10.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                if (state.checking) CircularProgressIndicator(Modifier.size(14.dp), color = ink, strokeWidth = 2.dp)
                else SwuIcon(status.icon, modifier = Modifier.size(15.dp))
                Text("今日状态", style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold)
            }
        }
        Text(if (state.checking) "正在处理中" else status.title, color = colors.onSurface,
            style = MaterialTheme.typography.headlineMedium.copy(fontSize = 32.sp, lineHeight = 40.sp))
        Text(if (state.checking) state.result else status.detail, color = colors.onSurfaceVariant,
            style = MaterialTheme.typography.bodyMedium)
    }
}

@Composable
private fun OverviewActions(state: CheckinUiState, actions: CheckinUiActions, hasAccount: Boolean,
    pending: Boolean, openAccount: () -> Unit) {
    val primaryLabel = when {
        !hasAccount -> "填写校园账号"
        pending -> "手动签到"
        else -> "查询今日状态"
    }
    val primaryAction = when {
        !hasAccount -> openAccount
        pending -> actions.checkin
        else -> actions.query
    }
    val primaryIcon = when {
        !hasAccount -> R.drawable.ic_person
        pending -> R.drawable.ic_check
        else -> R.drawable.ic_search
    }
    val secondaryAction = when {
        state.checking -> actions.cancel
        pending -> actions.query
        else -> null
    }
    val mainButton: @Composable (Modifier) -> Unit = { modifier ->
        Button(onClick = primaryAction, enabled = !state.busy, shape = RoundedCornerShape(15.dp),
            modifier = modifier.heightIn(min = 52.dp).testTag("primary-action")) {
            SwuIcon(primaryIcon, modifier = Modifier.size(19.dp))
            Spacer(Modifier.width(8.dp))
            Text(primaryLabel, style = MaterialTheme.typography.labelLarge)
        }
    }
    val secondButton: @Composable () -> Unit = {
        if (secondaryAction != null) {
            TextButton(enabled = state.checking || !state.busy, onClick = secondaryAction,
                modifier = Modifier.heightIn(min = 48.dp)) {
                SwuIcon(if (state.checking) R.drawable.ic_close else R.drawable.ic_restore, modifier = Modifier.size(17.dp))
                Spacer(Modifier.width(6.dp))
                Text(if (state.checking) "取消操作" else "重新查询")
            }
        }
    }
    BoxWithConstraints(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp)) {
        if (maxWidth < 288.dp || LocalDensity.current.fontScale >= 1.6f) {
            Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                mainButton(Modifier.fillMaxWidth())
                secondButton()
            }
        } else {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                mainButton(Modifier.weight(1f))
                secondButton()
            }
        }
    }
}

@Composable
internal fun ResultCard(state: CheckinUiState) {
    val colors = MaterialTheme.colorScheme
    SwuCard {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            IconTile(R.drawable.ic_restore, colors.secondaryContainer, colors.primary)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text("最近结果", style = MaterialTheme.typography.titleMedium)
                state.resultTime?.let { time ->
                    val label = remember(time) {
                        SimpleDateFormat("M月d日 HH:mm", Locale.CHINA).apply {
                            timeZone = TimeZone.getTimeZone("Asia/Shanghai")
                        }.format(Date(time))
                    }
                    Text(label, style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
                }
            }
        }
        Text(state.result, style = MaterialTheme.typography.bodyMedium, color = colors.onSurfaceVariant,
            modifier = Modifier.testTag("result"))
    }
}

@Composable
private fun QuickLink(@DrawableRes icon: Int, title: String, subtitle: String,
    modifier: Modifier, enabled: Boolean, onClick: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    Surface(modifier = modifier, onClick = onClick, enabled = enabled, shape = RoundedCornerShape(20.dp),
        color = colors.surface, border = BorderStroke(1.dp, colors.outlineVariant.copy(alpha = 0.6f))) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(9.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                SwuIcon(icon, tint = if (enabled) colors.primary else colors.onSurfaceVariant)
                Spacer(Modifier.weight(1f))
                SwuIcon(R.drawable.ic_chevron_right, tint = colors.onSurfaceVariant, modifier = Modifier.size(16.dp))
            }
            Column {
                Text(title, style = MaterialTheme.typography.titleMedium)
                Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
            }
        }
    }
}
