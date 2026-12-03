package io.github.maximorabyte.swucheckin

import android.app.Service
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.Message
import android.os.Messenger
import android.os.Process
import io.github.maximorabyte.swucheckin.bindings.debugLockHold
import io.github.maximorabyte.swucheckin.bindings.debugLockRelease
import io.github.maximorabyte.swucheckin.bindings.debugLockTryOnce

/** Instrumentation-only lock owner; contains no authentication or submit path. */
class LockProbeService : Service() {
    private val worker = HandlerThread("synthetic-lock-probe").apply { start() }
    private val handler = Handler(worker.looper) { message ->
        val path = noBackupFilesDir.resolve("cross-process.lock").absolutePath
        val acquired = when (message.what) {
            1 -> debugLockTryOnce(path)
            2 -> debugLockHold(path)
            3 -> true
            else -> false
        }
        message.replyTo?.send(Message.obtain(null, message.what).apply {
            data = Bundle().apply {
                putBoolean("acquired", acquired)
                putInt("pid", Process.myPid())
            }
        })
        if (message.what == 3) Process.killProcess(Process.myPid())
        true
    }
    private val channel = Messenger(handler)

    override fun onBind(intent: Intent?): IBinder = channel.binder
    override fun onDestroy() {
        handler.post {
            debugLockRelease()
            worker.quitSafely()
        }
        super.onDestroy()
    }
}
