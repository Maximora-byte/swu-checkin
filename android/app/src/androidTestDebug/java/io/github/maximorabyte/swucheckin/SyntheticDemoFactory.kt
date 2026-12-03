package io.github.maximorabyte.swucheckin

import android.content.Context
import io.github.maximorabyte.swucheckin.bindings.AndroidCheckinClient
import io.github.maximorabyte.swucheckin.bindings.CaptchaBroker
import java.io.File

internal class SyntheticDemoHarness(
    private val client: AndroidCheckinClient,
) : CheckinBackend {
    override fun run(operation: String, username: String, password: String, confirmed: Boolean): String =
        client.run(operation, username, password, confirmed)

    override fun clear() = client.clear()
    override fun close() = client.close()

    fun submissions(): Int = client.syntheticSubmissions().toInt()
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
    return SyntheticDemoHarness(AndroidCheckinClient.newSynthetic(adapter, lockFile.absolutePath))
}
