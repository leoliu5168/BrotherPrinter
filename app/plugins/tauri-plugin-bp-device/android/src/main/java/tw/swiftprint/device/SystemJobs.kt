package tw.swiftprint.device

import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.printservice.PrintJob
import android.util.Log
import java.io.File
import java.util.UUID
import java.util.concurrent.Executors
import org.json.JSONObject

/**
 * Jobs from other apps. Android shows them, with their progress and a button to cancel; we tell it
 * how they are. Only used on the UI thread, which is where Android wants its [PrintJob]s used.
 */
internal object SystemJobs {
    private const val FOLDER = "print"
    private const val AWAKE = "print service"

    private class Entry(val job: PrintJob, val file: File) {
        /** Rust has it. Before that there is nothing to cancel there. */
        var handedOver = false
    }

    private val jobs = LinkedHashMap<String, Entry>()
    private val worker = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())
    private val core get() = SwiftPrintService.core

    /** Throws away what a process that was killed has left behind. */
    fun start() {
        if (jobs.isNotEmpty()) return
        val folder = File(Phone.context.cacheDir, FOLDER)
        worker.execute { folder.deleteRecursively() }
    }

    fun print(job: PrintJob) {
        val info = job.info
        val data = job.document.data
        if (data == null) {
            job.fail("沒有收到要列印的內容，請再試一次。")
            return
        }
        val attributes = info.attributes
        val fine = (attributes.resolution?.horizontalDpi ?: 0) >= Printers.FINE
        val key = UUID.randomUUID().toString()
        val file = File(Phone.context.cacheDir, "$FOLDER/$key.pdf")
        val request = JSONObject()
            .put("key", key)
            .put("printer", info.printerId?.localId)
            .put("path", file.path)
            .put("title", info.label)
            .put("paper", Printers.paper(attributes.mediaSize))
            .put("quality", if (fine) "fine" else "normal")
            // The document holds each page once, and only the pages that the user has selected.
            .put("copies", info.copies.coerceAtLeast(1))

        jobs[key] = Entry(job, file)
        job.start()
        stayAwake()
        worker.execute {
            val problem = try {
                file.parentFile?.mkdirs()
                ParcelFileDescriptor.AutoCloseInputStream(data).use { from -> file.outputStream().use { from.copyTo(it, 256 * 1024) } }
                null
            } catch (e: Exception) {
                Log.w(TAG, "no document", e)
                "手機空間不足，或收不到要列印的內容。"
            }
            main.post { handOver(key, request, problem) }
        }
    }

    private fun handOver(key: String, request: JSONObject, problem: String?) {
        val entry = jobs[key]
        if (entry == null) {
            // Cancelled while it was being copied.
            File(request.getString("path")).delete()
            return
        }
        val refused = problem ?: core.ask("print", request).let { if (it.has("error")) it.getString("error") else null }
        if (refused == null) {
            entry.handedOver = true
        } else {
            entry.job.fail(refused)
            forget(key)
        }
    }

    fun cancel(job: PrintJob) {
        val (key, entry) = jobs.entries.firstOrNull { it.value.job == job } ?: run {
            job.cancel()
            return
        }
        if (entry.handedOver) {
            // Rust leaves the machine in order first and then reports the end.
            core.ask("cancel", JSONObject().put("key", key))
        } else {
            job.cancel()
            forget(key)
        }
    }

    /** News from Rust about one of them. */
    fun update(news: JSONObject) {
        val key = news.getString("key")
        val job = jobs[key]?.job ?: return
        val text = news.getString("text")
        when (news.getString("state")) {
            "running" -> {
                if (job.isBlocked) job.start()
                if (!news.isNull("progress")) job.setProgress(news.getDouble("progress").toFloat())
                job.setStatus(text)
                return
            }
            "blocked" -> {
                job.block(text)
                return
            }
            "done" -> {
                // Only a running job can be completed.
                if (job.isBlocked) job.start()
                job.complete()
            }
            "cancelled" -> job.cancel()
            else -> job.fail(text)
        }
        forget(key)
    }

    private fun forget(key: String) {
        jobs.remove(key)?.file?.delete()
        stayAwake()
    }

    private fun stayAwake() {
        Phone.stayAwake(jobs.isNotEmpty(), AWAKE)
        // Without it a printer that has got another address is not found again.
        Phone.hearMulticast(jobs.isNotEmpty(), AWAKE)
    }
}
