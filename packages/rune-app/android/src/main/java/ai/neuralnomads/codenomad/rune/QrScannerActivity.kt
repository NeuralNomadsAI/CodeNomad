package ai.neuralnomads.codenomad.rune

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ColorFilter
import android.graphics.ImageFormat
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PixelFormat
import android.graphics.RectF
import android.graphics.SurfaceTexture
import android.graphics.drawable.Drawable
import android.hardware.camera2.CameraAccessException
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CameraMetadata
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.hardware.display.DisplayManager
import android.media.Image
import android.media.ImageReader
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.SystemClock
import android.text.TextUtils
import android.util.Size
import android.util.TypedValue
import android.view.Display
import android.view.Gravity
import android.view.Surface
import android.view.TextureView
import android.view.View
import android.view.ViewGroup
import android.view.Window
import android.view.WindowInsets
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.ImageButton
import android.widget.LinearLayout
import android.widget.TextView
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.NotFoundException
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.GlobalHistogramBinarizer
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import java.util.EnumMap
import java.util.concurrent.Semaphore
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.abs

/**
 * Lightweight Camera2 + ZXing QR code scanner activity.
 *
 * Keeps decoded pairing URLs strictly out of logs and Intent extras by handing them to
 * [QrResultProvider] under a single-use random content URI.
 */
class QrScannerActivity : Activity() {

    private lateinit var textureView: TextureView
    private lateinit var topBar: LinearLayout
    private lateinit var torchButton: ImageButton
    private lateinit var closeButton: ImageButton

    private val mainHandler = Handler(Looper.getMainLooper())
    private var backCallback: Any? = null
    private var displayListenerRegistered = false
    private var lastAppliedRotation: Int = -1

    private var backgroundThread: HandlerThread? = null
    private var backgroundHandler: Handler? = null

    private val cameraOpenCloseLock = Semaphore(1)
    private val cameraOpenPending = AtomicBoolean(false)
    @Volatile
    private var cameraDevice: CameraDevice? = null
    @Volatile
    private var captureSession: CameraCaptureSession? = null
    private var previewRequestBuilder: CaptureRequest.Builder? = null
    private var previewSurface: Surface? = null
    private var imageReader: ImageReader? = null

    private var cameraId: String? = null
    private var sensorOrientation: Int = 90
    private var hasFlash: Boolean = false
    private var supportsContinuousAf: Boolean = false
    private var torchEnabled: Boolean = false
    private var previewSize: Size = Size(1280, 720)
    private var analysisSize: Size = Size(960, 720)

    private val delivered = AtomicBoolean(false)
    @Volatile
    private var isClosing = false

    private val qrReader = QRCodeReader()
    private val decodeHints: Map<DecodeHintType, Any> = EnumMap<DecodeHintType, Any>(DecodeHintType::class.java).apply {
        put(DecodeHintType.CHARACTER_SET, "UTF-8")
    }
    private var yBuffer: ByteArray = ByteArray(0)
    private var lastDecodeElapsedMs: Long = 0L
    private var decodeAttemptCount: Int = 0

    private val displayListener = object : DisplayManager.DisplayListener {
        override fun onDisplayAdded(displayId: Int) = Unit
        override fun onDisplayRemoved(displayId: Int) = Unit
        override fun onDisplayChanged(displayId: Int) {
            if (displayId != currentDisplayId()) return
            val rotation = currentDisplayRotation()
            if (rotation != lastAppliedRotation && textureView.width > 0 && textureView.height > 0) {
                configureTransform(textureView.width, textureView.height)
            }
        }
    }

    private val surfaceTextureListener = object : TextureView.SurfaceTextureListener {
        override fun onSurfaceTextureAvailable(surface: SurfaceTexture, width: Int, height: Int) {
            openCamera(width, height)
        }

        override fun onSurfaceTextureSizeChanged(surface: SurfaceTexture, width: Int, height: Int) {
            configureTransform(width, height)
        }

        override fun onSurfaceTextureDestroyed(surface: SurfaceTexture): Boolean = true

        override fun onSurfaceTextureUpdated(surface: SurfaceTexture) = Unit
    }

