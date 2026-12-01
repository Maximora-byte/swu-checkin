package io.github.maximorabyte.swucheckin

import androidx.annotation.DrawableRes
import androidx.compose.foundation.BorderStroke
import androidx.activity.compose.BackHandler
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Date
import java.util.Locale
import java.util.TimeZone

@Composable
internal fun SwuIcon(@DrawableRes resource: Int, description: String? = null,
    modifier: Modifier = Modifier.size(22.dp), tint: Color = LocalContentColor.current) {
    Icon(painterResource(resource), contentDescription = description, modifier = modifier, tint = tint)
}

@Composable
internal fun SwuCard(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Surface(modifier.fillMaxWidth(), shape = RoundedCornerShape(24.dp),
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.65f))) {
        Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(14.dp), content = content)
    }
}

@Composable
internal fun PageHeading(title: String, subtitle: String, onBack: (() -> Unit)? = null) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        if (onBack != null) IconButton(onClick = onBack) {
            SwuIcon(R.drawable.ic_arrow_back, "返回查寝")
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(title, style = MaterialTheme.typography.titleLarge)
            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

internal data class CheckinUiState(
    val username: String, val password: String, val rememberAccount: Boolean,
    val busy: Boolean, val checking: Boolean, val status: DayStatus, val result: String,
    val statusDay: Long = shanghaiDay(), val resultTime: Long? = null,
)

internal data class CheckinUiActions(
    val editUsername: (String) -> Unit, val editPassword: (String) -> Unit,
    val rememberAccount: (Boolean) -> Unit, val load: () -> Unit, val forget: () -> Unit,
    val query: () -> Unit, val checkin: () -> Unit, val diagnose: () -> Unit,
    val cancel: () -> Unit, val environment: () -> Unit, val usage: () -> Unit,
)

private enum class Destination(val id: String, val label: String, val icon: Int) {
    Home("home", "概览", R.drawable.ic_dashboard), Account("account", "账号", R.drawable.ic_person),
    More("more", "更多", R.drawable.ic_tools)
}

@OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class)
@Composable
internal fun CheckinScreen(state: CheckinUiState, actions: CheckinUiActions,
    previewNotice: String? = null, initialPage: String = "home") {
    var page by rememberSaveable { mutableStateOf(Destination.entries.find { it.id == initialPage } ?: Destination.Home) }
    val focus = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    val navigate: (Destination) -> Unit = { destination ->
        focus.clearFocus()
        keyboard?.hide()
        page = destination
    }
    BackHandler(enabled = page != Destination.Home) { navigate(Destination.Home) }
    BoxWithConstraints(Modifier.fillMaxSize().semantics { testTagsAsResourceId = true }.safeDrawingPadding().imePadding()) {
        val wide = maxWidth >= 600.dp
        Row(Modifier.fillMaxSize()) {
            if (wide) {
                NavigationRail(containerColor = MaterialTheme.colorScheme.surface, windowInsets = WindowInsets(0)) {
                    Spacer(Modifier.height(16.dp))
                    Destination.entries.forEach { tab ->
                        NavigationRailItem(page == tab, { navigate(tab) }, icon = { SwuIcon(tab.icon) },
                            label = { Text(tab.label) }, modifier = Modifier.testTag("nav-${tab.id}"))
                    }
                }
            }
            Column(Modifier.weight(1f).fillMaxHeight(), horizontalAlignment = Alignment.CenterHorizontally) {
                key(page) {
                    Column(Modifier.weight(1f).widthIn(max = 800.dp).fillMaxWidth()
                        .verticalScroll(rememberScrollState()).padding(if (wide) 32.dp else 16.dp),
                        verticalArrangement = Arrangement.spacedBy(16.dp)) {
                        when (page) {
                            Destination.Home -> HomePage(state, actions, { navigate(Destination.Account) })
                            Destination.Account -> AccountPage(state, actions)
                            Destination.More -> MorePage(state, actions)
                        }
                        if (previewNotice != null) Text(previewNotice, style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
                if (!wide) {
                    NavigationBar(containerColor = MaterialTheme.colorScheme.surface, windowInsets = WindowInsets(0)) {
                        Destination.entries.forEach { tab ->
                            NavigationBarItem(page == tab, { navigate(tab) }, icon = { SwuIcon(tab.icon) },
                                label = { Text(tab.label) }, modifier = Modifier.testTag("nav-${tab.id}"))
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun HomePage(state: CheckinUiState, actions: CheckinUiActions, openAccount: () -> Unit) {
    val timestamp = currentShanghaiTimestamp()
    val status = if (state.statusDay == shanghaiDay(timestamp)) state.status else DayStatus.Unknown
    val colors = MaterialTheme.colorScheme
    val hasAccount = state.username.isNotBlank() && state.password.isNotEmpty()
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        DateLabel(timestamp)
        Text("今日查寝", style = MaterialTheme.typography.headlineMedium)
    }
    Surface(Modifier.fillMaxWidth().testTag("status-card"), shape = RoundedCornerShape(28.dp),
        color = colors.primaryContainer, contentColor = colors.onPrimaryContainer) {
        Column(Modifier.padding(24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("今日状态", style = MaterialTheme.typography.labelLarge)
                    Text(if (state.checking) "正在处理中" else status.title,
                        style = MaterialTheme.typography.headlineMedium)
                }
                Icon(painterResource(R.drawable.ic_campus), null, Modifier.size(76.dp),
                    tint = colors.primary)
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (state.checking) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                else SwuIcon(status.icon, tint = when (status) {
                    DayStatus.Failed -> colors.error
                    DayStatus.Pending -> colors.tertiary
                    DayStatus.Complete -> if (colors.background.luminance() > 0.5f) Color(0xFF146642) else Color(0xFF8BD7B2)
                    else -> colors.onPrimaryContainer
                }, modifier = Modifier.size(18.dp))
                Text(if (state.checking) state.result else status.detail, style = MaterialTheme.typography.bodyMedium)
            }
            val primary = when {
                !hasAccount -> "填写校园账号"
                status == DayStatus.Pending -> "手动签到"
                else -> "查询今日状态"
            }
            Button(enabled = !state.busy, modifier = Modifier.fillMaxWidth().heightIn(min = 52.dp).testTag("primary-action"),
                onClick = when {
                    !hasAccount -> openAccount
                    status == DayStatus.Pending -> actions.checkin
                    else -> actions.query
                }) {
                Text(primary)
            }
            if (state.checking) TextButton(onClick = actions.cancel) { Text("取消操作") }
            else if (status == DayStatus.Pending) TextButton(enabled = !state.busy, onClick = actions.query) {
                SwuIcon(R.drawable.ic_search, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Text("重新查询")
            }
        }
    }
    ResultCard(state)
}

@Composable
private fun ResultCard(state: CheckinUiState) {
    SwuCard {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            SwuIcon(R.drawable.ic_restore, tint = MaterialTheme.colorScheme.primary)
            Text("最近结果", style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
            state.resultTime?.let { time ->
                val label = remember(time) {
                    SimpleDateFormat("M/d HH:mm", Locale.CHINA).apply {
                        timeZone = TimeZone.getTimeZone("Asia/Shanghai")
                    }.format(Date(time))
                }
                Text(label, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        Text(state.result, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.testTag("result"))
    }
}

@Composable
private fun AccountPage(state: CheckinUiState, actions: CheckinUiActions) {
    val colors = MaterialTheme.colorScheme
    val focus = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    var revealPassword by remember { mutableStateOf(false) }
    Text("校园账号", style = MaterialTheme.typography.headlineMedium)
    SwuCard {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            SwuIcon(R.drawable.ic_person, tint = colors.primary)
            Text("登录信息", style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
            SwuIcon(R.drawable.ic_shield, "支持本设备加密保存", tint = colors.onSurfaceVariant)
        }
        OutlinedTextField(value = state.username, onValueChange = actions.editUsername, enabled = !state.busy,
            label = { Text("校园账号") }, singleLine = true,
            leadingIcon = { SwuIcon(R.drawable.ic_person) },
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next),
            keyboardActions = KeyboardActions(onNext = { focus.moveFocus(FocusDirection.Down) }),
            shape = RoundedCornerShape(14.dp), modifier = Modifier.fillMaxWidth().testTag("username"))
        OutlinedTextField(value = state.password, onValueChange = actions.editPassword, enabled = !state.busy,
            label = { Text("密码") }, singleLine = true,
            leadingIcon = { SwuIcon(R.drawable.ic_lock) },
            trailingIcon = { IconButton(enabled = !state.busy, onClick = { revealPassword = !revealPassword }) {
                SwuIcon(if (revealPassword) R.drawable.ic_eye_off else R.drawable.ic_eye,
                    if (revealPassword) "隐藏密码" else "显示密码")
            } },
            visualTransformation = if (revealPassword) VisualTransformation.None else PasswordVisualTransformation(),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Done),
            keyboardActions = KeyboardActions(onDone = { keyboard?.hide(); focus.clearFocus() }),
            shape = RoundedCornerShape(14.dp), modifier = Modifier.fillMaxWidth().testTag("password"))
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Column(Modifier.weight(1f)) {
                Text("记住账号", style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
                Text("仅在此设备加密保存", style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
            }
            Switch(checked = state.rememberAccount, onCheckedChange = actions.rememberAccount,
                enabled = !state.busy, modifier = Modifier.testTag("remember-account").semantics { contentDescription = "记住账号" })
        }
        HorizontalDivider(color = colors.outlineVariant)
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            TextButton(enabled = !state.busy, onClick = { revealPassword = false; actions.load() }, modifier = Modifier.weight(1f)) {
                SwuIcon(R.drawable.ic_restore, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(6.dp)); Text("读取账号", style = MaterialTheme.typography.bodySmall)
            }
            TextButton(enabled = !state.busy, onClick = { revealPassword = false; actions.forget() }, modifier = Modifier.weight(1f)) {
                SwuIcon(R.drawable.ic_trash, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(6.dp)); Text("清除账号", style = MaterialTheme.typography.bodySmall)
            }
        }
    }
    ResultCard(state)
}

@Composable
private fun MorePage(state: CheckinUiState, actions: CheckinUiActions) {
    Text("更多设置", style = MaterialTheme.typography.headlineMedium)
    SwuCard {
        Text("帮助与检测", style = MaterialTheme.typography.titleMedium)
        UtilityAction(R.drawable.ic_tools, "只读诊断", "检查登录与学校接口，不提交签到",
            !state.busy && state.username.isNotBlank() && state.password.isNotEmpty(), actions.diagnose)
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        UtilityAction(R.drawable.ic_device, "运行环境检测", "排查本地运行和公共网络连接", !state.busy, actions.environment)
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        UtilityAction(R.drawable.ic_info, "使用说明", "签到条件、隐私与版本信息", onClick = actions.usage)
        if (state.busy) TextButton(onClick = actions.cancel) { Text("取消操作") }
    }
    ResultCard(state)
}

@Composable
private fun currentShanghaiTimestamp(now: () -> Long = System::currentTimeMillis): Long {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val zone = remember { TimeZone.getTimeZone("Asia/Shanghai") }
    val timestamp by produceState(now(), lifecycle, now) {
        // A retained Activity must refresh as soon as it returns to the foreground.
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            while (isActive) {
                val timestamp = now()
                value = timestamp
                val midnight = Calendar.getInstance(zone).apply {
                    timeInMillis = timestamp
                    add(Calendar.DAY_OF_MONTH, 1)
                    set(Calendar.HOUR_OF_DAY, 0)
                    set(Calendar.MINUTE, 0)
                    set(Calendar.SECOND, 0)
                    set(Calendar.MILLISECOND, 0)
                }.timeInMillis
                // Wake at Shanghai midnight; bound the wait to catch wall-clock adjustments.
                delay((midnight - timestamp).coerceIn(1L, 60_000L))
            }
        }
    }
    return timestamp
}

@Composable
internal fun CheckinDateLabel(now: () -> Long = System::currentTimeMillis) {
    DateLabel(currentShanghaiTimestamp(now))
}

@Composable
private fun DateLabel(timestamp: Long) {
    val date = remember(timestamp) {
        SimpleDateFormat("M月d日 EEE", Locale.CHINA).apply {
            timeZone = TimeZone.getTimeZone("Asia/Shanghai")
        }.format(Date(timestamp))
    }
    Text("SWU 查寝 · $date", style = MaterialTheme.typography.labelLarge,
        color = MaterialTheme.colorScheme.primary, modifier = Modifier.testTag("today-date"))
}

@Composable
internal fun UtilityAction(@DrawableRes icon: Int, title: String, subtitle: String,
    enabled: Boolean = true, onClick: () -> Unit) {
    TextButton(enabled = enabled, onClick = onClick, modifier = Modifier.fillMaxWidth(),
        contentPadding = PaddingValues(horizontal = 0.dp, vertical = 8.dp)) {
        SwuIcon(icon); Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            Text(subtitle, style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = if (enabled) 1f else 0.6f))
        }
        SwuIcon(R.drawable.ic_chevron_right, modifier = Modifier.size(18.dp))
    }
}
