package ai.neuralnomads.codenomad.rune

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Bitmap
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient

/** The Files reader loads Rune's sandboxed srcdoc, with no site address or preview scripts. */
@SuppressLint("SetJavaScriptEnabled", "ViewConstructor")
internal class OfflineHtmlView(context: Context, leave: () -> Unit) : WebView(context) {
    init {
        settings.apply {
            javaScriptEnabled = true
            blockNetworkLoads = true
            allowFileAccess = false
            allowContentAccess = false
            setSupportMultipleWindows(true)
        }
        setDownloadListener { _, _, _, _, _ -> }
        webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                if (request.isForMainFrame) leave()
                return request.isForMainFrame || request.url.toString() !in setOf("about:srcdoc", "about:blank")
            }

            override fun onPageStarted(view: WebView, url: String?, favicon: Bitmap?) {
                if (url != "about:blank") {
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
