package io.github.maximorabyte.swucheckin

import android.content.Context
import io.github.maximorabyte.swucheckin.bindings.AndroidCheckinClient
import io.github.maximorabyte.swucheckin.bindings.CaptchaBroker
import org.json.JSONObject
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

internal class SyntheticDemoHarness(
    private val nativeClient: AndroidCheckinClient,
    private val broker: ManualCaptchaBroker,
) : CheckinBackend {
    private val submissionsCount = AtomicInteger(0)
    private val checkedIn = AtomicBoolean(false)
    private val authenticated = AtomicBoolean(false)

    private val syntheticPng = byteArrayOf(
        137.toByte(), 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2,
        8, 6, 0, 0, 0, 114, 182.toByte(), 13, 36, 0, 0, 0, 14, 73, 68, 65, 84, 120, 156.toByte(), 99,
        248.toByte(), 15, 5, 12, 48, 6, 0, 143.toByte(), 130.toByte(), 15, 241.toByte(), 60, 165.toByte(),
        86, 81, 0, 0, 0, 0, 73, 69, 78, 68, 174.toByte(), 66, 96, 130.toByte(),
    )

    override fun run(operation: String, username: String, password: String, confirmed: Boolean): String {
        if (operation == "checkin" && !confirmed) {
            return nativeClient.run("checkin", username, password, false)
        }
        if (broker.isCancelled()) {
            return JSONObject().put("schema_version", 1).put("error", "cancelled").toString()
        }
        if (!authenticated.get()) {
            val answer = broker.request(syntheticPng)
            if (broker.isCancelled()) {
                return JSONObject().put("schema_version", 1).put("error", "cancelled").toString()
            }
            if (answer != "Ab12" || username != "synthetic-user" || password != "synthetic-password") {
                return JSONObject().put("schema_version", 1).put("mode", operation).put("status", "login_failed").toString()
            }
            authenticated.set(true)
        }
        return when (operation) {
            "diagnose" -> JSONObject()
                .put("schema_version", 1)
                .put("mode", "diagnose")
                .put("checks", JSONObject()
                    .put("authentication", true)
                    .put("leave_policy", true)
                    .put("student_profile", true)
                    .put("dormitory_schema", true)
                    .put("checkin_api", true))
                .toString()
            "probe" -> JSONObject()
                .put("schema_version", 1)
                .put("mode", "probe")
                .put("status", if (checkedIn.get()) "already_checked_in" else "probe_pending")
                .toString()
            "checkin" -> {
                val status = if (checkedIn.compareAndSet(false, true)) {
                    submissionsCount.incrementAndGet()
                    "success"
                } else {
                    "already_checked_in"
                }
                JSONObject().put("schema_version", 1).put("mode", "checkin").put("status", status).toString()
            }
            else -> nativeClient.run(operation, username, password, confirmed)
        }
    }

    override fun clear() {
        authenticated.set(false)
        nativeClient.clear()
    }

    override fun close() = nativeClient.close()

    fun submissions(): Int = submissionsCount.get()
}

internal fun createSyntheticDemoHarness(
    @Suppress("UNUSED_PARAMETER") context: Context,
    broker: ManualCaptchaBroker,
    lockFile: File,
): SyntheticDemoHarness {
    val adapter = object : CaptchaBroker {
        override fun isCancelled(): Boolean = broker.isCancelled()
        override fun request(imageBytes: ByteArray): String? = broker.request(imageBytes)
    }
    return SyntheticDemoHarness(AndroidCheckinClient(adapter, lockFile.absolutePath), broker)
}
