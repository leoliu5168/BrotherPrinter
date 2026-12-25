package tw.swiftprint.device

import android.app.Activity
import android.app.Application
import android.content.Intent
import android.os.Bundle
import android.view.WindowManager
import android.webkit.WebView
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback

/**
 * Follows the app's one activity. The process can outlive it (a job was running) and get another
 * one later. Everything here runs on the UI thread.
 */
internal object MainScreen : Application.ActivityLifecycleCallbacks {
    /** Null after the activity is gone. */
    var activity: ComponentActivity? = null
        private set

    /**
     * Between onStart and onStop. Not onResume and onPause: those also change while a permission
     * question, the share sheet or the other half of a split screen has the focus, and the app is
     * in plain sight all the time.
     */
    var visible = false
        private set
    var onVisible: ((Boolean) -> Unit)? = null

    private var awake = false
    private var page: WebView? = null
    private var back: OnBackPressedCallback? = null

    /** Tauri goes back in the page's history by itself, but only in the first activity of a process. */
    fun pageMoved(page: WebView) {
        this.page = page
        back?.isEnabled = page.canGoBack()
    }

    fun keepAwake(on: Boolean) {
        awake = on
        applyAwake()
    }

    private fun applyAwake() {
        val window = activity?.window ?: return
        if (awake) {
            window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        } else {
            window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        }
    }

    override fun onActivityCreated(activity: Activity, state: Bundle?) {
        if (activity !is ComponentActivity) return
        this.activity = activity
        applyAwake()
        page = null
        back = object : OnBackPressedCallback(false) {
            override fun handleOnBackPressed() {
                page?.goBack()
            }
        }.also { activity.onBackPressedDispatcher.addCallback(activity, it) }
        Incoming.start(activity)
        activity.addOnNewIntentListener { Incoming.receive(activity, it) }
        // An activity that is recreated gets its first intent once more, and so does one that is
        // brought back from the list of recent apps. Those files have been taken already.
        val again = state != null || activity.intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0
        if (!again) Incoming.receive(activity, activity.intent)
    }

    override fun onActivityStarted(activity: Activity) {
        if (activity !== this.activity) return
        SystemBars.attach(activity)
        if (!visible) {
            visible = true
            Jobs.appeared()
            onVisible?.invoke(true)
        }
    }

    override fun onActivityStopped(activity: Activity) {
        if (activity !== this.activity || activity.isChangingConfigurations) return
        if (visible) {
            visible = false
            onVisible?.invoke(false)
        }
    }

    override fun onActivityDestroyed(activity: Activity) {
        if (activity !== this.activity) return
        this.activity = null
        page = null
        back = null
    }

    override fun onActivityResumed(activity: Activity) {}
    override fun onActivityPaused(activity: Activity) {}
    override fun onActivitySaveInstanceState(activity: Activity, state: Bundle) {}
}
