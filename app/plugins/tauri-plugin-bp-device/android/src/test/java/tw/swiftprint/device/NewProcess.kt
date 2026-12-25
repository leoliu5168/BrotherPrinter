package tw.swiftprint.device

import android.app.Application

/** On a phone all of this lives and dies with the process. The tests share one, so they start with this. */
internal fun newProcess(app: Application) {
    fun reset(of: Any, vararg fields: Pair<String, Any?>) = fields.forEach { (name, value) ->
        of.javaClass.getDeclaredField(name).apply { isAccessible = true }.set(of, value)
    }
    fun empty(of: Any, name: String) {
        val held = of.javaClass.getDeclaredField(name).apply { isAccessible = true }.get(of)
        if (held is MutableMap<*, *>) held.clear() else (held as MutableCollection<*>).clear()
    }
    Phone.start(app)
    reset(Phone, "multicast" to null, "radio" to null, "processor" to null)
    empty(Phone, "listening")
    empty(Phone, "busy")
    reset(Events, "channel" to null)
    reset(Incoming, "started" to false)
    reset(SystemBars, "chosen" to null)
    reset(MainScreen, "visible" to false, "awake" to false)
    reset(Jobs, "current" to null)
    empty(SystemJobs, "jobs")
    JobService::class.java.getDeclaredField("running").apply { isAccessible = true }.set(null, null)
    MainScreen.onVisible = null
}
