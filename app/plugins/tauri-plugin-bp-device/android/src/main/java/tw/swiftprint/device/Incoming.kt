package tw.swiftprint.device

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.OpenableColumns
import android.util.Log
import android.widget.Toast
import androidx.core.content.ContextCompat
import androidx.core.content.IntentCompat
import java.io.File
import java.io.IOException
import java.util.UUID
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger

/**
 * Files from other apps, copied into the cache under their own names: the right to read the
 * original can end at any time, and Rust wants real files. Android calls in on the UI thread; the
 * copying happens on a thread of its own, starting before Rust is up.
 */
internal object Incoming {
    private const val FOLDER = "incoming"
    private const val BUFFER = 256 * 1024

    private val thread = Executors.newSingleThreadExecutor()
    private val session = UUID.randomUUID().toString().take(8)
    private val count = AtomicInteger()
    private var started = false

    /** Copied, but nobody has asked yet. Only touched on the thread. */
    private val waiting = ArrayList<String>()

    /** Once per process: throws away what earlier ones left behind. */
    fun start(context: Context) {
        if (started) return
        started = true
        val folder = File(context.cacheDir, FOLDER)
        thread.execute { folder.listFiles()?.filterNot { it.name.startsWith(session) }?.forEach { it.deleteRecursively() } }
    }

    /** An intent that may bring files ("open with", "share") or shared text. */
    fun receive(from: Context, intent: Intent) {
        val context = from.applicationContext
        val uris: List<Uri>
        val text: CharSequence?
        try {
            uris = files(intent, context.packageName)
            text = if (uris.isEmpty() && intent.action == Intent.ACTION_SEND) intent.getCharSequenceExtra(Intent.EXTRA_TEXT) else null
        } catch (e: RuntimeException) {
            // Whatever another app packed in there cannot be unpacked. No reason to fall over.
            Log.w(TAG, "intent ignored", e)
            return
        }
        if (uris.isEmpty() && text.isNullOrBlank()) return
        val title = intent.getCharSequenceExtra(Intent.EXTRA_SUBJECT) ?: intent.getCharSequenceExtra(Intent.EXTRA_TITLE)

        thread.execute {
            val paths = ArrayList<String>()
            var failed = 0
            fun add(copy: () -> File) {
                try {
                    paths += copy().path
                } catch (e: Exception) {
                    Log.w(TAG, "cannot read a file", e)
                    failed++
                }
            }
            uris.forEach { uri -> add { copy(context, uri) } }
            if (uris.isEmpty()) add { write(context, title?.toString(), text.toString()) }

            if (failed > 0) {
                ContextCompat.getMainExecutor(context).execute {
                    Toast.makeText(context, "有 $failed 個檔案讀不到，請先存到手機再試", Toast.LENGTH_LONG).show()
                }
            }
            when {
                paths.isEmpty() -> {}
                Events.watched -> Events.incoming(paths)
                else -> waiting += paths
            }
        }
    }

    /** Waits for the copying that is still going on. */
    fun take(answer: (List<String>) -> Unit) = thread.execute {
        val paths = waiting.toList()
        waiting.clear()
        answer(paths)
    }

    private fun files(intent: Intent, ownPackage: String): List<Uri> {
        val found = when (intent.action) {
            Intent.ACTION_VIEW -> listOfNotNull(intent.data)
            Intent.ACTION_SEND ->
                listOfNotNull(IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java))
            Intent.ACTION_SEND_MULTIPLE ->
                IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)?.filterNotNull().orEmpty()
            else -> return emptyList()
        }
        // Only what another app offers. Our own files must not be handed to us from outside.
        return found.distinct().filter { it.scheme == "content" && it.authority?.startsWith(ownPackage) == false }
    }

    /** Not on the UI thread. */
    fun copy(context: Context, uri: Uri): File {
        val resolver = context.contentResolver
        return create(context, safeName(nameOf(context, uri), resolver.getType(uri))) { file ->
            val source = resolver.openInputStream(uri) ?: throw IOException("$uri has no content")
            source.use { from -> file.outputStream().use { to -> from.copyTo(to, BUFFER) } }
        }
    }

    private fun write(context: Context, title: String?, text: String): File =
        create(context, safeName(title?.take(60) ?: "文字", "text/plain")) { it.writeText(text) }

    /** Every file gets a folder of its own, so equal names do not meet. */
    private fun create(context: Context, name: String, fill: (File) -> Unit): File {
        val folder = File(context.cacheDir, "$FOLDER/$session-${count.incrementAndGet()}")
        if (!folder.mkdirs()) throw IOException("cannot create $folder")
        try {
            return File(folder, name).also(fill)
        } catch (e: Exception) {
            folder.deleteRecursively()
            throw e
        }
    }

    private fun nameOf(context: Context, uri: Uri): String? {
        val name = try {
            context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
                if (it.moveToFirst() && !it.isNull(0)) it.getString(0) else null
            }
        } catch (e: RuntimeException) {
            null // Some apps do not answer that question.
        }
        return name ?: uri.lastPathSegment
    }
}