    private val imageAvailableListener = ImageReader.OnImageAvailableListener { reader ->
        if (isClosing || delivered.get()) return@OnImageAvailableListener
        val image = try {
            reader.acquireLatestImage()
        } catch (_: IllegalStateException) {
            null
        } ?: return@OnImageAvailableListener
        try {
            decodeImage(image)
        } catch (_: IllegalStateException) {
            // ImageReader closed concurrently during teardown.
        } finally {
            try {
                image.close()
            } catch (_: IllegalStateException) {
                // Image already closed with its reader.
            }
        }
    }

    private val cameraStateCallback = object : CameraDevice.StateCallback() {
        override fun onOpened(camera: CameraDevice) {
            if (isClosing || isFinishing || isDestroyed || delivered.get()) {
                camera.close()
                releaseCameraOpenPermit()
                return
            }
            cameraDevice = camera
            releaseCameraOpenPermit()
            createCameraPreviewSession()
        }

        override fun onDisconnected(camera: CameraDevice) {
            releaseCameraOpenPermit()
            camera.close()
            if (cameraDevice === camera) {
                cameraDevice = null
            }
            if (!isClosing && !delivered.get()) {
                failAndFinish(CodeNomadActivity.ERROR_CAMERA_UNAVAILABLE)
            }
        }

        override fun onError(camera: CameraDevice, error: Int) {
            releaseCameraOpenPermit()
            camera.close()
            if (cameraDevice === camera) {
                cameraDevice = null
            }
            if (!isClosing && !delivered.get()) {
                failAndFinish(CodeNomadActivity.ERROR_CAMERA_UNAVAILABLE)
            }
        }
    }

    private fun releaseCameraOpenPermit() {
        if (cameraOpenPending.compareAndSet(true, false)) {
            cameraOpenCloseLock.release()
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        requestWindowFeature(Window.FEATURE_NO_TITLE)
        configureEdgeToEdge()
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        setContentView(buildContentView())
        actionBar?.hide()

        if (Build.VERSION.SDK_INT >= 33) {
            val cb = OnBackInvokedCallback { cancelAndFinish() }
            backCallback = cb
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                cb,
            )
        }
    }

