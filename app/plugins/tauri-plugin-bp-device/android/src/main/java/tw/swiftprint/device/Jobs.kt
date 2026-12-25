package tw.swiftprint.device

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.util.Log
import androidx.core.app.ActivityCompat
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import org.json.JSONObject

/** The job to show, in the user's words. `progress` in percent, null while it is unknown. */
internal data class RunningJob(val id: String, val title: String, val text: String, val progress: Int?) {
    constructor(json: JSONObject) : this(
        json.getString("id"),
        json.getString("title"),
        json.getString("text"),
        if (json.isNull("progress")) null else json.getInt("progress"),
    )
}

/**
 * Printing, copying and scanning go on when the user leaves the app: a [JobService] keeps the
 * process alive and its notification tells how far the job is. Only used on the UI thread.
 */
internal object Jobs {
    const val RUNNING_ID = 1
    private const val ENDED_ID = 2
    private const val RUNNING = "running"
    private const val ENDED = "ended"
    private const val ASKED = "asked for notifications"
    private const val GREEN = 0xFF0A7549.toInt()

    var current: RunningJob? = null
        private set

    private val context get() = Phone.context
    private val manager get() = context.getSystemService(NotificationManager::class.java)

    /** Null when nothing runs any more. */
    fun show(job: RunningJob?) {
        val before = current
        current = job
        if (job == null) {
            if (before != null) Phone.stayAwake(false, "app")
            JobService.running?.finish()
            return
        }
        if (before == null) {
            Phone.stayAwake(true, "app")
            askForNotifications()
        }
        if (JobService.running == null) startService() else if (job != before) manager.notify(RUNNING_ID, notification(job))
    }

    /** Whoever is looking at the app sees the result there. */
    fun ended(id: String, title: String, text: String) {
        if (MainScreen.visible) return
        val notification = base(ENDED, title, text).setAutoCancel(true).setCategory(NotificationCompat.CATEGORY_STATUS).build()
        manager.notify(id, ENDED_ID, notification)
    }

    /** The user is back in the app. */
    fun appeared() {
        manager.activeNotifications.filter { it.id == ENDED_ID }.forEach { manager.cancel(it.tag, it.id) }
        if (current != null && JobService.running == null) startService()
    }

    private fun startService() {
        try {
            ContextCompat.startForegroundService(context, Intent(context, JobService::class.java))
        } catch (e: IllegalStateException) {
            // Not allowed from the background. The job goes on as long as Android lets it, and
            // the service is started when the user comes back.
            Log.w(TAG, "no service", e)
        }
    }

    fun notification(job: RunningJob): Notification {
        val cancel = Intent(context, JobService::class.java).setAction(JobService.CANCEL).putExtra(JobService.JOB, job.id)
        return base(RUNNING, job.title, job.text)
            .setProgress(100, job.progress ?: 0, job.progress == null)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setCategory(NotificationCompat.CATEGORY_PROGRESS)
            // Android then only shows it when the job takes longer than a few seconds.
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_DEFERRED)
            .addAction(0, "取消", PendingIntent.getService(context, 0, cancel, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE))
            .build()
    }

    /** For the moment between a job's end and the end of the service. */
    fun nothing(): Notification = base(RUNNING, "完成", "").setSilent(true).build()

    private fun base(channel: String, title: String, text: String): NotificationCompat.Builder {
        manager.createNotificationChannels(
            listOf(
                NotificationChannel(RUNNING, "進行中的工作", NotificationManager.IMPORTANCE_LOW).apply { setShowBadge(false) },
                NotificationChannel(ENDED, "工作結果", NotificationManager.IMPORTANCE_DEFAULT),
            ),
        )
        val open = context.packageManager.getLaunchIntentForPackage(context.packageName)
        return NotificationCompat.Builder(context, channel)
            .setSmallIcon(R.drawable.swiftprint_notice)
            .setColor(GREEN)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setShowWhen(channel == ENDED)
            .setContentIntent(open?.let { PendingIntent.getActivity(context, 0, it, PendingIntent.FLAG_IMMUTABLE) })
    }

    /** Once in the app's life, when the first job shows what it is good for. A no changes nothing else. */
    private fun askForNotifications() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU || !MainScreen.visible) return
        val activity = MainScreen.activity ?: return
        val permission = Manifest.permission.POST_NOTIFICATIONS
        if (ContextCompat.checkSelfPermission(context, permission) == PackageManager.PERMISSION_GRANTED) return
        val kept = context.getSharedPreferences("swiftprint", Context.MODE_PRIVATE)
        if (kept.getBoolean(ASKED, false)) return
        kept.edit().putBoolean(ASKED, true).apply()
        ActivityCompat.requestPermissions(activity, arrayOf(permission), 0)
    }
}
