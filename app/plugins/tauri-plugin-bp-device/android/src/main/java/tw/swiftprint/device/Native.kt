package tw.swiftprint.device

import org.json.JSONObject

/** Rust, as [SwiftPrintService] sees it. */
internal interface Core {
    /** Answers at once; what takes time comes back later through [Bridge]. */
    fun ask(command: String, args: JSONObject = JSONObject()): JSONObject
}

/**
 * The other way round from [Bridge]. Works without an activity and without Tauri: whichever of the
 * app and the print service comes first makes the engine, and the other one finds it there.
 */
internal object Native : Core {
    init {
        // Wry's own `Rust` object loads it too; the second time does nothing.
        System.loadLibrary("swiftprint_lib")
        // The same folders that Tauri gives the app.
        start(Phone.context.cacheDir.path, Phone.context.dataDir.path)
    }

    override fun ask(command: String, args: JSONObject) = JSONObject(request(command, args.toString()))

    // app/src-tauri/src/android.rs
    private external fun start(cache: String, config: String)
    private external fun request(command: String, args: String): String
}