    override fun onResume() {
        super.onResume()
        if (delivered.get()) return
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            failAndFinish(CodeNomadActivity.ERROR_CAMERA_PERMISSION_DENIED)
            return
        }
        isClosing = false
        registerDisplayListener()
        startBackgroundThread()
        if (textureView.isAvailable) {
            openCamera(textureView.width, textureView.height)
        } else {
            textureView.surfaceTextureListener = surfaceTextureListener
        }
    }

    override fun onPause() {
        teardownCamera()
        super.onPause()
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        textureView.post {
            if (textureView.width > 0 && textureView.height > 0) {
                configureTransform(textureView.width, textureView.height)
            }
        }
    }

    @Suppress("DEPRECATION")
    @Deprecated("API < 33 back fallback")
    override fun onBackPressed() {
        cancelAndFinish()
    }

    override fun onDestroy() {
        if (Build.VERSION.SDK_INT >= 33) {
            (backCallback as? OnBackInvokedCallback)?.let { cb ->
                onBackInvokedDispatcher.unregisterOnBackInvokedCallback(cb)
            }
            backCallback = null
        }
        teardownCamera()
        super.onDestroy()
    }

    private fun registerDisplayListener() {
        if (displayListenerRegistered) return
        val dm = getSystemService(Context.DISPLAY_SERVICE) as? DisplayManager ?: return
        dm.registerDisplayListener(displayListener, mainHandler)
        displayListenerRegistered = true
    }

    private fun unregisterDisplayListener() {
        if (!displayListenerRegistered) return
        val dm = getSystemService(Context.DISPLAY_SERVICE) as? DisplayManager
        dm?.unregisterDisplayListener(displayListener)
        displayListenerRegistered = false
    }

    @Suppress("DEPRECATION")
    private fun configureEdgeToEdge() {
        if (Build.VERSION.SDK_INT >= 30) {
            window.setDecorFitsSystemWindows(false)
        } else {
            window.decorView.systemUiVisibility = (
                View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                    or View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                    or View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                )
        }
        window.statusBarColor = Color.TRANSPARENT
        window.navigationBarColor = Color.TRANSPARENT
    }

    private fun dp(value: Int): Int {
        return TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            value.toFloat(),
            resources.displayMetrics,
        ).toInt()
    }

    private fun buildContentView(): View {
        val root = FrameLayout(this).apply {
            setBackgroundColor(Color.BLACK)
            layoutParams = ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            )
        }

        textureView = TextureView(this).apply {
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            )
        }
        root.addView(textureView)

        val viewfinder = ViewfinderOverlayView(this).apply {
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            )
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        }
        root.addView(viewfinder)

        val basePadH = dp(12)
        val basePadV = dp(8)
        topBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(0x99000000.toInt())
            setPadding(basePadH, basePadV, basePadH, basePadV)
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.TOP,
            )
        }

        val titleView = TextView(this).apply {
            text = getString(R.string.qr_scan_title)
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 16f)
            setSingleLine(true)
            ellipsize = TextUtils.TruncateAt.END
            if (Build.VERSION.SDK_INT >= 28) {
                isAccessibilityHeading = true
            }
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply {
                marginEnd = dp(8)
            }
        }
        topBar.addView(titleView)

        val buttonSize = dp(48)
        torchButton = ImageButton(this).apply {
            layoutParams = LinearLayout.LayoutParams(buttonSize, buttonSize).apply {
                marginEnd = dp(8)
            }
            setBackgroundColor(0x33FFFFFF)
            setImageDrawable(TorchIconDrawable(dp(22), active = false))
            scaleType = android.widget.ImageView.ScaleType.CENTER
            contentDescription = getString(R.string.qr_scan_torch_on)
            visibility = View.GONE
            setOnClickListener { toggleTorch() }
        }
        topBar.addView(torchButton)

        closeButton = ImageButton(this).apply {
            layoutParams = LinearLayout.LayoutParams(buttonSize, buttonSize)
            setBackgroundColor(0x33FFFFFF)
            setImageDrawable(CloseIconDrawable(dp(20)))
            scaleType = android.widget.ImageView.ScaleType.CENTER
            contentDescription = getString(R.string.qr_scan_close)
            setOnClickListener { cancelAndFinish() }
        }
        topBar.addView(closeButton)

        root.addView(topBar)

        root.setOnApplyWindowInsetsListener { _, insets ->
            val topInset: Int
            val leftInset: Int
            val rightInset: Int
            if (Build.VERSION.SDK_INT >= 30) {
                val bars = insets.getInsets(
                    WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout(),
                )
                topInset = bars.top
                leftInset = bars.left
                rightInset = bars.right
            } else {
                @Suppress("DEPRECATION")
                topInset = insets.systemWindowInsetTop
                @Suppress("DEPRECATION")
                leftInset = insets.systemWindowInsetLeft
                @Suppress("DEPRECATION")
                rightInset = insets.systemWindowInsetRight
            }
            topBar.setPadding(
                basePadH + leftInset,
                basePadV + topInset,
                basePadH + rightInset,
                basePadV,
            )
            insets
        }
        return root
    }

    private fun startBackgroundThread() {
        if (backgroundThread != null) return
        val thread = HandlerThread("codenomad-qr-camera").apply { start() }
        backgroundThread = thread
        backgroundHandler = Handler(thread.looper)
    }

    private fun stopBackgroundThread() {
        val thread = backgroundThread ?: return
        backgroundThread = null
        backgroundHandler = null
        thread.quitSafely()
        try {
            thread.join(1000)
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
        }
    }

    private fun selectCamera(manager: CameraManager, viewWidth: Int, viewHeight: Int): Boolean {
        val ids = try {
            manager.cameraIdList
        } catch (_: CameraAccessException) {
            return false
        }
        var chosenId: String? = null
        var chosenChars: CameraCharacteristics? = null
        for (id in ids) {
            val chars = try {
                manager.getCameraCharacteristics(id)
            } catch (_: CameraAccessException) {
                continue
            }
            val map = chars.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP) ?: continue
            val yuvSizes = map.getOutputSizes(ImageFormat.YUV_420_888)
            val previewSizes = map.getOutputSizes(SurfaceTexture::class.java)
            if (yuvSizes.isNullOrEmpty() || previewSizes.isNullOrEmpty()) continue

            val facing = chars.get(CameraCharacteristics.LENS_FACING)
            if (facing == CameraCharacteristics.LENS_FACING_BACK) {
                chosenId = id
                chosenChars = chars
                break
            }
            if (chosenId == null) {
                chosenId = id
                chosenChars = chars
            }
        }
        val id = chosenId ?: return false
        val chars = chosenChars ?: return false
        val map = chars.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP) ?: return false

        cameraId = id
        sensorOrientation = chars.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 90
        hasFlash = chars.get(CameraCharacteristics.FLASH_INFO_AVAILABLE) == true
        val afModes = chars.get(CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES) ?: IntArray(0)
        supportsContinuousAf = afModes.contains(CameraMetadata.CONTROL_AF_MODE_CONTINUOUS_PICTURE)

        val previewChoices = map.getOutputSizes(SurfaceTexture::class.java) ?: return false
        val analysisChoices = map.getOutputSizes(ImageFormat.YUV_420_888) ?: return false
        previewSize = chooseOptimalSize(
            previewChoices,
            maxOf(viewWidth, viewHeight).coerceIn(720, 1920),
            minOf(viewWidth, viewHeight).coerceIn(480, 1080),
        )
        analysisSize = chooseOptimalSize(analysisChoices, 1280, 720)
        return true
    }

    private fun chooseOptimalSize(choices: Array<Size>, targetLong: Int, targetShort: Int): Size {
        val targetAspect = targetLong.toDouble() / targetShort.toDouble()
        val bounded = choices.filter {
            maxOf(it.width, it.height) <= targetLong && minOf(it.width, it.height) <= targetShort
        }.ifEmpty { choices.toList() }
        return bounded.minByOrNull { size ->
            val longSide = maxOf(size.width, size.height)
            val shortSide = minOf(size.width, size.height)
            val aspectDiff = abs(longSide.toDouble() / shortSide.toDouble() - targetAspect)
            val areaDiff = abs(longSide * shortSide - targetLong * targetShort).toDouble() /
                (targetLong * targetShort).toDouble()
            aspectDiff * 4.0 + areaDiff
        } ?: choices[0]
    }

    private fun openCamera(viewWidth: Int, viewHeight: Int) {
        if (isClosing || delivered.get()) return
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            failAndFinish(CodeNomadActivity.ERROR_CAMERA_PERMISSION_DENIED)
            return
        }
        val manager = getSystemService(Context.CAMERA_SERVICE) as? CameraManager
        if (manager == null || !selectCamera(manager, viewWidth, viewHeight)) {
            failAndFinish(CodeNomadActivity.ERROR_CAMERA_UNAVAILABLE)
            return
        }
        val id = cameraId ?: run {
            failAndFinish(CodeNomadActivity.ERROR_CAMERA_UNAVAILABLE)
            return
        }
        runOnUiThread {
            torchButton.visibility = if (hasFlash) View.VISIBLE else View.GONE
            updateTorchButtonVisual()
        }
        configureTransform(viewWidth, viewHeight)

        imageReader?.close()
        imageReader = ImageReader.newInstance(
            analysisSize.width,
            analysisSize.height,
            ImageFormat.YUV_420_888,
            2,
        ).apply {
            setOnImageAvailableListener(imageAvailableListener, backgroundHandler)
        }

        val acquired = try {
            cameraOpenCloseLock.tryAcquire(2500, TimeUnit.MILLISECONDS)
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
            false
        }
        if (!acquired) {
            failAndFinish(CodeNomadActivity.ERROR_CAMERA_UNAVAILABLE)
            return
        }
        cameraOpenPending.set(true)
        try {
            manager.openCamera(id, cameraStateCallback, backgroundHandler)
        } catch (_: SecurityException) {
            releaseCameraOpenPermit()
            failAndFinish(CodeNomadActivity.ERROR_CAMERA_PERMISSION_DENIED)
        } catch (_: CameraAccessException) {
            releaseCameraOpenPermit()
            failAndFinish(CodeNomadActivity.ERROR_CAMERA_UNAVAILABLE)
        } catch (_: IllegalArgumentException) {
            releaseCameraOpenPermit()
            failAndFinish(CodeNomadActivity.ERROR_CAMERA_UNAVAILABLE)
        } catch (_: RuntimeException) {
            releaseCameraOpenPermit()
            failAndFinish(CodeNomadActivity.ERROR_CAMERA_UNAVAILABLE)
        }
    }

    private fun createCameraPreviewSession() {
        val device = cameraDevice ?: return
        val readerSurface = imageReader?.surface ?: return
        val texture = textureView.surfaceTexture ?: return
        val handler = backgroundHandler ?: return

        try {
            texture.setDefaultBufferSize(previewSize.width, previewSize.height)
            previewSurface?.release()
            val surface = Surface(texture)
            previewSurface = surface

            val builder = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                addTarget(surface)
                addTarget(readerSurface)
                set(
                    CaptureRequest.CONTROL_AF_MODE,
                    if (supportsContinuousAf) {
                        CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE
                    } else {
                        CaptureRequest.CONTROL_AF_MODE_AUTO
                    },
                )
                set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON)
                set(
                    CaptureRequest.FLASH_MODE,
                    if (hasFlash && torchEnabled) {
                        CaptureRequest.FLASH_MODE_TORCH
                    } else {
                        CaptureRequest.FLASH_MODE_OFF
                    },
                )
            }
            previewRequestBuilder = builder

            val sessionCallback = object : CameraCaptureSession.StateCallback() {
                override fun onConfigured(session: CameraCaptureSession) {
                    if (cameraDevice == null || isClosing || delivered.get()) {
                        session.close()
                        return
                    }
                    captureSession = session
                    try {
                        session.setRepeatingRequest(builder.build(), null, handler)
                    } catch (_: CameraAccessException) {
                        failAndFinish(CodeNomadActivity.ERROR_CAMERA_UNAVAILABLE)
                    } catch (_: IllegalStateException) {
                        // Session closed concurrently during teardown.
                    }
                }

                override fun onConfigureFailed(session: CameraCaptureSession) {
                    if (!isClosing && !delivered.get()) {
                        failAndFinish(CodeNomadActivity.ERROR_CAMERA_UNAVAILABLE)
                    }
                }
            }

            if (Build.VERSION.SDK_INT >= 28) {
                val outputs = listOf(OutputConfiguration(surface), OutputConfiguration(readerSurface))
                val config = SessionConfiguration(
                    SessionConfiguration.SESSION_REGULAR,
                    outputs,
                    { runnable -> handler.post(runnable) },
                    sessionCallback,
                )
                device.createCaptureSession(config)
            } else {
                @Suppress("DEPRECATION")
                device.createCaptureSession(listOf(surface, readerSurface), sessionCallback, handler)
            }
        } catch (_: CameraAccessException) {
            failAndFinish(CodeNomadActivity.ERROR_CAMERA_UNAVAILABLE)
        } catch (_: IllegalStateException) {
            if (!isClosing && !delivered.get()) {
                failAndFinish(CodeNomadActivity.ERROR_CAMERA_UNAVAILABLE)
            }
        }
    }

    private fun toggleTorch() {
        if (!hasFlash || isClosing || delivered.get()) return
        val session = captureSession ?: return
        val builder = previewRequestBuilder ?: return
        val handler = backgroundHandler ?: return
        torchEnabled = !torchEnabled
        updateTorchButtonVisual()
        try {
            builder.set(
                CaptureRequest.FLASH_MODE,
                if (torchEnabled) CaptureRequest.FLASH_MODE_TORCH else CaptureRequest.FLASH_MODE_OFF,
            )
            session.setRepeatingRequest(builder.build(), null, handler)
        } catch (_: CameraAccessException) {
            torchEnabled = false
            updateTorchButtonVisual()
        } catch (_: IllegalStateException) {
            torchEnabled = false
            updateTorchButtonVisual()
        }
    }

    private fun updateTorchButtonVisual() {
        torchButton.isSelected = torchEnabled
        torchButton.setBackgroundColor(if (torchEnabled) 0xCCFFFFFF.toInt() else 0x33FFFFFF)
        torchButton.setImageDrawable(TorchIconDrawable(dp(22), active = torchEnabled))
        torchButton.contentDescription = getString(
            if (torchEnabled) R.string.qr_scan_torch_off else R.string.qr_scan_torch_on,
        )
    }

    private fun teardownCamera() {
        isClosing = true
        unregisterDisplayListener()
        // Detach frame callbacks before closing the camera and draining the background decoder.
        imageReader?.setOnImageAvailableListener(null, null)
        val acquired = try {
            cameraOpenCloseLock.tryAcquire(2500, TimeUnit.MILLISECONDS)
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
            false
        }
        try {
            torchEnabled = false
            captureSession?.close()
            captureSession = null
            cameraDevice?.close()
            cameraDevice = null
            previewRequestBuilder = null
        } finally {
            if (acquired) {
                cameraOpenCloseLock.release()
            }
        }
        // Join the background HandlerThread before closing ImageReader so no in-flight decodeImage
        // reads a closed Image or ByteBuffer.
        stopBackgroundThread()
        imageReader?.close()
        imageReader = null
        previewSurface?.release()
        previewSurface = null
        yBuffer.fill(0)
    }

    @Suppress("DEPRECATION")
    private fun currentDisplay(): Display? {
        return if (Build.VERSION.SDK_INT >= 30) {
            display
        } else {
            windowManager.defaultDisplay
        }
    }

    private fun currentDisplayId(): Int = currentDisplay()?.displayId ?: Display.DEFAULT_DISPLAY

    private fun currentDisplayRotation(): Int = currentDisplay()?.rotation ?: Surface.ROTATION_0

    private fun configureTransform(viewWidth: Int, viewHeight: Int) {
        if (viewWidth <= 0 || viewHeight <= 0) return
        val matrix = Matrix()
        val viewRect = RectF(0f, 0f, viewWidth.toFloat(), viewHeight.toFloat())
        val centerX = viewRect.centerX()
        val centerY = viewRect.centerY()
        val rotation = currentDisplayRotation()
        lastAppliedRotation = rotation
        val swapped = sensorOrientation == 90 || sensorOrientation == 270
        val naturalW = if (swapped) previewSize.height.toFloat() else previewSize.width.toFloat()
        val naturalH = if (swapped) previewSize.width.toFloat() else previewSize.height.toFloat()

        if (rotation == Surface.ROTATION_90 || rotation == Surface.ROTATION_270) {
            val bufferRect = RectF(0f, 0f, naturalW, naturalH)
            bufferRect.offset(centerX - bufferRect.centerX(), centerY - bufferRect.centerY())
            matrix.setRectToRect(viewRect, bufferRect, Matrix.ScaleToFit.FILL)
            val scale = maxOf(viewHeight.toFloat() / naturalW, viewWidth.toFloat() / naturalH)
            matrix.postScale(scale, scale, centerX, centerY)
            matrix.postRotate(90f * (rotation - 2), centerX, centerY)
        } else {
            val scaleX = naturalW / viewWidth.toFloat()
            val scaleY = naturalH / viewHeight.toFloat()
            val scale = maxOf(1f / scaleX, 1f / scaleY)
            matrix.setScale(scaleX * scale, scaleY * scale, centerX, centerY)
            if (rotation == Surface.ROTATION_180) {
                matrix.postRotate(180f, centerX, centerY)
            }
        }
        runOnUiThread {
            textureView.setTransform(matrix)
        }
    }

    private fun decodeImage(image: Image) {
        if (delivered.get() || isClosing) return
        val now = SystemClock.elapsedRealtime()
        if (now - lastDecodeElapsedMs < DECODE_INTERVAL_MS) return
        lastDecodeElapsedMs = now

        val width = image.width
        val height = image.height
        val plane = image.planes.firstOrNull() ?: return
        val needed = width * height
        if (needed <= 0) return
        if (yBuffer.size != needed) {
            yBuffer = ByteArray(needed)
        }

        val buffer = plane.buffer
        buffer.rewind()
        val rowStride = plane.rowStride
        val pixelStride = plane.pixelStride
        if (pixelStride == 1 && rowStride == width) {
            if (buffer.remaining() < needed) return
            buffer.get(yBuffer, 0, needed)
        } else if (pixelStride == 1) {
            val limit = buffer.limit()
            for (row in 0 until height) {
                val srcPos = row * rowStride
                if (srcPos + width > limit) return
                buffer.position(srcPos)
                buffer.get(yBuffer, row * width, width)
            }
        } else {
            val limit = buffer.limit()
            for (row in 0 until height) {
                val srcRow = row * rowStride
                val dstRow = row * width
                for (col in 0 until width) {
                    val idx = srcRow + col * pixelStride
                    if (idx >= limit) return
                    yBuffer[dstRow + col] = buffer.get(idx)
                }
            }
        }

        val source = PlanarYUVLuminanceSource(yBuffer, width, height, 0, 0, width, height, false)
        val attempt = decodeAttemptCount++
        val decodedText = tryDecode(BinaryBitmap(HybridBinarizer(source)))
            ?: if (attempt % 2 == 1) {
                tryDecode(BinaryBitmap(GlobalHistogramBinarizer(source)))
            } else {
                null
            }
            ?: if (attempt % 3 == 2) {
                tryDecode(BinaryBitmap(HybridBinarizer(source.invert())))
            } else {
                null
            }

        if (decodedText.isNullOrEmpty()) return
        if (!delivered.compareAndSet(false, true)) return

        val rawBytes = decodedText.toByteArray(Charsets.UTF_8)
        val bounded = if (rawBytes.size > MAX_QR_PAYLOAD_BYTES) {
            rawBytes.copyOf(MAX_QR_PAYLOAD_BYTES + 1)
        } else {
            rawBytes
        }
        val uri = QrResultProvider.put(applicationContext, bounded)
        rawBytes.fill(0)
        bounded.fill(0)
        yBuffer.fill(0)

        runOnUiThread {
            setResult(Activity.RESULT_OK, Intent().setData(uri))
            finish()
        }
    }

    private fun tryDecode(bitmap: BinaryBitmap): String? {
        return try {
            qrReader.decode(bitmap, decodeHints).text
        } catch (_: NotFoundException) {
            null
        } catch (_: ReaderException) {
            null
        } finally {
            qrReader.reset()
        }
    }

    private fun cancelAndFinish() {
        if (!delivered.compareAndSet(false, true)) return
        setResult(Activity.RESULT_CANCELED)
        finish()
    }

    private fun failAndFinish(errorCode: String) {
        if (!delivered.compareAndSet(false, true)) return
        runOnUiThread {
            val data = Intent().putExtra(EXTRA_ERROR, errorCode)
            setResult(RESULT_ERROR, data)
            finish()
        }
    }

    /** Square corner-bracket viewfinder matching CodeNomad's square chrome. */
    private class ViewfinderOverlayView(context: Context) : View(context) {
        private val scrimPaint = Paint().apply {
            color = 0x77000000
            style = Paint.Style.FILL
        }
        private val borderPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = 0x55FFFFFF
            style = Paint.Style.STROKE
            strokeWidth = resources.displayMetrics.density * 1f
        }
        private val cornerPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.WHITE
            style = Paint.Style.STROKE
            strokeWidth = resources.displayMetrics.density * 3f
            strokeCap = Paint.Cap.SQUARE
        }
        private val frameRect = RectF()

        override fun onDraw(canvas: Canvas) {
            val w = width.toFloat()
            val h = height.toFloat()
            val side = (minOf(w, h) * 0.66f).coerceIn(180f, 760f)
            val left = (w - side) * 0.5f
            val top = (h - side) * 0.5f
            val right = left + side
            val bottom = top + side
            frameRect.set(left, top, right, bottom)

            canvas.drawRect(0f, 0f, w, top, scrimPaint)
            canvas.drawRect(0f, bottom, w, h, scrimPaint)
            canvas.drawRect(0f, top, left, bottom, scrimPaint)
            canvas.drawRect(right, top, w, bottom, scrimPaint)
            canvas.drawRect(frameRect, borderPaint)

            val corner = side * 0.12f
            canvas.drawLine(left, top, left + corner, top, cornerPaint)
            canvas.drawLine(left, top, left, top + corner, cornerPaint)
            canvas.drawLine(right - corner, top, right, top, cornerPaint)
            canvas.drawLine(right, top, right, top + corner, cornerPaint)
            canvas.drawLine(left, bottom, left + corner, bottom, cornerPaint)
            canvas.drawLine(left, bottom - corner, left, bottom, cornerPaint)
            canvas.drawLine(right - corner, bottom, right, bottom, cornerPaint)
            canvas.drawLine(right, bottom - corner, right, bottom, cornerPaint)
        }
    }

    private class CloseIconDrawable(private val sizePx: Int) : Drawable() {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.WHITE
            style = Paint.Style.STROKE
            strokeWidth = (sizePx * 0.11f).coerceAtLeast(2f)
            strokeCap = Paint.Cap.SQUARE
        }

        override fun getIntrinsicWidth(): Int = sizePx
        override fun getIntrinsicHeight(): Int = sizePx

        override fun draw(canvas: Canvas) {
            val b = bounds
            val pad = minOf(b.width(), b.height()) * 0.18f
            canvas.drawLine(b.left + pad, b.top + pad, b.right - pad, b.bottom - pad, paint)
            canvas.drawLine(b.right - pad, b.top + pad, b.left + pad, b.bottom - pad, paint)
        }

        override fun setAlpha(alpha: Int) { paint.alpha = alpha }
        override fun setColorFilter(colorFilter: ColorFilter?) { paint.colorFilter = colorFilter }
        @Deprecated("Deprecated in Android API 29")
        override fun getOpacity(): Int = PixelFormat.TRANSLUCENT
    }

    private class TorchIconDrawable(
        private val sizePx: Int,
        active: Boolean,
    ) : Drawable() {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = if (active) Color.BLACK else Color.WHITE
            style = Paint.Style.STROKE
            strokeWidth = (sizePx * 0.09f).coerceAtLeast(2f)
            strokeCap = Paint.Cap.ROUND
            strokeJoin = Paint.Join.ROUND
        }
        private val path = Path()

        override fun getIntrinsicWidth(): Int = sizePx
        override fun getIntrinsicHeight(): Int = sizePx

        override fun draw(canvas: Canvas) {
            val b = bounds
            val w = b.width().toFloat()
            val h = b.height().toFloat()
            val l = b.left.toFloat()
            val t = b.top.toFloat()
            path.reset()
            path.moveTo(l + w * 0.56f, t + h * 0.10f)
            path.lineTo(l + w * 0.24f, t + h * 0.54f)
            path.lineTo(l + w * 0.50f, t + h * 0.54f)
            path.lineTo(l + w * 0.44f, t + h * 0.90f)
            path.lineTo(l + w * 0.76f, t + h * 0.46f)
            path.lineTo(l + w * 0.50f, t + h * 0.46f)
            path.close()
            canvas.drawPath(path, paint)
        }

        override fun setAlpha(alpha: Int) { paint.alpha = alpha }
        override fun setColorFilter(colorFilter: ColorFilter?) { paint.colorFilter = colorFilter }
        @Deprecated("Deprecated in Android API 29")
        override fun getOpacity(): Int = PixelFormat.TRANSLUCENT
    }

    companion object {
        const val RESULT_ERROR: Int = Activity.RESULT_FIRST_USER + 1
        const val EXTRA_ERROR: String = "ai.neuralnomads.codenomad.rune.QR_ERROR"
        private const val DECODE_INTERVAL_MS: Long = 120L
        private const val MAX_QR_PAYLOAD_BYTES: Int = 4096
    }
}
