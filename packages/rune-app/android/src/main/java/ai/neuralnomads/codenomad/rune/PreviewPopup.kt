package ai.neuralnomads.codenomad.rune

import android.app.Activity
import android.app.Dialog
import android.os.Build
import android.text.TextUtils
import android.view.Gravity
import android.view.KeyEvent
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.view.WindowManager
import android.webkit.WebView
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher

/**
 * Full-screen window of a preview page's popup: the page's origin and Close above the page.
 * Owns [view], destroyed on dismissal. UI thread only.
 */
internal class PreviewPopup(
    activity: Activity,
    val view: WebView,
    private val relayPrefix: String?,
    private val logicalOrigin: String?,
    private val onClosed: () -> Unit,
) : Dialog(activity, android.R.style.Theme_DeviceDefault_NoActionBar) {
    private val origin = TextView(context)
    private var closed = false

    init {
        val padding = (12 * context.resources.displayMetrics.density).toInt()
        origin.isSingleLine = true
        // The end of an origin names the site.
        origin.ellipsize = TextUtils.TruncateAt.START
        origin.setPadding(padding, 0, padding, 0)
        val close = Button(context, null, android.R.attr.borderlessButtonStyle).apply {
            setText(R.string.qr_scan_close)
            setOnClickListener { dismiss() }
        }
        val header = LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(origin, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(close)
        }
        val root = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            addView(header)
            addView(view, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        }
        setContentView(root)
        window?.let { window ->
            window.setLayout(MATCH_PARENT, MATCH_PARENT)
            window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
            if (Build.VERSION.SDK_INT >= 30) {
                window.setDecorFitsSystemWindows(false)
                root.setOnApplyWindowInsetsListener { content, insets ->
                    val bars = insets.getInsets(
                        WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or
                            WindowInsets.Type.ime(),
                    )
                    content.setPadding(bars.left, bars.top, bars.right, bars.bottom)
                    WindowInsets.CONSUMED
                }
            }
        }
        setOnKeyListener { _, keyCode, event ->
            if (keyCode != KeyEvent.KEYCODE_BACK) return@setOnKeyListener false
            if (event.action == KeyEvent.ACTION_UP) back()
            true
        }
    }

    override fun show() {
        super.show()
        // Registered after the dialog's own callback, so this one answers.
        if (Build.VERSION.SDK_INT >= 33) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                OnBackInvokedCallback { back() },
            )
        }
    }

    fun showOrigin(url: String?) {
        origin.text = WebViewHost.popupDisplayOrigin(url.orEmpty(), relayPrefix, logicalOrigin)
    }

    private fun back() {
        if (view.canGoBack()) view.goBack() else dismiss()
    }

    override fun dismiss() = close(rendererGone = false)

    fun rendererLost() = close(rendererGone = true)

    private fun close(rendererGone: Boolean) {
        if (closed) return
        closed = true
        super.dismiss()
        onClosed()
        if (!rendererGone) {
            view.stopLoading()
            view.webChromeClient = null
            view.webViewClient = PageClient {}
            view.setDownloadListener(null)
            view.onPause()
            view.loadUrl("about:blank")
        }
        (view.parent as? ViewGroup)?.removeView(view)
        if (!rendererGone) view.removeAllViews()
        view.destroy()
    }
}
