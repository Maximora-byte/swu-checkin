package io.github.maximorabyte.swucheckin

import android.os.Build
import android.system.Os
import android.system.OsConstants
import android.os.Bundle
import androidx.test.platform.app.InstrumentationRegistry
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class LocalCallbackTest {
    @get:Rule val compose = createAndroidComposeRule<SpikeActivity>()

    @Test fun rustProbeAndManualTextCallback() {
        compose.onNodeWithTag("probe").assertTextEquals("今日无签到记录")
        compose.onNodeWithText("开始本地测试").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTag("prompt").fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithTag("prompt").assertTextEquals("输入 OK 确认本地演示")
        compose.onNodeWithTag("reply").performTextInput("OK")
        compose.onNodeWithText("提交答复").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithText("回调已确认").fetchSemanticsNodes().isNotEmpty() }
        val pageBytes = Os.sysconf(OsConstants._SC_PAGESIZE)
        InstrumentationRegistry.getInstrumentation().sendStatus(2, Bundle().apply {
            putString("swu_callback", "probe=ok kotlin_callback=ok abi=${Build.SUPPORTED_ABIS.first()} page_bytes=$pageBytes")
        })
    }
}
