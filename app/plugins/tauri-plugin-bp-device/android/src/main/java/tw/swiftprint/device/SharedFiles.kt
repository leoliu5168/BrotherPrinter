package tw.swiftprint.device

import android.app.Application
import androidx.core.content.FileProvider

/**
 * Lends files to other apps when the user shares them.
 *
 * Android creates an app's providers before its first activity, long before Rust is up and the
 * plugin exists. That makes this the place to start watching the activity from its first moment.
 */
class SharedFiles : FileProvider() {
    override fun onCreate(): Boolean {
        (context?.applicationContext as? Application)?.registerActivityLifecycleCallbacks(MainScreen)
        return super.onCreate()
    }

    companion object {
        fun authority(packageName: String) = "$packageName.swiftprint.files"
    }
}
