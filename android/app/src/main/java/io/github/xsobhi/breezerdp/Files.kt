package io.github.xsobhi.breezerdp

import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.ParcelFileDescriptor
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import java.io.File

class Picked(val name: String, val file: ParcelFileDescriptor)

/** Files another app handed over, until a session takes them. Main thread. */
object Shared {
    private var waiting = emptyList<Picked>()

    fun keep(files: List<Picked>) {
        waiting.forEach { it.file.close() }
        waiting = files
    }

    fun take() = waiting.also { waiting = emptyList() }
}

/** Opened now, while the permission to read them holds. Not for the main thread. */
fun Context.openFiles(uris: List<Uri>): List<Picked> =
    // Only what a provider hands out: a file path could point at our own files.
    uris.filter { it.scheme == "content" }.take(100).mapNotNull { uri ->
        runCatching {
            val name = contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                ?.use { if (it.moveToFirst()) it.getString(0) else null }
            var file = contentResolver.openFileDescriptor(uri, "r")!!
            // A stream without a length, as some cloud apps give: kept in a
            // file that is gone once it is closed.
            if (file.statSize < 0) {
                val copy = File.createTempFile("send", null, cacheDir)
                try {
                    ParcelFileDescriptor.AutoCloseInputStream(file).use { from -> copy.outputStream().use(from::copyTo) }
                    file = ParcelFileDescriptor.open(copy, ParcelFileDescriptor.MODE_READ_ONLY)
                } finally {
                    copy.delete()
                }
            }
            Picked(name ?: "file", file)
        }.getOrNull()
    }

/**
 * One file on its way into Downloads, `path` with the folders it was copied in
 * (made safe by the core). Before Android 10 that folder needs a permission, so
 * there it goes into the app's own download folder.
 */
class Incoming(private val context: Context, path: String) {
    private var uri: Uri? = null
    private var plain: File? = null
    val file: ParcelFileDescriptor

    init {
        val name = path.substringAfterLast('/')
        val folders = path.substringBeforeLast('/', "")
        if (Build.VERSION.SDK_INT >= 29) {
            val type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase())
            val values = ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, name)
                put(MediaStore.Downloads.MIME_TYPE, type ?: "application/octet-stream")
                put(MediaStore.Downloads.IS_PENDING, 1)
                if (folders.isNotEmpty()) put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/$folders")
            }
            uri = context.contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)!!
            file = context.contentResolver.openFileDescriptor(uri!!, "w")!!
        } else {
            val folder = File(context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS)!!, folders).apply { mkdirs() }
            plain = generateSequence(1) { it + 1 }.map { File(folder, if (it == 1) name else "$it $name") }.first { !it.exists() }
            file = ParcelFileDescriptor.open(plain, ParcelFileDescriptor.MODE_CREATE or ParcelFileDescriptor.MODE_WRITE_ONLY)
        }
    }

    /** What is not whole does not stay. */
    fun finish(whole: Boolean) {
        val at = uri
        when {
            !whole -> { at?.let { context.contentResolver.delete(it, null, null) }; plain?.delete() }
            Build.VERSION.SDK_INT >= 29 && at != null ->
                context.contentResolver.update(at, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null)
        }
    }
}

/** Saves the computer's files one after another. */
class Saver(
    private val context: Context,
    private val save: (Int, ParcelFileDescriptor) -> Boolean,
    private val progress: (String?) -> Unit,
    private val done: (saved: Int, of: Int) -> Unit,
) {
    private var names = emptyList<String>()
    private var next = 0
    private var whole = 0
    private var now: Incoming? = null

    val busy get() = now != null

    fun start(files: List<String>) {
        if (busy) return
        names = files
        next = 0
        whole = 0
        fetch()
    }

    private fun fetch() {
        val name = names.getOrNull(next) ?: return end()
        // A name the phone will not take is left out, the others still come.
        val target = runCatching { Incoming(context, name) }.getOrNull() ?: run { next++; return fetch() }
        now = target
        percent(0)
        // Refused: the computer has something else on its clipboard by now.
        if (!save(next, target.file)) stop().also { end() }
    }

    fun percent(value: Int) {
        if (busy) progress(context.getString(R.string.saving, names[next].substringAfterLast('/'), value))
    }

    fun result(ok: Boolean) {
        val target = now ?: return
        target.finish(ok)
        now = null
        if (ok) whole++
        next++
        fetch()
    }

    fun stop() {
        now?.finish(false)
        now = null
        progress(null)
    }

    private fun end() {
        progress(null)
        done(whole, names.size)
    }
}
