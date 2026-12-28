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
import android.widget.FrameLayout
import androidx.webkit.ProfileStore
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import java.util.Locale

/**
 * Native Android [WebView] overlay host attached above [dev.rune.RuneView] inside
 * [CodeNomadActivity].
 *
 * Every Rust-to-Kotlin call is dispatched to the Android UI thread and names one view's slot by
 * its monotonic `generation`, so a closed preview's callbacks are never delivered.
 */
internal class WebViewHost(
    private val activity: Activity,
    rootContent: ViewGroup,
) {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val container = FrameLayout(activity).apply {
        visibility = View.GONE
        setBackgroundColor(Color.TRANSPARENT)
    }

    val fileChooser = PreviewFileChooser(activity)
    private val tabScript by lazy {
        activity.assets.open("tab.js").bufferedReader().use { it.readText() }
    }
    private val slots = mutableMapOf<Long, WebViewSlot>()

    /** The view the file chooser answers. */
    private var chooserOwner: Long = 0L
    private var attachedToNative: Boolean = false
    private var destroyed: Boolean = false
    private var resumed = false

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
            resumed = true
            for (slot in slots.values) {
                slot.applyRendering(resumed)
                slot.popup?.view?.onResume()
            }
            showPendingPopup()
        }
    }

    fun onPause() {
        runOnUi {
            resumed = false
            for (slot in slots.values) {
                slot.applyRendering(resumed)
                slot.popup?.view?.onPause()
            }
        }
    }

    /**
     * Navigates back inside the visible WebView when possible, returning `true` if consumed.
     * Returns `false` whenever the preview is hidden/occluded or at its history root so Rune
     * handles the Back press normally.
     */
    fun tryGoBack(): Boolean {
        if (destroyed || container.visibility != View.VISIBLE) return false
        val view = slots.values.firstNotNullOfOrNull { slot ->
            slot.view?.takeIf { it.visibility == View.VISIBLE && it !is OfflineHtmlView }
        } ?: return false
        if (view.canGoBack()) {
            view.goBack()
            return true
        }
        return false
    }

    fun destroyAndDetach() {
        destroyed = true
        runOnUi { slots.keys.toList().forEach { destroyLocked(it) } }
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
        historyScript: String,
    ) {
        runOnUi {
            if (destroyed) return@runOnUi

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

            val slot = WebViewSlot(
                generation,
                restricted,
                normOrigin,
                normPrefix,
                extractOrigin(initialUrl),
                preview = !sideCar,
            )
            slots[generation] = slot

            val view = try {
                createConfiguredWebView(slot, sideCar, isSidecar, historyScript)
            } catch (_: Throwable) {
                destroyLocked(generation)
                emitEvent(generation, EVENT_INIT_FAILED, "", false, false, false)
                return@runOnUi
            }

            attach(slot, view)
            slot.cookieManager?.let { seedSidecarCookies(slot, it, cookieFields) }
            view.loadUrl(initialUrl)
            emitEvent(generation, EVENT_READY, "", false, false, false)
        }
    }

    private fun attach(slot: WebViewSlot, view: WebView) {
        slot.view = view
        view.visibility = View.GONE
        container.addView(view, FrameLayout.LayoutParams(1, 1, Gravity.TOP or Gravity.START))
        slot.applyRendering(resumed)
    }

    @Suppress("unused")
    fun loadHtml(generation: Long, html: String) {
        runOnUi {
            if (destroyed) return@runOnUi
            val slot = slots.getOrPut(generation) { WebViewSlot(generation, true, null, null, null) }
            try {
                val view = slot.view ?: OfflineHtmlView(activity, leave = {
                    if (live(generation) === slot) {
                        emitEvent(generation, EVENT_NAVIGATION_BLOCKED, "", false, false, false)
                    }
                }, lost = { rendererLost(slot) }).also {
                    it.webChromeClient = PreviewChrome(generation)
                    attach(slot, it)
                    emitEvent(generation, EVENT_READY, "", false, false, false)
                }
                (view as OfflineHtmlView).showDocument(html)
            } catch (_: Throwable) {
                destroyLocked(generation)
                emitEvent(generation, EVENT_INIT_FAILED, "", false, false, false)
            }
        }
    }

    @Suppress("unused")
    fun navigate(generation: Long, url: String) {
        runOnUi {
            val slot = live(generation) ?: return@runOnUi
            val view = slot.view ?: return@runOnUi
            if (!slot.allows(url)) return@runOnUi
            slot.origin = extractOrigin(url) ?: slot.origin
            view.loadUrl(url)
        }
    }

    @Suppress("unused")
    fun setPopupOrigin(generation: Long, relayPrefix: String, logicalOrigin: String) {
        runOnUi {
            val slot = live(generation) ?: return@runOnUi
            slot.relayPrefix = relayPrefix.ifEmpty { null }
            slot.logicalOrigin = logicalOrigin.ifEmpty { null }
        }
    }

    @Suppress("unused")
    fun setBounds(generation: Long, x: Int, y: Int, width: Int, height: Int) {
        runOnUi {
            val slot = live(generation) ?: return@runOnUi
            val view = slot.view ?: return@runOnUi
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
            slot.layoutHidden(lp)
        }
    }

    @Suppress("unused")
    fun setVisible(generation: Long, visible: Boolean, rendering: Boolean) {
        runOnUi {
            val slot = live(generation) ?: return@runOnUi
            val view = slot.view ?: return@runOnUi
            // GONE hides the pixels but WebView still animates in a visible activity.
            slot.rendering = rendering
            view.visibility = if (visible) View.VISIBLE else View.GONE
            slot.applyRendering(resumed)
            if (visible) {
                view.bringToFront()
                container.bringToFront()
                showPendingPopup()
            }
            updateContainer()
        }
    }

    @Suppress("unused")
    fun goBack(generation: Long) {
        runOnUi {
            val view = live(generation)?.view ?: return@runOnUi
            if (view.canGoBack()) {
                view.goBack()
            }
        }
    }

    @Suppress("unused")
    fun goForward(generation: Long) {
        runOnUi {
            val view = live(generation)?.view ?: return@runOnUi
            if (view.canGoForward()) {
                view.goForward()
            }
        }
    }

    @Suppress("unused")
    fun reload(generation: Long) {
        runOnUi { live(generation)?.view?.reload() }
    }

    @Suppress("unused")
    fun close(generation: Long) {
        runOnUi { destroyLocked(generation) }
    }

    @Suppress("unused")
    fun evaluate(generation: Long, request: Long, script: String) {
        runOnUi {
            val view = live(generation)?.view ?: return@runOnUi reply(generation, request, null)
            view.evaluateJavascript(script) { reply(generation, request, it) }
        }
    }

    @Suppress("unused")
    fun screenshot(generation: Long, request: Long) {
        runOnUi {
            val slot = live(generation) ?: return@runOnUi reply(generation, request, null)
            WebViewPageOps.screenshot(slot, request) { reply(generation, request, it) }
        }
    }

    @Suppress("unused")
    fun history(generation: Long, request: Long) {
        runOnUi {
            val entries = live(generation)?.view?.let { WebViewPageOps.history(it) }
            reply(generation, request, entries)
        }
    }

    private fun live(generation: Long): WebViewSlot? =
        if (destroyed) null else slots[generation]

    private fun reply(generation: Long, request: Long, value: String?) {
        if (!attachedToNative || destroyed) return
        nativeOnResult(generation, request, value)
    }

    private fun createConfiguredWebView(
        slot: WebViewSlot,
        sideCar: Boolean,
        isSidecar: Boolean,
        historyScript: String,
    ): WebView {
        val generation = slot.generation
        val view = WebView(activity)
        if (isSidecar) {
            WebViewCompat.setProfile(view, SIDECAR_PROFILE_NAME)
            slot.cookieManager =
                ProfileStore.getInstance().getOrCreateProfile(SIDECAR_PROFILE_NAME).cookieManager
        }
        configure(view, slot, sideCar, slot.cookieManager ?: CookieManager.getInstance())
        if (!sideCar && historyScript.isNotEmpty() &&
            WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)
        ) {
            WebViewCompat.addDocumentStartJavaScript(view, historyScript, setOf("*"))
        }

        view.webViewClient = object : PageClient({ rendererLost(slot) }) {
            override fun shouldOverrideUrlLoading(
                w: WebView?,
                request: WebResourceRequest?,
            ): Boolean {
                val current = live(generation) ?: return true
                val url = request?.url?.toString() ?: return true
                if (request.isForMainFrame) {
                    if (!current.allows(url)) {
                        return true
                    }
                    extractOrigin(url)?.let { current.origin = it }
                    return false
                }
                return !frameAllowed(url, current.origin)
            }

            override fun onPageStarted(w: WebView?, url: String?, favicon: Bitmap?) {
                val current = live(generation) ?: return
                if (w == null) return
                current.loadFailed = false
                val safeUrl = url ?: ""
                // Re-enforce main-frame scope here so POST form submissions (which bypass
                // `shouldOverrideUrlLoading`) cannot navigate a SideCar or preview out of bounds.
                if (safeUrl.isNotEmpty() && !safeUrl.equals("about:blank", ignoreCase = true)) {
                    if (!current.allows(safeUrl)) {
                        w.stopLoading()
                        w.loadUrl("about:blank")
                        return
                    }
                    extractOrigin(safeUrl)?.let { current.origin = it }
                    // loadUrl, POST, reload and history traversal can skip shouldOverrideUrlLoading.
                    emitEvent(generation, EVENT_NAVIGATION_STARTING, safeUrl, false, false, false)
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
                val current = live(generation) ?: return
                if (w == null) return
                val safeUrl = url ?: ""
                if (safeUrl.isNotEmpty()) {
                    emitEvent(generation, EVENT_SOURCE_CHANGED, safeUrl, false, false, false)
                }
                // Going back does not always report the title again.
                emitEvent(generation, EVENT_TITLE_CHANGED, w.title.orEmpty(), false, false, false)
                emitEvent(
                    generation,
                    EVENT_NAVIGATION_COMPLETED,
                    "",
                    !current.loadFailed,
                    w.canGoBack(),
                    w.canGoForward(),
                )
            }

            override fun onReceivedError(
                w: WebView?,
                request: WebResourceRequest?,
                error: WebResourceError?,
            ) {
                val current = live(generation) ?: return
                if (w == null) return
                if (request?.isForMainFrame == true) {
                    current.loadFailed = true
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
                if (live(generation) == null || w == null) return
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
            override fun onReceivedTitle(w: WebView?, title: String?) {
                if (live(generation) == null) return
                emitEvent(generation, EVENT_TITLE_CHANGED, title.orEmpty(), false, false, false)
            }

            override fun onCreateWindow(
                w: WebView?,
                isDialog: Boolean,
                isUserGesture: Boolean,
                resultMsg: Message?,
            ): Boolean {
                val current = live(generation) ?: return false
                if (!isUserGesture) return false
                if (!sideCar) return openPopup(current, resultMsg)
                if (current.restricted) return false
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
                    if (live(generation)?.restricted == false &&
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

        return view
    }

    /** Settings, page script and downloads, alike in the preview and its popup. */
    @SuppressLint("SetJavaScriptEnabled")
    private fun configure(
        view: WebView,
        slot: WebViewSlot,
        isSideCar: Boolean,
        cookieManager: CookieManager = CookieManager.getInstance(),
    ) {
        val generation = slot.generation
        val restricted = slot.restricted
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
            if (live(generation) == null || restricted) return@setDownloadListener
            if (url != null &&
                isAllowedNavigationUrl(url) &&
                !isPrivatePreviewUrl(url)
            ) {
                emitEvent(generation, EVENT_NEW_WINDOW_REQUESTED, url, false, false, false)
            }
        }
    }

    /** A pending sign-in can reply without covering a different tab or dialog. */
    private fun showPendingPopup() {
        if (destroyed || !resumed || activity.isFinishing || activity.isDestroyed) return
        if (slots.values.any { it.popup != null }) return
        val slot = slots.values.firstOrNull {
            it.pendingPopup != null && it.view?.visibility == View.VISIBLE
        } ?: return
        val popup = slot.pendingPopup ?: return
        slot.pendingPopup = null
        slot.popup = popup
        popup.show()
        popup.view.onResume()
    }

    /** A preview page's window, over the application, with its `window.opener`. */
    private fun openPopup(slot: WebViewSlot, resultMsg: Message?): Boolean {
        val transport = resultMsg?.obj as? WebView.WebViewTransport ?: return false
        slot.pendingPopup?.dismiss()
        if (resumed && slot.view?.visibility == View.VISIBLE) slot.popup?.dismiss()
        val child = WebView(activity)
        configure(child, slot, isSideCar = false)
        val window = PreviewPopup(activity, child, slot.relayPrefix, slot.logicalOrigin) {
            if (slot.pendingPopup?.view === child) slot.pendingPopup = null
            if (slot.popup?.view === child) {
                slot.popup = null
                cancelChooser(slot.generation)
                mainHandler.post { showPendingPopup() }
            }
        }
        child.webViewClient = popupClient(slot, window)
        child.webChromeClient = object : PreviewChrome(slot.generation) {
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
                if ((slot.popup === window || slot.pendingPopup === window) &&
                    isAllowedNavigationUrl(target)
                ) child.loadUrl(target)
            }
        }
        slot.pendingPopup = window
        transport.webView = child
        resultMsg.sendToTarget()
        showPendingPopup()
        // The transport message replaces the child's initial web contents.
        // Pausing before that handoff leaves the new page animating.
        mainHandler.post {
            if (slot.pendingPopup === window) child.onPause()
        }
        return true
    }

    /** The preview's URL guards without its events: the address bar stays the opener's. */
    private fun popupClient(slot: WebViewSlot, window: PreviewPopup) = object : PageClient(window::rendererLost) {
        private var origin = slot.origin

        private fun stale() = live(slot.generation) == null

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
                catcher.destroy()
            }
        }
        catcher.webViewClient = object : PageClient({
            mainHandler.removeCallbacks(cleanup)
            cleanup.run()
        }) {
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
        private fun restricted() = live(generation)?.restricted != false

        override fun onShowFileChooser(
            w: WebView?,
            filePathCallback: ValueCallback<Array<Uri>>?,
            fileChooserParams: FileChooserParams?,
        ): Boolean {
            if (live(generation) == null ||
                filePathCallback == null || fileChooserParams == null
            ) {
                return false
            }
            chooserOwner = generation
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
            if (restricted()) {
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
            if (restricted()) {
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
            if (restricted()) {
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
            if (restricted()) {
                result?.cancel()
                return true
            }
            return false
        }
    }

    private fun seedSidecarCookies(
        slot: WebViewSlot,
        cm: CookieManager,
        cookieFields: Array<String>,
    ) {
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
            slot.seededCookies.add(SeededCookie(cookieUrl, name, path, secure, httpOnly))
        }
        cm.flush()
    }

    /** The SideCar profile is shared: what another open view seeded stays. */
    private fun clearSeededSidecarCookiesLocked(slot: WebViewSlot) {
        val cm = slot.cookieManager ?: return
        for (cookie in slot.seededCookies) {
            if (slots.values.any { cookie in it.seededCookies }) continue
            val expireHeader = buildString {
                append(cookie.name).append("=; Path=").append(cookie.path).append("; Max-Age=0")
                if (cookie.secure) append("; Secure")
                if (cookie.httpOnly) append("; HttpOnly")
            }
            cm.setCookie(cookie.url, expireHeader)
        }
        if (slots.values.none { it.cookieManager != null }) cm.removeSessionCookies(null)
        cm.flush()
    }

    private fun rendererLost(slot: WebViewSlot) {
        val generation = slot.generation
        if (live(generation) !== slot) return
        // Only the offline reader can restore a draft without repeating a site request.
        val event = if (slot.view is OfflineHtmlView) EVENT_OFFLINE_HTML_LOST else EVENT_INIT_FAILED
        destroyLocked(generation, rendererGone = true)
        emitEvent(generation, event, "", false, false, false)
    }

    private fun destroyLocked(generation: Long, rendererGone: Boolean = false) {
        val slot = slots[generation] ?: return
        for (window in listOfNotNull(slot.popup, slot.pendingPopup)) {
            if (rendererGone) window.rendererLost() else window.dismiss()
        }
        slots.remove(generation)
        clearSeededSidecarCookiesLocked(slot)
        cancelChooser(generation)
        val current = slot.view
        slot.view = null
        if (current != null) {
            if (!rendererGone) {
                current.stopLoading()
                current.webChromeClient = null
                current.webViewClient = PageClient {}
                current.setDownloadListener(null)
                current.onPause()
            }
            container.removeView(current)
            current.destroy()
        }
        updateContainer()
    }

    private fun updateContainer() {
        val shown = slots.values.any { it.view?.visibility == View.VISIBLE }
        container.visibility = if (shown) View.VISIBLE else View.GONE
    }

    private fun cancelChooser(generation: Long) {
        if (chooserOwner == generation) fileChooser.cancel()
    }

    /** [text] is the address, or the title of `EVENT_TITLE_CHANGED`. */
    private fun emitEvent(
        generation: Long,
        kind: Int,
        text: String,
        flag1: Boolean,
        flag2: Boolean,
        flag3: Boolean,
    ) {
        if (!attachedToNative || destroyed) return
        nativeOnEvent(generation, kind, text, flag1, flag2, flag3)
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
    private external fun nativeOnResult(generation: Long, request: Long, value: String?)

    companion object {
        private const val SIDECAR_PROFILE_NAME = "sidecars-shared-v1"
        private const val EVENT_READY = 1
        private const val EVENT_INIT_FAILED = 2
        private const val EVENT_NAVIGATION_STARTING = 3
        private const val EVENT_SOURCE_CHANGED = 4
        private const val EVENT_NAVIGATION_COMPLETED = 5
        private const val EVENT_HISTORY_CHANGED = 6
        private const val EVENT_NEW_WINDOW_REQUESTED = 7
        private const val EVENT_TITLE_CHANGED = 8
        private const val EVENT_NAVIGATION_BLOCKED = 9
        private const val EVENT_OFFLINE_HTML_LOST = 10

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

        /** `policy::popup_display_origin` of the Rust crate. */
        internal fun popupDisplayOrigin(
            url: String,
            relayPrefix: String?,
            logicalOrigin: String?,
        ): String {
            if (relayPrefix != null && logicalOrigin != null && url.startsWith(relayPrefix)) {
                val next = url.getOrNull(relayPrefix.length)
                if (next == null || next == '/' || next == '?' || next == '#') return logicalOrigin
            }
            return extractOrigin(url.removePrefix("blob:"))
                ?.takeIf { it.startsWith("http://") || it.startsWith("https://") }
                .orEmpty()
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
