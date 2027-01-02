package dev.blood.codenomad;

import android.Manifest;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.hardware.Camera;
import android.view.Gravity;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.widget.FrameLayout;
import android.widget.TextView;
import com.google.zxing.BinaryBitmap;
import com.google.zxing.PlanarYUVLuminanceSource;
import com.google.zxing.ReaderException;
import com.google.zxing.common.HybridBinarizer;
import com.google.zxing.qrcode.QRCodeReader;
import java.io.IOException;

/** Reads the pairing QR code and answers with its link. Back answers with nothing. */
@SuppressWarnings("deprecation")
public final class Scan extends android.app.Activity implements SurfaceHolder.Callback, Camera.PreviewCallback {
    private final QRCodeReader reader = new QRCodeReader();
    private SurfaceView preview;
    private Camera camera;
    private boolean surface;

    @Override protected void onCreate(android.os.Bundle state) {
        super.onCreate(state);
        FrameLayout root = new FrameLayout(this);
        root.setBackgroundColor(Color.BLACK);
        preview = new SurfaceView(this);
        preview.getHolder().addCallback(this);
        root.addView(preview, new FrameLayout.LayoutParams(-1, -1, Gravity.CENTER));
        TextView text = new TextView(this);
        text.setText(getResources().getIdentifier("scan", "string", getPackageName()));
        text.setTextColor(Color.WHITE);
        text.setTextSize(16);
        text.setGravity(Gravity.CENTER);
        int pad = Math.round(24 * getResources().getDisplayMetrics().density);
        text.setPadding(pad, pad, pad, 3 * pad);
        text.setShadowLayer(6, 0, 0, Color.BLACK);
        root.addView(text, new FrameLayout.LayoutParams(-1, -2, Gravity.BOTTOM));
        setContentView(root);
        if (!permitted()) requestPermissions(new String[] { Manifest.permission.CAMERA }, 0);
    }

    private boolean permitted() {
        return checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED;
    }

    @Override public void onRequestPermissionsResult(int request, String[] names, int[] results) {
        if (permitted()) open();
        else finish();
    }

    @Override public void surfaceCreated(SurfaceHolder holder) {
        surface = true;
        open();
    }

    @Override public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {}

    @Override public void surfaceDestroyed(SurfaceHolder holder) {
        surface = false;
        close();
    }

    @Override protected void onResume() {
        super.onResume();
        open();
    }

    @Override protected void onPause() {
        close();
        super.onPause();
    }

    private void open() {
        if (camera != null || !surface || !permitted()) return;
        try {
            camera = Camera.open();
            if (camera == null) {
                finish();
                return;
            }
            Camera.Parameters parameters = camera.getParameters();
            if (parameters.getSupportedFocusModes().contains(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE)) {
                parameters.setFocusMode(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE);
                camera.setParameters(parameters);
            }
            Camera.CameraInfo info = new Camera.CameraInfo();
            Camera.getCameraInfo(0, info);
            camera.setDisplayOrientation(info.orientation);
            camera.setPreviewDisplay(preview.getHolder());
            // The picture keeps its proportions, upright.
            Camera.Size size = parameters.getPreviewSize();
            int width = getResources().getDisplayMetrics().widthPixels;
            preview.setLayoutParams(new FrameLayout.LayoutParams(width, width * size.width / size.height, Gravity.CENTER));
            camera.startPreview();
            camera.setOneShotPreviewCallback(this);
        } catch (IOException | RuntimeException unavailable) {
            close();
            finish();
        }
    }

    @Override public void onPreviewFrame(byte[] data, Camera from) {
        if (camera != from) return;
        Camera.Size size = from.getParameters().getPreviewSize();
        try {
            String text = reader.decode(new BinaryBitmap(new HybridBinarizer(new PlanarYUVLuminanceSource(
                    data, size.width, size.height, 0, 0, size.width, size.height, false)))).getText();
            if (text.startsWith("https://")) {
                setResult(RESULT_OK, new Intent().putExtra("link", text));
                finish();
                return;
            }
        } catch (ReaderException nothing) {
            // No code in this frame.
        } finally {
            reader.reset();
        }
        from.setOneShotPreviewCallback(this);
    }

    private void close() {
        if (camera == null) return;
        camera.setOneShotPreviewCallback(null);
        camera.stopPreview();
        camera.release();
        camera = null;
    }
}
