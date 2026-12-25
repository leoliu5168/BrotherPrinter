package tw.swiftprint.device

import app.tauri.plugin.Channel
import app.tauri.plugin.JSObject
import java.util.concurrent.Executors
import org.json.JSONArray

/** Tells Rust what happens. In order, and never on the UI thread: Rust's handler may take a while. */
internal object Events {
    private val thread = Executors.newSingleThreadExecutor()

    @Volatile
    private var channel: Channel? = null

    val watched get() = channel != null

    fun watch(channel: Channel) {
        this.channel = channel
    }

    fun visible(visible: Boolean) = send("visible") { put("visible", visible) }

    fun wifiChanged(wifi: WifiFacts) = send("wifiChanged") { put("wifi", wifi.toJson()) }

    fun incoming(paths: List<String>) = send("incoming") { put("paths", JSONArray(paths)) }

    /** The user has closed the app. */
    fun closed() = send("closed") {}

    fun cancelJob(id: String) = send("cancelJob") { put("id", id) }

    private fun send(name: String, fill: JSObject.() -> Unit) {
        val channel = channel ?: return
        val event = JSObject()
        event.put("event", name)
        event.fill()
        thread.execute { channel.send(event) }
    }
}
