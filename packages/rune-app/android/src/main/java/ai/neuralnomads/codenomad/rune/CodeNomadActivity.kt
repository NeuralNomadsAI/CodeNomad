package ai.neuralnomads.codenomad.rune

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.os.Build
import android.os.Bundle
import android.view.ViewGroup
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import dev.rune.RuneActivity

/**
 * CodeNomad host activity extending [RuneActivity] to handle:
 * - on-demand QR pairing scans via Rune's handle-based pick bridge without requesting camera
 *   permission at app startup;
 * - native [android.webkit.WebView] overlays for session Web Previews and SideCars;
 * - in-app updates installed over the running app by [ApkInstaller].
 */
class CodeNomadActivity : RuneActivity() {

    private var pendingQrRequestId: Long? = null
    private var webViewHost: WebViewHost? = null
    private var webViewBackCallback: Any? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val contentRoot = findViewById<ViewGroup>(android.R.id.content)
        if (contentRoot != null) {
            val host = WebViewHost(this, contentRoot)
            host.attachNative()
            webViewHost = host
        }
        ApkInstaller.onCreate(this)
        if (Build.VERSION.SDK_INT >= 33) {
            val cb = OnBackInvokedCallback {
                if (webViewHost?.tryGoBack() == true) {
                    return@OnBackInvokedCallback
                }
                if (!runeView.handleBack()) {
                    onUnhandledBack()
                }
            }
            webViewBackCallback = cb
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                cb,
            )
        }
    }

    override fun onResume() {
        super.onResume()
        webViewHost?.onResume()
        ApkInstaller.onResume(this)
    }

    override fun onPause() {
        webViewHost?.onPause()
        ApkInstaller.onPause(this)
        super.onPause()
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        webViewHost?.updateDensity()
    }

    @Suppress("DEPRECATION")
    @Deprecated("Matches RuneActivity.onBackPressed for API < 33 fallback.")
    override fun onBackPressed() {
        if (webViewHost?.tryGoBack() == true) {
            return
        }
        super.onBackPressed()
    }

    override fun launchDocumentPicker(requestId: Long, intent: Intent) {
        if (intent.action == Intent.ACTION_OPEN_DOCUMENT && intent.type == QR_PAIRING_MIME) {
            startQrScan(requestId)
            return
        }
        super.launchDocumentPicker(requestId, intent)
    }

    private fun startQrScan(requestId: Long) {
        pendingQrRequestId?.let { previous ->
            pendingQrRequestId = null
            runeView.deliverDocumentPickCancelled(previous)
        }
        QrResultProvider.clear()
        pendingQrRequestId = requestId
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            launchQrScannerActivity(requestId)
        } else {
            requestPermissions(arrayOf(Manifest.permission.CAMERA), REQUEST_CODE_CAMERA_PERMISSION)
        }
    }

    @Suppress("DEPRECATION")
    private fun launchQrScannerActivity(requestId: Long) {
        try {
            val intent = Intent(this, QrScannerActivity::class.java)
            startActivityForResult(intent, REQUEST_CODE_QR_SCAN)
        } catch (_: Throwable) {
            pendingQrRequestId = null
            QrResultProvider.clear()
            runeView.deliverDocumentPickError(requestId, ERROR_CAMERA_UNAVAILABLE)
        }
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        if (requestCode == REQUEST_CODE_CAMERA_PERMISSION) {
            val requestId = pendingQrRequestId ?: return
            val granted = grantResults.isNotEmpty() &&
                grantResults[0] == PackageManager.PERMISSION_GRANTED
            if (granted) {
                launchQrScannerActivity(requestId)
            } else {
                pendingQrRequestId = null
                QrResultProvider.clear()
                runeView.deliverDocumentPickError(requestId, ERROR_CAMERA_PERMISSION_DENIED)
            }
            return
        }
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
    }

    @Suppress("DEPRECATION")
    @Deprecated("Matches RuneActivity.onActivityResult to stay free of AndroidX.")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode == ApkInstaller.REQUEST_CODE) {
            ApkInstaller.onInstallResult(resultCode)
            return
        }
        if (requestCode == REQUEST_CODE_QR_SCAN) {
            val requestId = pendingQrRequestId
            pendingQrRequestId = null
            if (requestId == null) {
                QrResultProvider.clear()
                return
            }
            when (resultCode) {
                Activity.RESULT_OK -> {
                    val uri = data?.data
                    if (uri != null) {
                        runeView.deliverDocumentPick(requestId, listOf(uri))
                    } else {
                        QrResultProvider.clear()
                        runeView.deliverDocumentPickCancelled(requestId)
                    }
                }
                QrScannerActivity.RESULT_ERROR -> {
                    QrResultProvider.clear()
                    val code = data?.getStringExtra(QrScannerActivity.EXTRA_ERROR)
                        ?: ERROR_CAMERA_UNAVAILABLE
                    runeView.deliverDocumentPickError(requestId, code)
                }
                else -> {
                    QrResultProvider.clear()
                    runeView.deliverDocumentPickCancelled(requestId)
                }
            }
            return
        }
        super.onActivityResult(requestCode, resultCode, data)
    }

    override fun onDestroy() {
        if (Build.VERSION.SDK_INT >= 33) {
            (webViewBackCallback as? OnBackInvokedCallback)?.let { cb ->
                onBackInvokedDispatcher.unregisterOnBackInvokedCallback(cb)
            }
            webViewBackCallback = null
        }
        webViewHost?.destroyAndDetach()
        webViewHost = null
        ApkInstaller.onDestroy(this)
        pendingQrRequestId = null
        QrResultProvider.clear()
        super.onDestroy()
    }

    companion object {
        const val QR_PAIRING_MIME: String = "application/vnd.codenomad.qr-pairing"
        const val ERROR_CAMERA_PERMISSION_DENIED: String = "camera_permission_denied"
        const val ERROR_CAMERA_UNAVAILABLE: String = "camera_unavailable"
        private const val REQUEST_CODE_QR_SCAN: Int = 0x5256
        private const val REQUEST_CODE_CAMERA_PERMISSION: Int = 0x5257
    }
}
