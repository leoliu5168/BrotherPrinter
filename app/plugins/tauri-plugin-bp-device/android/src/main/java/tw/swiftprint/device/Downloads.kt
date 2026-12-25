package tw.swiftprint.device

import android.content.ContentValues
import android.content.Context
import android.media.MediaScannerConnection
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import androidx.annotation.RequiresApi
import java.io.File
import java.io.IOException

/** The phone's Downloads folder, where every file manager looks first. Not on the UI thread. */
internal class Downloads(private val context: Context) {
    /** All of the files or none. Returns where they are, in the user's words. */
    fun save(files: List<File>): String {
        if (files.isEmpty()) throw IOException("nothing to save")
        val saved = ArrayList<Saved>()
        try {
            for (file in files) {
                saved += if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) store(file) else copy(file)
            }
        } catch (e: Exception) {
            saved.forEach { it.remove() }
            throw e
        }
        return if (saved.size == 1) "下載/$FOLDER/${saved[0].name}" else "下載/$FOLDER（${saved.size} 個檔案）"
    }

    private class Saved(val name: String, val remove: () -> Unit)

    @RequiresApi(Build.VERSION_CODES.Q)
    private fun store(file: File): Saved {
        val resolver = context.contentResolver
        val values = ContentValues()
        values.put(MediaStore.MediaColumns.DISPLAY_NAME, file.name)
        values.put(MediaStore.MediaColumns.MIME_TYPE, mimeOf(file))
        values.put(MediaStore.MediaColumns.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/$FOLDER")
        // Nobody else sees the file before it is complete.
        values.put(MediaStore.MediaColumns.IS_PENDING, 1)
        val uri = resolver.insert(MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY), values)
            ?: throw IOException("Downloads is not available")
        val remove: () -> Unit = {
            try {
                resolver.delete(uri, null, null)
            } catch (e: RuntimeException) {
                // Then Android removes it when the time for a pending file is up.
            }
        }
        try {
            val target = resolver.openOutputStream(uri, "w") ?: throw IOException("cannot write to $uri")
            target.use { to -> file.inputStream().use { it.copyTo(to, BUFFER) } }
            values.clear()
            values.put(MediaStore.MediaColumns.IS_PENDING, 0)
            resolver.update(uri, values, null, null)
        } catch (e: Exception) {
            remove()
            throw e
        }
        // Android adds a number when the name was taken.
        val name = resolver.query(uri, arrayOf(MediaStore.MediaColumns.DISPLAY_NAME), null, null, null)?.use {
            if (it.moveToFirst()) it.getString(0) else null
        }
        return Saved(name ?: file.name, remove)
    }

    /** Android 8 and 9; needs the storage permission. */
    @Suppress("DEPRECATION")
    private fun copy(file: File): Saved {
        val folder = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), FOLDER)
        if (!folder.isDirectory && !folder.mkdirs()) throw IOException("cannot create $folder")
        val ending = if (file.extension.isEmpty()) "" else ".${file.extension}"
        var target = File(folder, file.name)
        var number = 1
        while (target.exists()) target = File(folder, "${file.nameWithoutExtension} (${number++})$ending")
        try {
            file.copyTo(target, bufferSize = BUFFER)
        } catch (e: Exception) {
            target.delete()
            throw e
        }
        MediaScannerConnection.scanFile(context, arrayOf(target.path), arrayOf(mimeOf(file)), null)
        return Saved(target.name) { target.delete() }
    }

    companion object {
        private const val FOLDER = "SwiftPrint"
        val PLACE = "${Environment.DIRECTORY_DOWNLOADS}/$FOLDER"
        private const val BUFFER = 256 * 1024

        fun mimeOf(file: File): String = FileTypes.mime(file.extension) ?: "application/octet-stream"
    }
}
