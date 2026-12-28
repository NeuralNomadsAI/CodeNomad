package ai.neuralnomads.codenomad.rune

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.PorterDuff
import android.media.ImageReader
import android.util.Base64
import android.view.PixelCopy
import android.view.Surface
import android.view.View
import android.view.ViewGroup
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
    val preview: Boolean = false,
) {
    var view: WebView? = null
    var popup: PreviewPopup? = null
    /** The relayed project the next popup's bar names by [logicalOrigin]. */
    var relayPrefix: String? = null
    var logicalOrigin: String? = null
    var loadFailed = false
    var cookieManager: CookieManager? = null
    val seededCookies = mutableListOf<SeededCookie>()

    // SideCars and the offline reader follow the activity's lifecycle.
    var rendering = !preview

    fun applyRendering(resumed: Boolean) {
        val page = view ?: return
        if (resumed && rendering) page.onResume() else page.onPause()
        updatePopup(resumed)
    }

    // Let a sign-in window reply immediately, but wait for its own tab to present it.
    fun updatePopup(resumed: Boolean) {
        val window = popup ?: return
        if (resumed && view?.visibility == View.VISIBLE && !window.isShowing) window.show()
        if (resumed && window.isShowing) window.view.onResume() else window.view.onPause()
    }

    // A GONE child gets no layout pass. Its first operation can be input, before any capture.
    fun layoutHidden(bounds: ViewGroup.MarginLayoutParams) {
        val page = view ?: return
        if (!preview || page.visibility == View.VISIBLE) return
        page.measure(
            View.MeasureSpec.makeMeasureSpec(bounds.width, View.MeasureSpec.EXACTLY),
            View.MeasureSpec.makeMeasureSpec(bounds.height, View.MeasureSpec.EXACTLY),
        )
        val x = bounds.leftMargin
        val y = bounds.topMargin
        page.layout(x, y, x + bounds.width, y + bounds.height)
    }

    fun allows(url: String): Boolean =
        if (sidecarOrigin != null && sidecarPrefix != null) {
            WebViewHost.sidecarUrlAllowed(url, sidecarOrigin, sidecarPrefix)
        } else {
            WebViewHost.siteUrlAllowed(url, origin)
        }
}

/** The agent's native reads of one view, in the shapes of the desktop engines; `null` fails. */
internal object WebViewPageOps {
    fun screenshot(slot: WebViewSlot, request: Long, reply: (String?) -> Unit) {
        val view = slot.view ?: return reply(null)
        if (view.width <= 0 || view.height <= 0) return reply(null)
        // A never-shown WebView starts allocating its text and image tiles on the
        // first hardware draw. Give it a viewport before requesting the frame.
        if (view.isHardwareAccelerated && !view.isShown) {
            runCatching { target(view).use { render(view, it.surface) } }
        }
        // Immediately after onResume the last frame can still belong to the previous document.
        view.postVisualStateCallback(request, object : WebView.VisualStateCallback() {
            override fun onComplete(requestId: Long) {
                if (slot.view !== view) return reply(null)
                capture(slot, view, reply)
            }
        })
    }

    private fun target(view: WebView) =
        ImageReader.newInstance(view.width, view.height, PixelFormat.RGBA_8888, 1)

    private fun draw(view: WebView, canvas: Canvas) {
        canvas.drawColor(Color.TRANSPARENT, PorterDuff.Mode.CLEAR)
        // A parent applies the scroll offset; a direct draw has to.
        canvas.translate(-view.scrollX.toFloat(), -view.scrollY.toFloat())
        view.draw(canvas)
    }

    private fun render(view: WebView, surface: Surface) {
        val canvas = surface.lockHardwareCanvas()
        try {
            draw(view, canvas)
        } finally {
            surface.unlockCanvasAndPost(canvas)
        }
    }

    private fun capture(slot: WebViewSlot, view: WebView, reply: (String?) -> Unit) {
        val bitmap = runCatching {
            Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
        }.getOrNull() ?: return reply(null)
        fun finish(copied: Boolean) {
            val result = runCatching {
                if (slot.view !== view) return@runCatching null
                if (!copied) draw(view, Canvas(bitmap))
                val png = ByteArrayOutputStream()
                if (!bitmap.compress(Bitmap.CompressFormat.PNG, 100, png)) return@runCatching null
                """{"data":"${Base64.encodeToString(png.toByteArray(), Base64.NO_WRAP)}"}"""
            }.getOrNull()
            bitmap.recycle()
            reply(result)
        }

        // Software drawing omits accelerated canvas content. Render just this view to
        // a private surface: the application window can be showing another tab.
        if (!view.isHardwareAccelerated) return finish(false)
        val handler = view.handler ?: return finish(false)
        val reader = runCatching { target(view) }.getOrNull() ?: return finish(false)
        try {
            val surface = reader.surface
            render(view, surface)
            PixelCopy.request(surface, bitmap, { status ->
                reader.close()
                finish(status == PixelCopy.SUCCESS)
            }, handler)
        } catch (_: Throwable) {
            reader.close()
            finish(false)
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
}
