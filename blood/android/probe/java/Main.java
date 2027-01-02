package dev.blood.codenomad;

import android.content.Intent;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;

/** The probe's activity: the pairing QR code while there is no server, then the application. */
public final class Main extends android.app.Activity {
    private org.bloodlang.ui.BloodView view;

    @Override protected void onCreate(android.os.Bundle state) {
        super.onCreate(state);
        if (state == null && !new File(getFilesDir(), "state/paired-device.json").exists()
                && !new File(getFilesDir(), "address").exists()) {
            startActivityForResult(new Intent(this, Scan.class), 1);
        } else {
            show();
        }
    }

    // The application reads `files/address` once, on its first turn.
    @Override protected void onActivityResult(int request, int result, Intent data) {
        String link = data == null ? null : data.getStringExtra("link");
        if (link != null) {
            try (FileOutputStream out = new FileOutputStream(new File(getFilesDir(), "address"))) {
                out.write(link.getBytes(StandardCharsets.UTF_8));
            } catch (IOException e) {
                throw new IllegalStateException(e);
            }
        }
        show();
    }

    private void show() {
        if (view != null) return;
        System.loadLibrary("app");
        view = new org.bloodlang.ui.BloodView(this);
        view.setId(1);
        setContentView(view);
        view.requestFocus();
    }

    @Override protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        if (view != null) view.openNotification(intent);
    }
}
