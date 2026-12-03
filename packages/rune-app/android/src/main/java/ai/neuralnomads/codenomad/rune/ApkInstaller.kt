package ai.neuralnomads.codenomad.rune

import android.app.Activity
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageInstaller
import android.net.Uri
import android.os.Build
import android.provider.Settings
import java.io.File

/**
 * Replaces the running app with an update APK the native updater has downloaded and verified,
 * through [PackageInstaller]. An app updating itself installs without a confirmation once the
 * user has allowed it to install apps; the first time, Android's settings page asks for that and
 * the install goes on when the user comes back. Failures reach the native side by message.
 */
class ApkInstaller(private val activity: Activity) {

    @Volatile
    private var attached = false
    private var waiting: String? = null

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
            if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
                val confirm = if (Build.VERSION.SDK_INT >= 33) {
                    intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra(Intent.EXTRA_INTENT)
                }
                if (confirm != null) {
                    activity.startActivity(confirm)
                    return
                }
            }
            if (status != PackageInstaller.STATUS_SUCCESS) {
                report(intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE) ?: "Install failed ($status)")
            }
        }
    }

    fun attachNative() {
        if (attached) return
        val filter = IntentFilter(ACTION)
        if (Build.VERSION.SDK_INT >= 33) {
            activity.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            activity.registerReceiver(receiver, filter)
        }
        attached = true
        nativeAttach(activity.cacheDir.absolutePath)
    }

    fun detach() {
        if (!attached) return
        attached = false
        nativeDetach()
        activity.unregisterReceiver(receiver)
    }

    /** Goes on with an install that waited for the user to allow installing apps. */
    fun onResume() {
        val path = waiting ?: return
        waiting = null
        if (activity.packageManager.canRequestPackageInstalls()) {
            commit(path)
        } else {
            report("Installing apps is not allowed for CodeNomad")
        }
    }

    /** Called by the native updater, on any thread, with the verified APK's path. */
    @Suppress("unused")
    fun install(path: String) {
        activity.runOnUiThread {
            if (activity.packageManager.canRequestPackageInstalls()) {
                commit(path)
            } else {
                waiting = path
                activity.startActivity(
                    Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${activity.packageName}")),
                )
            }
        }
    }

    private fun commit(path: String) {
        Thread {
            try {
                val apk = File(path)
                val installer = activity.packageManager.packageInstaller
                val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
                params.setAppPackageName(activity.packageName)
                params.setSize(apk.length())
                if (Build.VERSION.SDK_INT >= 31) {
                    params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
                }
                val id = installer.createSession(params)
                installer.openSession(id).use { session ->
                    apk.inputStream().use { input ->
                        session.openWrite("base.apk", 0, apk.length()).use { output ->
                            input.copyTo(output)
                            session.fsync(output)
                        }
                    }
                    val status = Intent(ACTION).setPackage(activity.packageName)
                    // The installer adds its status extras, so the intent stays mutable.
                    val flags = PendingIntent.FLAG_UPDATE_CURRENT or
                        (if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0)
                    session.commit(PendingIntent.getBroadcast(activity, id, status, flags).intentSender)
                }
            } catch (e: Exception) {
                report(e.message ?: e.javaClass.simpleName)
            }
        }.start()
    }

    private fun report(message: String) {
        if (attached) nativeOnFailed(message)
    }

    private external fun nativeAttach(cacheDir: String)
    private external fun nativeDetach()
    private external fun nativeOnFailed(message: String)

    private companion object {
        const val ACTION = "ai.neuralnomads.codenomad.rune.APK_INSTALL_STATUS"
    }
}
