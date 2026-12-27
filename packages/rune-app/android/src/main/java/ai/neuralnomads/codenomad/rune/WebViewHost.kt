package ai.neuralnomads.codenomad.rune

import android.annotation.SuppressLint
import android.app.Activity
import android.graphics.Bitmap
import android.graphics.Color
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.Message
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.GeolocationPermissions
import android.webkit.JsPromptResult
import android.webkit.JsResult
import android.webkit.PermissionRequest
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebChromeClient.FileChooserParams
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import androidx.webkit.ProfileStore
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import java.util.Locale

/**
 * Native Android [WebView] overlay host attached above [dev.rune.RuneView] inside
 * [CodeNomadActivity].
 *
 * Every Rust-to-Kotlin mutation is dispatched to the Android UI thread and fenced by a monotonic
 * `generation` token so stale callbacks from a replaced or closed preview are never delivered.
 */
internal class WebViewHost(
    private val activity: Activity,
    rootContent: ViewGroup,
) {
    private data class SeededCookie(
        val url: String,
        val name: String,
        val path: String,
        val secure: Boolean,
        val httpOnly: Boolean,
    )

    private val mainHandler = Handler(Looper.getMainLooper())
    private val container = FrameLayout(activity).apply {
        visibility = View.GONE
        setBackgroundColor(Color.TRANSPARENT)
    }

    val fileChooser = PreviewFileChooser(activity)
    private val tabScript by lazy {
        activity.assets.open("tab.js").bufferedReader().use { it.readText() }
    }
    private var webView: WebView? = null
    private var popup: PreviewPopup? = null
    private var activeGeneration: Long = 0L
    private var activeRestricted: Boolean = true
    private var allowedSidecarOrigin: String? = null
    private var allowedSidecarPrefix: String? = null
    private var activeSidecarCookieManager: CookieManager? = null
    private val seededSidecarCookies = mutableListOf<SeededCookie>()
    private var currentOrigin: String? = null
    private var loadFailed: Boolean = false
    private var attachedToNative: Boolean = false
    private var destroyed: Boolean = false

    init {
        val params = FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT,
            ViewGroup.LayoutParams.MATCH_PARENT,
        )
        rootContent.addView(container, params)
    }

    fun attachNative() {
        if (attachedToNative || destroyed) return
        attachedToNative = true
        nativeAttach(currentDensity())
    }

    fun updateDensity() {
        if (!attachedToNative || destroyed) return
        nativeUpdateDensity(currentDensity())
    }

    fun onResume() {
        runOnUi {
            webView?.onResume()
            popup?.view?.onResume()
        }
    }

    fun onPause() {
        runOnUi {
            webView?.onPause()
            popup?.view?.onPause()
        }
    }

    /**
     * Navigates back inside the visible WebView when possible, returning `true` if consumed.
     * Returns `false` whenever the preview is hidden/occluded or at its history root so Rune
     * handles the Back press normally.
     */
    fun tryGoBack(): Boolean {
        val view = webView ?: return false
        if (destroyed || container.visibility != View.VISIBLE || view.visibility != View.VISIBLE) {
            return false
        }
        if (view.canGoBack()) {
            view.goBack()
            return true
        }
        return false
    }

    fun destroyAndDetach() {
        destroyed = true
        if (Looper.myLooper() == Looper.getMainLooper()) {
            destroyCurrentLocked()
        } else {
            mainHandler.post { destroyCurrentLocked() }
        }
        if (attachedToNative) {
            attachedToNative = false
            nativeDetach()
        }
    }

    // Called from Rust via JNI (may originate from any thread).
    @Suppress("unused")
    fun open(
        generation: Long,
        initialUrl: String,
        restricted: Boolean,
        sideCar: Boolean,
        sidecarOrigin: String,
        sidecarPrefix: String,
        cookieFields: Array<String>,
    ) {
        runOnUi {
            if (destroyed) return@runOnUi
            destroyCurrentLocked()

            val normOrigin = sidecarOrigin.trim().ifEmpty { null }
            val normPrefix = sidecarPrefix.trim().ifEmpty { null }
            val isSidecar = (normOrigin != null && normPrefix != null) || cookieFields.isNotEmpty()
            if (!isAllowedNavigationUrl(initialUrl)) {
                emitEvent(generation, EVENT_INIT_FAILED, "", false, false, false)
                return@runOnUi
            }
            if (normOrigin != null && normPrefix != null &&
                !sidecarUrlAllowed(initialUrl, normOrigin, normPrefix)
            ) {
                emitEvent(generation, EVENT_INIT_FAILED, "", false, false, false)
                return@runOnUi
            }
            // SideCar auth cookies must never touch the process-wide WebPreview CookieManager.
            // Fail closed when Chromium WebView MULTI_PROFILE isolation is unavailable.
            if (isSidecar && !WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) {
                emitEvent(generation, EVENT_INIT_FAILED, "", false, false, false)
                return@runOnUi
            }

            activeGeneration = generation
            activeRestricted = restricted
            allowedSidecarOrigin = normOrigin
            allowedSidecarPrefix = normPrefix
            currentOrigin = extractOrigin(initialUrl)
            loadFailed = false

            val (view, sidecarCm) = try {
                createConfiguredWebView(generation, restricted, sideCar, isSidecar)
            } catch (_: Throwable) {
                destroyCurrentLocked()
                emitEvent(generation, EVENT_INIT_FAILED, "", false, false, false)
                return@runOnUi
            }

            activeSidecarCookieManager = sidecarCm
            webView = view
            val lp = FrameLayout.LayoutParams(1, 1).apply {
                gravity = Gravity.TOP or Gravity.START
            }
            container.addView(view, lp)
            container.visibility = View.GONE
            view.visibility = View.GONE

            if (isSidecar && sidecarCm != null) {
                seedSidecarCookies(sidecarCm, cookieFields)
            }
            view.loadUrl(initialUrl)
            emitEvent(generation, EVENT_READY, "", false, false, false)
        }
    }

    @Suppress("unused")
    fun navigate(generation: Long, url: String) {
        runOnUi {
            if (destroyed || generation != activeGeneration) return@runOnUi
            val view = webView ?: return@runOnUi
            if (!isAllowedForActiveView(url)) return@runOnUi
            currentOrigin = extractOrigin(url) ?: currentOrigin
            view.loadUrl(url)
        }
    }

    @Suppress("unused")
    fun setBounds(generation: Long, x: Int, y: Int, width: Int, height: Int) {
        runOnUi {
            if (destroyed || generation != activeGeneration) return@runOnUi
            val view = webView ?: return@runOnUi
            val parentW = container.width
            val parentH = container.height
            val clampedX = x.coerceAtLeast(0)
            val clampedY = y.coerceAtLeast(0)
            val clampedW = if (parentW > 0) {
                width.coerceIn(1, (parentW - clampedX).coerceAtLeast(1))
            } else {
                width.coerceAtLeast(1)
            }
            val clampedH = if (parentH > 0) {
                height.coerceIn(1, (parentH - clampedY).coerceAtLeast(1))
            } else {
                height.coerceAtLeast(1)
            }
            val lp = (view.layoutParams as? FrameLayout.LayoutParams)
                ?: FrameLayout.LayoutParams(clampedW, clampedH)
            if (lp.width != clampedW || lp.height != clampedH ||
                lp.leftMargin != clampedX || lp.topMargin != clampedY
            ) {
                lp.gravity = Gravity.TOP or Gravity.START
                lp.width = clampedW
                lp.height = clampedH
                lp.leftMargin = clampedX
                lp.topMargin = clampedY
                view.layoutParams = lp
            }
        }
    }

    @Suppress("unused")
    fun setVisible(generation: Long, visible: Boolean) {
        runOnUi {
            if (destroyed || generation != activeGeneration) return@runOnUi
            val view = webView ?: return@runOnUi
            val mode = if (visible) View.VISIBLE else View.GONE
            if (view.visibility != mode) {
                view.visibility = mode
            }
            if (container.visibility != mode) {
                container.visibility = mode
            }
            if (visible) {
                container.bringToFront()
            }
        }
    }

    @Suppress("unused")
    fun goBack(generation: Long) {
        runOnUi {
            if (destroyed || generation != activeGeneration) return@runOnUi
            val view = webView ?: return@runOnUi
            if (view.canGoBack()) {
                view.goBack()
            }
        }
    }

    @Suppress("unused")
    fun goForward(generation: Long) {
        runOnUi {
            if (destroyed || generation != activeGeneration) return@runOnUi
            val view = webView ?: return@runOnUi
            if (view.canGoForward()) {
                view.goForward()
            }
        }
    }

    @Suppress("unused")
    fun reload(generation: Long) {
        runOnUi {
            if (destroyed || generation != activeGeneration) return@runOnUi
            webView?.reload()
        }
    }

    @Suppress("unused")
    fun close(generation: Long) {
        runOnUi {
            if (generation == activeGeneration) {
                destroyCurrentLocked()
            }
        }
    }

    private fun createConfiguredWebView(
        generation: Long,
        restricted: Boolean,
        sideCar: Boolean,
        isSidecar: Boolean,
    ): Pair<WebView, CookieManager?> {
        val view = WebView(activity)
        val sidecarCookieManager = if (isSidecar) {
            WebViewCompat.setProfile(view, SIDECAR_PROFILE_NAME)
            ProfileStore.getInstance().getOrCreateProfile(SIDECAR_PROFILE_NAME).cookieManager
        } else {
            null
        }
        configure(view, restricted, sideCar, sidecarCookieManager ?: CookieManager.getInstance())

        view.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(
                w: WebView?,
                request: WebResourceRequest?,
            ): Boolean {
                if (destroyed || generation != activeGeneration) return true
                val url = request?.url?.toString() ?: return true
                if (request.isForMainFrame) {
                    if (!isAllowedForActiveView(url)) {
                        return true
                    }
                    extractOrigin(url)?.let { currentOrigin = it }
                    emitEvent(generation, EVENT_NAVIGATION_STARTING, url, false, false, false)
                    return false
                }
                return !frameAllowed(url, currentOrigin)
            }

            override fun onPageStarted(w: WebView?, url: String?, favicon: Bitmap?) {
                if (destroyed || generation != activeGeneration || w == null) return
                loadFailed = false
                val safeUrl = url ?: ""
                // Re-enforce main-frame scope here so POST form submissions (which bypass
                // `shouldOverrideUrlLoading`) cannot navigate a SideCar or preview out of bounds.
                if (safeUrl.isNotEmpty() && !safeUrl.equals("about:blank", ignoreCase = true)) {
                    if (!isAllowedForActiveView(safeUrl)) {
                        w.stopLoading()
                        w.loadUrl("about:blank")
                        return
                    }
                    extractOrigin(safeUrl)?.let { currentOrigin = it }
                }
                if (safeUrl.isNotEmpty()) {
                    emitEvent(generation, EVENT_SOURCE_CHANGED, safeUrl, false, false, false)
                }
                emitEvent(
                    generation,
                    EVENT_HISTORY_CHANGED,
                    "",
                    w.canGoBack(),
                    w.canGoForward(),
                    false,
                )
            }

            override fun onPageFinished(w: WebView?, url: String?) {
                if (destroyed || generation != activeGeneration || w == null) return
                val safeUrl = url ?: ""
                if (safeUrl.isNotEmpty()) {
                    emitEvent(generation, EVENT_SOURCE_CHANGED, safeUrl, false, false, false)
                }
                emitEvent(
                    generation,
                    EVENT_NAVIGATION_COMPLETED,
                    "",
                    !loadFailed,
                    w.canGoBack(),
                    w.canGoForward(),
                )
            }

            override fun onReceivedError(
                w: WebView?,
                request: WebResourceRequest?,
                error: WebResourceError?,
            ) {
                if (destroyed || generation != activeGeneration || w == null) return
                if (request?.isForMainFrame == true) {
                    loadFailed = true
                    emitEvent(
                        generation,
                        EVENT_NAVIGATION_COMPLETED,
                        "",
                        false,
                        w.canGoBack(),
                        w.canGoForward(),
                    )
                }
            }

            override fun doUpdateVisitedHistory(w: WebView?, url: String?, isReload: Boolean) {
                if (destroyed || generation != activeGeneration || w == null) return
                val safeUrl = url ?: ""
                if (safeUrl.isNotEmpty()) {
                    emitEvent(generation, EVENT_SOURCE_CHANGED, safeUrl, false, false, false)
                }
                emitEvent(
                    generation,
                    EVENT_HISTORY_CHANGED,
                    "",
                    w.canGoBack(),
                    w.canGoForward(),
                    false,
                )
            }
        }

        view.webChromeClient = object : PreviewChrome(generation) {
            override fun onCreateWindow(
                w: WebView?,
                isDialog: Boolean,
                isUserGesture: Boolean,
                resultMsg: Message?,
            ): Boolean {
                if (destroyed || generation != activeGeneration || !isUserGesture) return false
                if (!sideCar) return openPopup(generation, resultMsg)
                if (activeRestricted) return false
                val directHref = w?.hitTestResult?.extra
                if (directHref != null &&
                    isAllowedNavigationUrl(directHref) &&
                    !isPrivatePreviewUrl(directHref)
                ) {
                    emitEvent(
                        generation,
                        EVENT_NEW_WINDOW_REQUESTED,
                        directHref,
                        false,
                        false,
                        false,
                    )
                    return false
                }
                return catchNewWindow(resultMsg) { target ->
                    if (!destroyed &&
                        generation == activeGeneration &&
                        !activeRestricted &&
                        isAllowedNavigationUrl(target) &&
                        !isPrivatePreviewUrl(target)
                    ) {
                        emitEvent(
                            generation,
                            EVENT_NEW_WINDOW_REQUESTED,
                            target,
                            false,
                            false,
                            false,
                        )
                    }
                }
            }
        }

        return Pair(view, sidecarCookieManager)
    }

    /** Settings, page script and downloads, alike in the preview and its popup. */
    @SuppressLint("SetJavaScriptEnabled")
    private fun configure(
        view: WebView,
        restricted: Boolean,
        isSideCar: Boolean,
        cookieManager: CookieManager = CookieManager.getInstance(),
    ) {
        val generation = activeGeneration
        val settings = view.settings
        settings.javaScriptEnabled = true
        settings.domStorageEnabled = true
        settings.allowFileAccess = false
        settings.allowContentAccess = false
        @Suppress("DEPRECATION")
        settings.allowFileAccessFromFileURLs = false
        @Suppress("DEPRECATION")
        settings.allowUniversalAccessFromFileURLs = false
        settings.mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
        settings.setSupportMultipleWindows(true)
        // Chromium then asks only on a user gesture; SideCars keep their setting.
        settings.javaScriptCanOpenWindowsAutomatically = isSideCar && !restricted
        @Suppress("DEPRECATION")
        settings.setGeolocationEnabled(false)
        settings.safeBrowsingEnabled = true

        cookieManager.setAcceptCookie(true)
        cookieManager.setAcceptThirdPartyCookies(view, !restricted && !isSideCar)

        if (restricted) {
            view.isLongClickable = false
            view.setOnLongClickListener { true }
        }

        // Ordinary links stay in the view; sign-in windows keep their opener.
        if (!isSideCar && WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) {
            WebViewCompat.addDocumentStartJavaScript(view, tabScript, setOf("*"))
        }

        view.setDownloadListener { url, _, _, _, _ ->
            if (destroyed || generation != activeGeneration || activeRestricted) return@setDownloadListener
            if (url != null &&
                isAllowedNavigationUrl(url) &&
                !isPrivatePreviewUrl(url)
            ) {
                emitEvent(generation, EVENT_NEW_WINDOW_REQUESTED, url, false, false, false)
            }
        }
    }

    /** A preview page's window, over the application, with its `window.opener`. */
    private fun openPopup(generation: Long, resultMsg: Message?): Boolean {
        val transport = resultMsg?.obj as? WebView.WebViewTransport ?: return false
        popup?.dismiss()
        val child = WebView(activity)
        configure(child, activeRestricted, isSideCar = false)
        val window = PreviewPopup(activity, child) {
            popup = null
            fileChooser.cancel()
        }
        child.webViewClient = popupClient(generation, window)
        child.webChromeClient = object : PreviewChrome(generation) {
            override fun onCloseWindow(w: WebView?) {
                mainHandler.post { window.dismiss() }
            }

            // A window asked by the popup loads in it instead of stacking another.
            override fun onCreateWindow(
                w: WebView?,
                isDialog: Boolean,
                isUserGesture: Boolean,
                resultMsg: Message?,
            ): Boolean = isUserGesture && catchNewWindow(resultMsg) { target ->
                if (popup === window && isAllowedNavigationUrl(target)) child.loadUrl(target)
            }
        }
        popup = window
        window.show()
        transport.webView = child
        resultMsg.sendToTarget()
        return true
    }

    /** The preview's URL guards without its events: the address bar stays the opener's. */
    private fun popupClient(generation: Long, window: PreviewPopup) = object : WebViewClient() {
        private var origin = currentOrigin

        private fun stale() = destroyed || generation != activeGeneration

        override fun shouldOverrideUrlLoading(
            w: WebView?,
            request: WebResourceRequest?,
        ): Boolean {
            if (stale()) return true
            val url = request?.url?.toString() ?: return true
            if (!request.isForMainFrame) return !frameAllowed(url, origin)
            return !siteUrlAllowed(url, origin)
        }

        // POST form submissions bypass `shouldOverrideUrlLoading`.
        override fun onPageStarted(w: WebView?, url: String?, favicon: Bitmap?) {
            if (w == null || url.isNullOrEmpty() || url.equals("about:blank", ignoreCase = true)) return
            if (stale() || !siteUrlAllowed(url, origin)) {
                w.stopLoading()
                w.loadUrl("about:blank")
                return
            }
            extractOrigin(url)?.let { origin = it }
        }

        // Shows the committed page's origin, not a pending navigation's.
        override fun doUpdateVisitedHistory(w: WebView?, url: String?, isReload: Boolean) {
            window.showOrigin(url)
        }
    }

    /**
     * Hands the address of a requested window to [open] through a one-shot catcher with
     * JavaScript, file and content access off, without keeping a second WebView alive.
     */
    private fun catchNewWindow(resultMsg: Message?, open: (String) -> Unit): Boolean {
        val transport = resultMsg?.obj as? WebView.WebViewTransport ?: return false
        val catcher = WebView(activity).apply {
            settings.javaScriptEnabled = false
            settings.allowFileAccess = false
            settings.allowContentAccess = false
        }
        var disposed = false
        val cleanup = Runnable {
            if (!disposed) {
                disposed = true
                catcher.stopLoading()
                catcher.webViewClient = WebViewClient()
                catcher.destroy()
            }
        }
        catcher.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(
                cw: WebView?,
                req: WebResourceRequest?,
            ): Boolean {
                req?.url?.toString()?.let(open)
                mainHandler.removeCallbacks(cleanup)
                mainHandler.post(cleanup)
                return true
            }
        }
        mainHandler.postDelayed(cleanup, 2000L)
        transport.webView = catcher
        resultMsg.sendToTarget()
        return true
    }

    /** Uploads, permissions and page dialogs, alike in the preview and its popup. */
    private open inner class PreviewChrome(private val generation: Long) : WebChromeClient() {
        override fun onShowFileChooser(
            w: WebView?,
            filePathCallback: ValueCallback<Array<Uri>>?,
            fileChooserParams: FileChooserParams?,
        ): Boolean {
            if (destroyed || generation != activeGeneration ||
                filePathCallback == null || fileChooserParams == null
            ) {
                return false
            }
            return fileChooser.show(filePathCallback, fileChooserParams)
        }

        override fun onPermissionRequest(request: PermissionRequest?) {
            request?.deny()
        }

        override fun onGeolocationPermissionsShowPrompt(
            origin: String?,
            callback: GeolocationPermissions.Callback?,
        ) {
            callback?.invoke(origin, false, false)
        }

        override fun onJsAlert(
            w: WebView?,
            url: String?,
            message: String?,
            result: JsResult?,
        ): Boolean {
            if (activeRestricted) {
                result?.cancel()
                return true
            }
            return false
        }

        override fun onJsConfirm(
            w: WebView?,
            url: String?,
            message: String?,
            result: JsResult?,
        ): Boolean {
            if (activeRestricted) {
                result?.cancel()
                return true
            }
            return false
        }

        override fun onJsPrompt(
            w: WebView?,
            url: String?,
            message: String?,
            defaultValue: String?,
            result: JsPromptResult?,
        ): Boolean {
            if (activeRestricted) {
                result?.cancel()
                return true
            }
            return false
        }

        override fun onJsBeforeUnload(
            w: WebView?,
            url: String?,
            message: String?,
            result: JsResult?,
        ): Boolean {
            if (activeRestricted) {
                result?.cancel()
                return true
            }
            return false
        }
    }

    private fun seedSidecarCookies(cm: CookieManager, cookieFields: Array<String>) {
        if (cookieFields.size < 6) return
        cm.setAcceptCookie(true)
        var i = 0
        while (i + 5 < cookieFields.size) {
            val name = cookieFields[i]
            val value = cookieFields[i + 1]
            val domain = cookieFields[i + 2]
            val path = cookieFields[i + 3].ifEmpty { "/" }
            val secure = cookieFields[i + 4] == "1"
            val httpOnly = cookieFields[i + 5] == "1"
            i += 6
            if (name.isEmpty() || domain.isEmpty() || containsControlOrSemicolon(name) ||
                containsControlOrSemicolon(value) || containsControlOrSemicolon(domain) ||
                containsControlOrSemicolon(path)
            ) {
                continue
            }
            val scheme = if (secure) "https" else "http"
            val cookieUrl = "$scheme://$domain/"
            val header = buildString {
                append(name).append('=').append(value)
                append("; Path=").append(path)
                if (secure) append("; Secure")
                if (httpOnly) append("; HttpOnly")
            }
            cm.setCookie(cookieUrl, header)
            seededSidecarCookies.add(SeededCookie(cookieUrl, name, path, secure, httpOnly))
        }
        cm.flush()
    }

    private fun clearSeededSidecarCookiesLocked() {
        val cm = activeSidecarCookieManager
        activeSidecarCookieManager = null
        if (cm != null) {
            for (cookie in seededSidecarCookies) {
                val expireHeader = buildString {
                    append(cookie.name).append("=; Path=").append(cookie.path).append("; Max-Age=0")
                    if (cookie.secure) append("; Secure")
                    if (cookie.httpOnly) append("; HttpOnly")
                }
                cm.setCookie(cookie.url, expireHeader)
            }
            cm.removeSessionCookies(null)
            cm.flush()
        }
        seededSidecarCookies.clear()
    }

    private fun destroyCurrentLocked() {
        popup?.dismiss()
        activeGeneration = 0L
        activeRestricted = true
        allowedSidecarOrigin = null
        allowedSidecarPrefix = null
        currentOrigin = null
        loadFailed = false
        clearSeededSidecarCookiesLocked()
        fileChooser.cancel()
        val current = webView
        webView = null
        if (current != null) {
            current.stopLoading()
            current.webChromeClient = null
            current.webViewClient = WebViewClient()
            current.setDownloadListener(null)
            current.onPause()
            container.removeView(current)
            current.destroy()
        }
        container.visibility = View.GONE
    }

    private fun isAllowedForActiveView(raw: String): Boolean {
        val origin = allowedSidecarOrigin
        val prefix = allowedSidecarPrefix
        return if (origin != null && prefix != null) {
            sidecarUrlAllowed(raw, origin, prefix)
        } else {
            siteUrlAllowed(raw, currentOrigin)
        }
    }

    private fun emitEvent(
        generation: Long,
        kind: Int,
        url: String,
        flag1: Boolean,
        flag2: Boolean,
        flag3: Boolean,
    ) {
        if (!attachedToNative || destroyed) return
        nativeOnEvent(generation, kind, url, flag1, flag2, flag3)
    }

    private fun currentDensity(): Float {
        val d = activity.resources.displayMetrics.density
        return if (d.isFinite() && d > 0f) d else 1f
    }

    private fun runOnUi(block: () -> Unit) {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            block()
        } else {
            mainHandler.post(block)
        }
    }

    private external fun nativeAttach(density: Float)
    private external fun nativeUpdateDensity(density: Float)
    private external fun nativeDetach()
    private external fun nativeOnEvent(
        generation: Long,
        kind: Int,
        url: String,
        flag1: Boolean,
        flag2: Boolean,
        flag3: Boolean,
    )

    companion object {
        private const val SIDECAR_PROFILE_NAME = "sidecars-shared-v1"
        private const val EVENT_READY = 1
        private const val EVENT_INIT_FAILED = 2
        private const val EVENT_NAVIGATION_STARTING = 3
        private const val EVENT_SOURCE_CHANGED = 4
        private const val EVENT_NAVIGATION_COMPLETED = 5
        private const val EVENT_HISTORY_CHANGED = 6
        private const val EVENT_NEW_WINDOW_REQUESTED = 7

        private fun containsControlOrSemicolon(value: String): Boolean {
            for (ch in value) {
                if (ch.code < 0x20 || ch.code == 0x7f || ch == ';') return true
            }
            return false
        }

        internal fun isAllowedNavigationUrl(raw: String): Boolean {
            val trimmed = raw.trim()
            if (trimmed.isEmpty() || trimmed.length > 4096) return false
            for (ch in trimmed) {
                if (ch.isISOControl()) return false
            }
            val sep = trimmed.indexOf("://")
            if (sep <= 0) return false
            val scheme = trimmed.substring(0, sep)
            if (!scheme.equals("http", ignoreCase = true) &&
                !scheme.equals("https", ignoreCase = true)
            ) {
                return false
            }
            val rest = trimmed.substring(sep + 3)
            val authorityEnd = rest.indexOfAny(charArrayOf('/', '?', '#')).let {
                if (it < 0) rest.length else it
            }
            val authority = rest.substring(0, authorityEnd)
            return authority.isNotEmpty() && !authority.contains('@')
        }

        internal fun extractOrigin(raw: String): String? {
            val trimmed = raw.trim()
            val sep = trimmed.indexOf("://")
            if (sep <= 0) return null
            val scheme = trimmed.substring(0, sep)
            val rest = trimmed.substring(sep + 3)
            val authorityEnd = rest.indexOfAny(charArrayOf('/', '?', '#')).let {
                if (it < 0) rest.length else it
            }
            val authority = rest.substring(0, authorityEnd)
            if (authority.isEmpty() || authority.contains('@')) return null
            return "${scheme.lowercase(Locale.US)}://${authority.lowercase(Locale.US)}"
        }

        internal fun siteUrlAllowed(raw: String, origin: String?): Boolean {
            if (isAllowedNavigationUrl(raw) || raw == "about:blank") return true
            if (raw.startsWith("blob:") && origin != null) {
                val inner = raw.substring(5)
                return isAllowedNavigationUrl(inner) && extractOrigin(inner) == origin
            }
            return false
        }

        private fun frameAllowed(url: String, origin: String?): Boolean =
            siteUrlAllowed(url, origin) || url.startsWith("data:", ignoreCase = true)

        internal fun isPrivatePreviewUrl(raw: String): Boolean {
            val trimmed = raw.trim()
            val sep = trimmed.indexOf("://")
            if (sep <= 0) return false
            val rest = trimmed.substring(sep + 3)
            val authorityEnd = rest.indexOfAny(charArrayOf('/', '?', '#')).let {
                if (it < 0) rest.length else it
            }
            val path = rest.substring(authorityEnd)
            return path == "/previews" || path.startsWith("/previews/")
        }

        internal fun sidecarUrlAllowed(
            raw: String,
            allowedOrigin: String,
            allowedPrefix: String,
        ): Boolean {
            if (raw == "about:blank") return true
            if (!isAllowedNavigationUrl(raw)) return false
            if (extractOrigin(raw) != allowedOrigin) return false
            val trimmed = raw.trim()
            val sep = trimmed.indexOf("://")
            if (sep <= 0) return false
            val rest = trimmed.substring(sep + 3)
            val authorityEnd = rest.indexOfAny(charArrayOf('/', '?', '#')).let {
                if (it < 0) rest.length else it
            }
            val pathAndMore = rest.substring(authorityEnd)
            val pathEnd = pathAndMore.indexOfAny(charArrayOf('?', '#')).let {
                if (it < 0) pathAndMore.length else it
            }
            val rawPath = pathAndMore.substring(0, pathEnd)
            if (rawPath.contains('\\')) return false
            val segments = ArrayDeque<String>()
            for (seg in rawPath.split('/')) {
                if (seg.isEmpty() || seg == "." || seg.equals("%2e", ignoreCase = true)) continue
                if (seg == ".." ||
                    seg.equals("%2e%2e", ignoreCase = true) ||
                    seg.equals(".%2e", ignoreCase = true) ||
                    seg.equals("%2e.", ignoreCase = true)
                ) {
                    if (segments.isNotEmpty()) segments.removeLast()
                    continue
                }
                segments.addLast(seg)
            }
            val normalized = "/" + segments.joinToString("/")
            val prefix = allowedPrefix.trimEnd('/')
            return normalized == prefix ||
                (normalized.startsWith(prefix) && normalized.getOrNull(prefix.length) == '/')
        }
    }
}
