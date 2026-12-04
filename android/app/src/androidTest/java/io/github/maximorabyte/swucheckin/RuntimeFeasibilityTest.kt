package io.github.maximorabyte.swucheckin

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.maximorabyte.swucheckin.bindings.runEnvironmentProbe
import org.json.JSONObject
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class RuntimeFeasibilityTest {
    @Test fun nativeCoreStorageTimezoneAndLock() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val report = JSONObject(runEnvironmentProbe(context.noBackupFilesDir.absolutePath, false))
        assertTrue(report.toString(), report.getBoolean("passed"))
        for (key in listOf("core_ready", "ocr_not_loaded", "timezone",
            "private_storage", "formal_lock_contention", "formal_lock_released", "tls_verification")) {
            assertTrue(key, report.getBoolean(key))
        }
        assertFalse(context.applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_ALLOW_BACKUP != 0)
    }

    @Test fun verifiedPublicHttpsFromNativeCore() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val report = JSONObject(runEnvironmentProbe(context.noBackupFilesDir.absolutePath, true))
        assertTrue(report.toString(), report.getBoolean("passed"))
        assertTrue(report.getBoolean("https"))
    }
}
