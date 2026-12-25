package tw.swiftprint.device

import android.Manifest
import android.app.Activity
import android.app.DownloadManager
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import android.print.PrintManager
import android.provider.DocumentsContract
import android.provider.Settings
import android.util.Log
import android.webkit.WebView
import androidx.activity.result.ActivityResult
import androidx.core.app.ActivityCompat
import androidx.core.content.FileProvider
import app.tauri.PermissionState
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Channel
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.util.concurrent.Executors
import org.json.JSONArray

internal const val TAG = "SwiftPrint"

// Error codes are the names of `ErrorCode` in bp-types.
private const val FILE_ACCESS = "fileAccess"
private const val NOT_SUPPORTED = "notSupportedHere"

private const val LOCATION = "location"
/** Android's own provider for the files that everybody sees. */
private const val EXTERNAL_FILES = "com.android.externalstorage.documents"
private const val STORAGE = "storage"

@InvokeArg
class WatchArgs {
    lateinit var channel: Channel
}

/**
 * The commands that src/mobile.rs calls. Tauri runs them on the UI thread, one after the other,
 * and Rust makes this object once per process: only the activity can be replaced meanwhile, so it
 * is always asked for at [MainScreen].
 */
@TauriPlugin(
    permissions = [
        Permission(strings = [Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION], alias = LOCATION),
        Permission(strings = [Manifest.permission.WRITE_EXTERNAL_STORAGE], alias = STORAGE),
    ],
)
class DevicePlugin(activity: Activity) : Plugin(activity) {
    private val context = activity.applicationContext
    private val wifi = Wifi(context, Events::wifiChanged)
    private val worker = Executors.newCachedThreadPool()
    private var picking: Invoke? = null
    private var askedAt = 0L

    init {
        MainScreen.onVisible = { visible ->
            // Nobody sees the network change in the background, and the name would be hidden there.
            if (visible) wifi.watch() else wifi.stop()
            Events.visible(visible)
        }
        if (MainScreen.visible) wifi.watch()
    }

    override fun onWebViewHistoryChanged(webView: WebView) = MainScreen.pageMoved(webView)

    @Command
    fun watch(invoke: Invoke) {
        Events.watch(invoke.parseArgs(WatchArgs::class.java).channel)
        if (!MainScreen.visible) Events.visible(false)
        invoke.resolve()
    }

    // --- Wi-Fi ---

    @Command
    fun wifi(invoke: Invoke) = wifi.read { invoke.resolve(it.toJson()) }

    @Command
    fun requestWifiPermission(invoke: Invoke) {
        if (getPermissionState(LOCATION) == PermissionState.GRANTED) return locationSwitch(invoke)
        askedAt = SystemClock.elapsedRealtime()
        requestPermissionForAlias(LOCATION, invoke, "locationAnswered")
    }

