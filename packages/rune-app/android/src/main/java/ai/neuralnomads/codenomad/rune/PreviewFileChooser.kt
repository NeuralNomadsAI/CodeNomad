package ai.neuralnomads.codenomad.rune

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.webkit.MimeTypeMap
import android.webkit.ValueCallback
import android.webkit.WebChromeClient.FileChooserParams
import java.util.Locale

/**
 * Answers a preview's `<input type="file">` with the system document picker. Every accepted
 * callback is answered exactly once: an unanswered one blocks the input. UI thread only.
 */
internal class PreviewFileChooser(private val activity: Activity) {
    private var pending: ValueCallback<Array<Uri>>? = null

    @Suppress("DEPRECATION")
    fun show(callback: ValueCallback<Array<Uri>>, params: FileChooserParams): Boolean {
        cancel()
        pending = callback
        val types = mimeTypes(params.acceptTypes)
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = types.singleOrNull() ?: "*/*"
            if (types.size > 1) putExtra(Intent.EXTRA_MIME_TYPES, types.toTypedArray())
            putExtra(Intent.EXTRA_ALLOW_MULTIPLE, params.mode == FileChooserParams.MODE_OPEN_MULTIPLE)
        }
        try {
            activity.startActivityForResult(intent, REQUEST_CODE)
        } catch (_: ActivityNotFoundException) {
            cancel()
        } catch (_: SecurityException) {
            cancel()
        }
        return true
    }

    fun onResult(resultCode: Int, data: Intent?) {
        val clip = data?.clipData
        val uris = when {
            resultCode != Activity.RESULT_OK -> emptyList()
            clip != null -> (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri }
            else -> listOfNotNull(data?.data)
        }
        answer(if (uris.isEmpty()) null else uris.toTypedArray())
    }

    fun cancel() = answer(null)

    private fun answer(uris: Array<Uri>?) {
        val callback = pending ?: return
        pending = null
        callback.onReceiveValue(uris)
    }

    /** MIME types of an `accept` list; empty (any file) when one of its entries has none. */
    private fun mimeTypes(accept: Array<String>): List<String> {
        val types = accept.flatMap { it.split(',') }
            .map { it.trim().lowercase(Locale.US) }
            .filter { it.isNotEmpty() }
            .map {
                if (it.startsWith('.')) {
                    MimeTypeMap.getSingleton().getMimeTypeFromExtension(it.drop(1))
                } else {
                    it.takeIf { type -> '/' in type }
                }
            }
        // Filtering on the known ones alone would grey out files the page accepts.
        return if (null in types) emptyList() else types.filterNotNull().distinct()
    }

    companion object {
        const val REQUEST_CODE: Int = 0x4351
    }
}
