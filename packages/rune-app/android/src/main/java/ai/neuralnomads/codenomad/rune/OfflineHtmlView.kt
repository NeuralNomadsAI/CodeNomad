package ai.neuralnomads.codenomad.rune

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Bitmap
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebView
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature

/** The Files reader loads Rune's sandboxed srcdoc, with no site address or preview scripts. */
@SuppressLint("SetJavaScriptEnabled", "ViewConstructor")
internal class OfflineHtmlView(context: Context, leave: () -> Unit, lost: () -> Unit) : WebView(context) {
    init {
        if (WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) {
            WebViewCompat.setProfile(this, "offline-html")
        }
        settings.apply {
            javaScriptEnabled = true
            blockNetworkLoads = true
            allowFileAccess = false
            allowContentAccess = false
            setSupportMultipleWindows(true)
        }
        setDownloadListener { _, _, _, _, _ -> }
        webViewClient = object : PageClient(lost) {
            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                if (request.isForMainFrame) leave()
                return request.isForMainFrame || request.url.toString() !in setOf("about:srcdoc", "about:blank")
            }

            override fun onPageStarted(view: WebView, url: String?, favicon: Bitmap?) {
                if (!url.isNullOrEmpty() && !url.equals("about:blank", ignoreCase = true)) {
                    view.stopLoading()
                    leave()
                }
            }

            override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) {
                if (request.isForMainFrame) leave()
            }
        }
    }

    fun showDocument(html: String) {
        loadDataWithBaseURL(null, html, "text/html", "UTF-8", null)
    }
}
