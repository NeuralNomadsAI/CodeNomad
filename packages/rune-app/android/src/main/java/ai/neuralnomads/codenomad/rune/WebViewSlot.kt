package ai.neuralnomads.codenomad.rune

import android.graphics.Bitmap
import android.graphics.Canvas
import android.util.Base64
import android.view.View
import android.webkit.CookieManager
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebView
import android.webkit.WebViewClient
import org.json.JSONObject
import java.io.ByteArrayOutputStream

// Android terminates the app unless every view sharing the lost renderer handles its loss.
internal open class PageClient(private val lost: () -> Unit) : WebViewClient() {
    final override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
        lost()
        return true
    }
}

internal data class SeededCookie(
    val url: String,
    val name: String,
    val path: String,
    val secure: Boolean,
    val httpOnly: Boolean,
)

/** One preview's native view and what its callbacks read. UI thread only. */
internal class WebViewSlot(
    val generation: Long,
    val restricted: Boolean,
    private val sidecarOrigin: String?,
    private val sidecarPrefix: String?,
    var origin: String?,
) {
    var view: WebView? = null
    var popup: PreviewPopup? = null
    /** The relayed project the next popup's bar names by [logicalOrigin]. */
    var relayPrefix: String? = null
    var logicalOrigin: String? = null
    var loadFailed = false
    var cookieManager: CookieManager? = null
    val seededCookies = mutableListOf<SeededCookie>()

    /** The size last asked for, to capture a view that was never laid out. */
    var width = 0
    var height = 0

    fun allows(url: String): Boolean =
        if (sidecarOrigin != null && sidecarPrefix != null) {
            WebViewHost.sidecarUrlAllowed(url, sidecarOrigin, sidecarPrefix)
        } else {
            WebViewHost.siteUrlAllowed(url, origin)
        }
}

/** The agent's native reads of one view, in the shapes of the desktop engines; `null` fails. */
internal object WebViewPageOps {
    fun screenshot(view: WebView, width: Int, height: Int): String? {
        if (view.width == 0 || view.height == 0) {
            if (width <= 0 || height <= 0) return null
            view.measure(
                View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY),
            )
            view.layout(view.left, view.top, view.left + width, view.top + height)
        }
        return try {
            val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
            try {
                val canvas = Canvas(bitmap)
                // A parent applies the scroll offset; a direct draw has to.
                canvas.translate(-view.scrollX.toFloat(), -view.scrollY.toFloat())
                view.draw(canvas)
                val png = ByteArrayOutputStream()
                if (bitmap.compress(Bitmap.CompressFormat.PNG, 100, png)) {
                    """{"data":"${Base64.encodeToString(png.toByteArray(), Base64.NO_WRAP)}"}"""
                } else {
                    null
                }
            } finally {
                bitmap.recycle()
            }
        } catch (_: Throwable) {
            null
        }
    }

    /** The current entry and its neighbours, with the current position in the list. */
    fun history(view: WebView): String? {
        val list = view.copyBackForwardList()
        val index = list.currentIndex
        if (index < 0) return null
        val entries = JSONObject().put("index", index)
        for ((key, at) in listOf("back" to index - 1, "current" to index, "forward" to index + 1)) {
            if (at in 0 until list.size) entries.put(key, list.getItemAtIndex(at).url)
        }
        return entries.toString()
    }

    fun traverse(view: WebView, steps: Int): Boolean =
        view.canGoBackOrForward(steps).also { if (it) view.goBackOrForward(steps) }
}
