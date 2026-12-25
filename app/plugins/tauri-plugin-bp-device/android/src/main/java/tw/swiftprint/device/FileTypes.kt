package tw.swiftprint.device

/** What can be printed. The same MIME types are in the intent filters of AndroidManifest.xml. */
internal object FileTypes {
    private const val OFFICE = "application/vnd.openxmlformats-officedocument"

    /** Each with the ending a file of that type gets when it has none. */
    private val endings = linkedMapOf(
        "application/pdf" to "pdf",
        "image/jpeg" to "jpg",
        "image/png" to "png",
        "image/webp" to "webp",
        "image/bmp" to "bmp",
        "image/x-ms-bmp" to "bmp", // what Android called it before version 10
        "$OFFICE.wordprocessingml.document" to "docx",
        "application/msword" to "doc",
        "$OFFICE.presentationml.presentation" to "pptx",
        "application/vnd.ms-powerpoint" to "ppt",
        "$OFFICE.spreadsheetml.sheet" to "xlsx",
        "application/vnd.ms-excel" to "xls",
        "text/plain" to "txt",
    )

    /** Other usual endings of the same types. */
    private val more = mapOf("jpeg" to "image/jpeg", "log" to "text/plain")

    val mimes: Array<String> = endings.keys.toTypedArray()

    fun ending(mime: String?): String? = endings[mime?.substringBefore(';')?.trim()?.lowercase()]

    fun mime(ending: String): String? {
        val wanted = ending.lowercase()
        return more[wanted] ?: endings.entries.firstOrNull { it.value == wanted }?.key
    }

    /** One type that covers all of them, for the share sheet. */
    fun common(mimes: Collection<String>): String {
        val distinct = mimes.distinct()
        val group = distinct.map { it.substringBefore('/') }.distinct().singleOrNull()
        return distinct.singleOrNull() ?: if (group == null) "*/*" else "$group/*"
    }
}

/** File systems stop at 255 bytes; a Chinese character takes three. */
private const val LONGEST = 200
private const val LONGEST_ENDING = 10

/**
 * A file name made of what another app calls the file, which may be anything: a path, a name
 * without an ending, nothing at all. The result never leads out of its folder.
 */
internal fun safeName(name: String?, mime: String?): String {
    val clean = name.orEmpty()
        .substringAfterLast('/')
        .substringAfterLast('\\')
        .map { if (it.isISOControl() || it in "<>:\"|?*") '_' else it }
        .joinToString("")
        .trim(' ', '.')
    val dot = clean.lastIndexOf('.')
    var stem = clean
    var ending = ""
    if (dot > 0 && clean.length - dot - 1 <= LONGEST_ENDING) {
        stem = clean.substring(0, dot)
        ending = clean.substring(dot + 1)
    }
    // "report.2026" has no ending that says what it is, nor has "photo.jfif".
    val right = FileTypes.ending(mime)
    if (right != null && FileTypes.mime(ending) == null) {
        stem = clean
        ending = right
    }
    stem = shorten(stem, LONGEST).trimEnd(' ', '.').ifEmpty { "檔案" }
    return if (ending.isEmpty()) stem else "$stem.$ending"
}

/** Cuts between characters, not inside one. */
private fun shorten(text: String, bytes: Int): String {
    var used = 0
    var at = 0
    while (at < text.length) {
        val char = text.codePointAt(at)
        used += when {
            char < 0x80 -> 1
            char < 0x800 -> 2
            char < 0x10000 -> 3
            else -> 4
        }
        if (used > bytes) return text.substring(0, at)
        at += Character.charCount(char)
    }
    return text
}