    @PermissionCallback
    fun locationAnswered(invoke: Invoke) {
        if (wifi.mayKnowName()) return locationSwitch(invoke)
        val activity = MainScreen.activity
        val mayAskAgain = activity != null &&
            ActivityCompat.shouldShowRequestPermissionRationale(activity, Manifest.permission.ACCESS_FINE_LOCATION)
        // After two refusals Android answers by itself without showing anything. The user has just
        // tapped a button and would see nothing happen, so show where it can still be allowed.
        val nothingShown = SystemClock.elapsedRealtime() - askedAt < NOT_A_HUMAN
        if (nothingShown && !mayAskAgain) {
            settings(invoke, Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)))
        } else {
            wifi.read(again = true) { invoke.resolve(it.toJson()) }
        }
    }

    /** With the permission but without the phone's location switch the name stays hidden. */
    private fun locationSwitch(invoke: Invoke) {
        if (wifi.locationIsOn()) {
            wifi.read(again = true) { invoke.resolve(it.toJson()) }
        } else {
            settings(invoke, Intent(Settings.ACTION_LOCATION_SOURCE_SETTINGS))
        }
    }

    private fun settings(invoke: Invoke, page: Intent) {
        try {
            startActivityForResult(invoke, page, "settingsClosed")
        } catch (e: ActivityNotFoundException) {
            settingsClosed(invoke, null)
        }
    }

    @ActivityCallback
    fun settingsClosed(invoke: Invoke, @Suppress("UNUSED_PARAMETER") result: ActivityResult?) =
        wifi.read(again = true) { invoke.resolve(it.toJson()) }

    @Command
    fun openWifiSettings(invoke: Invoke) {
        val activity = MainScreen.activity ?: return gone(invoke)
        try {
            activity.startActivity(Intent(Settings.ACTION_WIFI_SETTINGS))
            invoke.resolve()
        } catch (e: ActivityNotFoundException) {
            invoke.reject("no Wi-Fi settings", NOT_SUPPORTED)
        }
    }

    // --- files ---

    @Command
    fun pickFiles(invoke: Invoke) {
        // Only the last chooser reports back; whoever asked before must not wait for ever.
        picking?.let { answer(it, emptyList()) }
        picking = invoke
        val chooser = Intent(Intent.ACTION_OPEN_DOCUMENT)
            .addCategory(Intent.CATEGORY_OPENABLE)
            .setType("*/*")
            .putExtra(Intent.EXTRA_MIME_TYPES, FileTypes.mimes)
            .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        try {
            startActivityForResult(invoke, chooser, "picked")
        } catch (e: ActivityNotFoundException) {
            picking = null
            invoke.reject("no file chooser", NOT_SUPPORTED)
        }
    }

    @ActivityCallback
    fun picked(invoke: Invoke, result: ActivityResult) {
        picking = null
        val data = if (result.resultCode == Activity.RESULT_OK) result.data else null
        val several = data?.clipData
        val uris = when {
            data == null -> emptyList()
            several != null -> (0 until several.itemCount).mapNotNull { several.getItemAt(it).uri }
            else -> listOfNotNull(data.data)
        }
        work(invoke) { answer(invoke, uris.map { Incoming.copy(context, it).path }) }
    }

    @Command
    fun takeIncoming(invoke: Invoke) = Incoming.take { answer(invoke, it) }

    @Command
    fun saveToDownloads(invoke: Invoke) {
        val allowed = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q || getPermissionState(STORAGE) == PermissionState.GRANTED
        if (allowed) save(invoke) else requestPermissionForAlias(STORAGE, invoke, "storageAnswered")
    }

    @PermissionCallback
    fun storageAnswered(invoke: Invoke) {
        if (getPermissionState(STORAGE) == PermissionState.GRANTED) save(invoke) else invoke.reject("the storage permission was refused", FILE_ACCESS)
    }

    private fun save(invoke: Invoke) = work(invoke) {
        val place = Downloads(context).save(files(invoke))
        invoke.resolve(JSObject().put("place", place))
    }

    @Command
    fun share(invoke: Invoke) {
        val activity = MainScreen.activity ?: return gone(invoke)
        val files = files(invoke)
        val uris = try {
            files.map { FileProvider.getUriForFile(context, SharedFiles.authority(context.packageName), it) }
        } catch (e: IllegalArgumentException) {
            return invoke.reject(e.message, FILE_ACCESS)
        }
        if (uris.isEmpty()) return invoke.reject("nothing to share", FILE_ACCESS)

        val send = if (uris.size == 1) {
            Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, uris[0])
        } else {
            Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, ArrayList(uris))
        }
        send.type = FileTypes.common(files.map(Downloads::mimeOf))
        // The right to read goes with the files that are listed here.
        val clip = ClipData.newUri(context.contentResolver, files[0].name, uris[0])
        uris.drop(1).forEach { clip.addItem(ClipData.Item(it)) }
        send.clipData = clip
        send.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)

        val sheet = Intent.createChooser(send, null)
        // We take these types ourselves, but not from ourselves.
        sheet.putExtra(Intent.EXTRA_EXCLUDE_COMPONENTS, arrayOf<ComponentName>(activity.componentName))
        activity.startActivity(sheet)
        invoke.resolve()
    }

    // --- printing from other apps ---

    @Command
    fun printServiceEnabled(invoke: Invoke) = invoke.resolve(JSObject().put("enabled", printServiceEnabled(context) as Any?))

    @Command
    fun openPrintServiceSettings(invoke: Invoke) {
        val activity = MainScreen.activity ?: return gone(invoke)
        try {
            activity.startActivity(Intent(Settings.ACTION_PRINT_SETTINGS))
            invoke.resolve()
        } catch (e: ActivityNotFoundException) {
            invoke.reject("no print settings", NOT_SUPPORTED)
        }
    }

    /** The folder itself where the file manager can be told so, else the list of downloads. */
    @Command
    fun openDownloads(invoke: Invoke) {
        val activity = MainScreen.activity ?: return gone(invoke)
        val folder = DocumentsContract.buildDocumentUri(EXTERNAL_FILES, "primary:${Downloads.PLACE}")
        val ways = listOf(
            Intent(Intent.ACTION_VIEW).setDataAndType(folder, DocumentsContract.Document.MIME_TYPE_DIR),
            Intent(DownloadManager.ACTION_VIEW_DOWNLOADS),
        )
        for (way in ways) {
            try {
                activity.startActivity(way)
                return invoke.resolve()
            } catch (e: ActivityNotFoundException) {
                // The next one.
            } catch (e: SecurityException) {
                // Some makers keep their file manager to themselves.
            }
        }
        invoke.reject("no file manager", NOT_SUPPORTED)
    }

    // --- helpers ---

    private fun files(invoke: Invoke): List<File> {
        val paths = invoke.getArgs().getJSONArray("paths")
        return (0 until paths.length()).map { File(paths.getString(it)) }
    }

    private fun answer(invoke: Invoke, paths: List<String>) = invoke.resolve(JSObject().put("paths", JSONArray(paths)))

    private fun gone(invoke: Invoke) = invoke.reject("the app is closing", "cancelled")

    /** Off the UI thread, where nobody else would catch an exception. */
    private fun work(invoke: Invoke, job: () -> Unit) = worker.execute {
        try {
            job()
        } catch (e: Exception) {
            invoke.reject(e.message ?: e.toString(), FILE_ACCESS)
        }
    }

    internal companion object {
        /** Whether Android offers us in its print dialog. Null when it does not tell. */
        fun printServiceEnabled(context: Context): Boolean? {
            if (!context.packageManager.hasSystemFeature(PackageManager.FEATURE_PRINTING)) return false
            val service = ComponentName(context, SwiftPrintService::class.java)
            return try {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    context.getSystemService(PrintManager::class.java).isPrintServiceEnabled(service)
                } else {
                    // A list of those that were switched off. A service that is new is on.
                    val off = Settings.Secure.getString(context.contentResolver, "disabled_print_services").orEmpty()
                    off.split(':').none { ComponentName.unflattenFromString(it) == service }
                }
            } catch (e: RuntimeException) {
                Log.w(TAG, "print service state unknown", e)
                null
            }
        }

        /** Milliseconds. Nobody reads a question and answers it in this time. */
        private const val NOT_A_HUMAN = 400
    }
}
