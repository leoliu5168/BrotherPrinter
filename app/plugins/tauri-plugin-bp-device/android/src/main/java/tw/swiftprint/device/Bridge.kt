package tw.swiftprint.device

import android.os.Handler
import android.os.Looper
import android.util.Log
import org.json.JSONException
import org.json.JSONObject

/**
 * What Rust says without expecting an answer. Commands to [DevicePlugin] need an activity to be
 * delivered through; these arrive without one, and in the order they were sent.
 */
internal object Bridge {
    private val main = Handler(Looper.getMainLooper())

    /** Called by Rust, src/mobile.rs of this plugin, from any of its threads. */
    @JvmStatic
    fun tell(command: String, json: String) {
        main.post {
            try {
                handle(command, JSONObject(json))
            } catch (e: JSONException) {
                Log.e(TAG, command, e)
            }
        }
    }

    private fun handle(command: String, args: JSONObject) {
        when (command) {
            "setMulticast" -> Phone.hearMulticast(args.getBoolean("on"), "app")
            "keepScreenOn" -> MainScreen.keepAwake(args.getBoolean("on"))
            "setDark" -> SystemBars.setDark(args.getBoolean("dark"))
            "job" -> Jobs.show(args.optJSONObject("job")?.let(::RunningJob))
            "jobEnded" -> Jobs.ended(args.getString("id"), args.getString("title"), args.getString("text"))
            "printer" -> Printers.found(args)
            "systemJob" -> SystemJobs.update(args)
            else -> Log.e(TAG, "unknown: $command")
        }
    }
}
