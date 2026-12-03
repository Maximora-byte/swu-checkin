package io.github.maximorabyte.swucheckin

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import io.github.maximorabyte.swucheckin.spike.bindings.*
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.TimeUnit

class SpikeActivity : ComponentActivity() {
    private var reply: ArrayBlockingQueue<String>? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent {
            SwuTheme {
                var promptLabel by remember { mutableStateOf("") }
                var text by remember { mutableStateOf("") }
                var result by remember { mutableStateOf("") }
                var busy by remember { mutableStateOf(false) }
                val probe = remember { offlineProbe() }

                Column(Modifier.fillMaxSize().padding(24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text("本地文本回调", style = MaterialTheme.typography.headlineMedium)
                    Text(probe, modifier = Modifier.testTag("probe"))
                    Button(enabled = !busy, onClick = {
                        val queue = ArrayBlockingQueue<String>(1)
                        reply = queue
                        busy = true
                        result = ""
                        text = ""
                        Thread {
                            val accepted = confirmLocalText(object : ManualTextBroker {
                                override fun readReply(prompt: String): String {
                                    runOnUiThread { if (!isDestroyed) promptLabel = prompt }
                                    return queue.poll(60, TimeUnit.SECONDS).orEmpty()
                                }
                            })
                            runOnUiThread {
                                if (!isDestroyed) {
                                    promptLabel = ""
                                    reply = null
                                    busy = false
                                    result = if (accepted) "回调已确认" else "回调未确认"
                                }
                            }
                        }.start()
                    }) { Text("开始本地测试") }
                    if (promptLabel.isNotEmpty()) {
                        Text(promptLabel, modifier = Modifier.testTag("prompt"))
                        OutlinedTextField(value = text, onValueChange = { text = it },
                            modifier = Modifier.testTag("reply"), singleLine = true, label = { Text("答复") })
                        Button(onClick = { reply?.offer(text) }) { Text("提交答复") }
                    }
                    Text(result, modifier = Modifier.testTag("result"))
                }
            }
        }
    }

    override fun onDestroy() {
        reply?.offer("")
        super.onDestroy()
    }
}
