package tw.swiftprint.device

import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.util.Log
import androidx.core.app.ServiceCompat

/** Does nothing itself: while it is in the foreground Android leaves the process and its jobs alone. */
class JobService : Service() {
    override fun onBind(intent: Intent?) = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val job = Jobs.current
        if (intent?.action == CANCEL) {
            intent.getStringExtra(JOB)?.let(Events::cancelJob)
            // The button of a notification that was already on its way out.
            if (job == null && running == null) stopSelf()
            return START_NOT_STICKY
        }
        // Must follow every start, even when the job is over by now: Android ends an app that
        // starts a foreground service and then does not come forward.
        val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE else 0
        try {
            ServiceCompat.startForeground(this, Jobs.RUNNING_ID, if (job == null) Jobs.nothing() else Jobs.notification(job), type)
            running = this
        } catch (e: RuntimeException) {
            Log.w(TAG, "not in the foreground", e)
            stopSelf()
        }
        if (job == null) finish()
        return START_NOT_STICKY
    }

    /** Swiped away from the list of apps. Leaving the app for a moment does not come here. */
    override fun onTaskRemoved(intent: Intent?) {
        Events.closed()
        super.onTaskRemoved(intent)
    }

    fun finish() {
        running = null
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onDestroy() {
        if (running === this) running = null
        super.onDestroy()
    }

    internal companion object {
        const val CANCEL = "tw.swiftprint.device.CANCEL"
        const val JOB = "job"

        /** Set while it is in the foreground. */
        var running: JobService? = null
            private set
    }
}
