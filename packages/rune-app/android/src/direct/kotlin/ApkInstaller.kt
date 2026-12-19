package ai.neuralnomads.codenomad.rune

import android.app.Activity
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import java.io.File
import java.io.IOException
import java.lang.ref.WeakReference
import java.nio.file.FileVisitResult
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.SimpleFileVisitor
import java.nio.file.attribute.BasicFileAttributes
import java.security.DigestInputStream
import java.security.MessageDigest

/**
 * Replaces the running app with an update APK the native updater has downloaded and verified,
 * through [PackageInstaller]. From Android 12 an app updating itself usually installs without a
 * confirmation once the user has allowed it to install apps; the first time, Android's settings
 * page asks for that and the install goes on when the user comes back. Where the system aborts
 * that session before any confirmation (HyperOS), the verified APK goes to the system package
 * installer instead, through [ApkUpdateProvider], and the user confirms there.
 *
 * An attempt belongs to the process, not to the activity that started it: the activity in front
 * only opens Android's settings or confirmation page. Its state lives on the main thread.
 * Failures reach the native side with the attempt's ID; success ends the process.
 */
object ApkInstaller {

    private class Waiting(val path: String, val sha256: String, var asked: Boolean)

    private val main = Handler(Looper.getMainLooper())
    private var app: Context? = null
    private var activity: WeakReference<Activity>? = null
    private var resumed = false
    private var attached = false
    private var attempt = 0L
    private var session = -1
    private var waiting: Waiting? = null
    private var confirm: Intent? = null
    /** The verified APK of the committed attempt, kept for the system installer fallback. */
    private var staged: Waiting? = null
    private var confirmShown = false
    /** The system installer's page, to open once the activity is in front. */
    private var handoff: Intent? = null
    /** The attempt whose APK the system installer has; its result settles it. */
    private var handedOff = -1L

    fun onCreate(activity: Activity) {
        this.activity = WeakReference(activity)
        if (!attached) {
            attached = true
            app = activity.applicationContext
            val cache = activity.applicationContext.cacheDir
            // An attempt this process did not start is over (Android may end the app when the user
            // allows installs): its staged APK goes, and the update notice offers it again.
            clear(File(cache, STAGING))
            nativeAttach(cache.absolutePath)
        }
    }

    fun onResume(activity: Activity) {
        this.activity = WeakReference(activity)
        resumed = true
        proceed(activity)
    }

    /**
     * The system installer's answer for [REQUEST_CODE], from the activity that opened it:
     * `RESULT_OK` is an installed update, which ends this process; anything else ends the attempt.
     */
    fun onInstallResult(resultCode: Int) {
        if (handedOff != attempt) return
        handedOff = -1L
        if (resultCode == Activity.RESULT_OK) return
        fail(if (resultCode == Activity.RESULT_CANCELED) "Install cancelled" else "The update was not installed ($resultCode)")
    }

    fun onPause(activity: Activity) {
        if (this.activity?.get() === activity) resumed = false
    }

    fun onDestroy(activity: Activity) {
        if (this.activity?.get() === activity) {
            this.activity = null
            resumed = false
        }
    }

    /** Called by the native updater, on any thread, with the verified APK and its SHA-256. */
    @Suppress("unused")
    fun install(path: String, sha256: String, attempt: Long) {
        main.post {
            this.attempt = attempt
            session = -1
            confirm = null
            confirmShown = false
            handoff = null
            handedOff = -1L
            staged = null
            waiting = Waiting(path, sha256, asked = false)
            val current = activity?.get()
            if (resumed && current != null) proceed(current)
        }
    }

    /** Status of a committed session, from [ApkInstallReceiver] on the main thread. */
    fun onStatus(intent: Intent) {
        if (session < 0 || intent.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, -1) != session) return
        when (val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                confirm = if (Build.VERSION.SDK_INT >= 33) {
                    intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra(Intent.EXTRA_INTENT)
                }
                if (confirm == null) {
                    fail("Android asked for a confirmation it did not provide")
                    return
                }
                val current = activity?.get()
                if (resumed && current != null) proceed(current)
            }
            PackageInstaller.STATUS_SUCCESS -> {
                session = -1
                confirm = null
            }
            else -> {
                val message = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)
                // HyperOS refuses an app's own install session before any confirmation with this
                // exact abort; its package installer still takes the APK. Any other end, a user's
                // cancel on the confirmation page included, ends the attempt.
                if (status == PackageInstaller.STATUS_FAILURE_ABORTED && !confirmShown && message == HYPEROS_REFUSAL) {
                    session = -1
                    confirm = null
                    handOff()
                } else {
                    fail(message ?: "Install failed ($status)")
                }
            }
        }
    }

    /** Gives the staged APK, checked again, to the system package installer. */
    private fun handOff() {
        val pending = staged ?: return fail("The update APK is gone")
        val context = app ?: return fail("The update APK is gone")
        val ofAttempt = attempt
        Thread {
            val apk = File(pending.path)
            val same = runCatching { sha256(apk).equals(pending.sha256, ignoreCase = true) }.getOrDefault(false)
            main.post {
                if (attempt != ofAttempt) return@post
                if (!same) return@post fail("The update APK changed after verification")
                val uri = ApkUpdateProvider.publish(context, apk)
                @Suppress("DEPRECATION")
                val intent = Intent(Intent.ACTION_INSTALL_PACKAGE)
                    .setDataAndType(uri, MIME_APK)
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                    .putExtra(Intent.EXTRA_RETURN_RESULT, true)
                // Only a system app may receive the APK: no third-party handler gets the grant.
                val installer = context.packageManager
                    .queryIntentActivities(intent, PackageManager.MATCH_SYSTEM_ONLY or PackageManager.MATCH_DEFAULT_ONLY)
                    .firstOrNull {
                        it.activityInfo.exported && it.activityInfo.applicationInfo.flags and ApplicationInfo.FLAG_SYSTEM != 0
                    }
                    ?.activityInfo
                    ?: return@post fail("No system package installer")
                handoff = intent.setClassName(installer.packageName, installer.name)
                val current = activity?.get()
                if (resumed && current != null) proceed(current)
            }
        }.start()
    }

    /** Opens what the attempt waits for, now that [activity] is in front. */
    private fun proceed(activity: Activity) {
        confirm?.let { intent ->
            confirm = null
            confirmShown = true
            launch(activity, intent)
            return
        }
        handoff?.let { intent ->
            handoff = null
            handedOff = attempt
            try {
                @Suppress("DEPRECATION")
                activity.startActivityForResult(intent, REQUEST_CODE)
            } catch (e: RuntimeException) {
                handedOff = -1L
                fail(e.message ?: e.javaClass.simpleName)
            }
            return
        }
        val pending = waiting ?: return
        when {
            activity.packageManager.canRequestPackageInstalls() -> {
                waiting = null
                staged = pending
                commit(activity.applicationContext, pending)
            }
            !pending.asked -> {
                pending.asked = true
                launch(
                    activity,
                    Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${activity.packageName}")),
                )
            }
            else -> fail("Installing apps is not allowed for CodeNomad")
        }
    }

    private fun launch(activity: Activity, intent: Intent) {
        try {
            activity.startActivity(intent)
        } catch (e: RuntimeException) {
            fail(e.message ?: e.javaClass.simpleName)
        }
    }

    private fun commit(context: Context, pending: Waiting) {
        val ofAttempt = attempt
        Thread {
            val installer = context.packageManager.packageInstaller
            var id = -1
            var committed = false
            try {
                val apk = File(pending.path)
                val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
                params.setAppPackageName(context.packageName)
                params.setSize(apk.length())
                if (Build.VERSION.SDK_INT >= 31) {
                    params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
                }
                id = installer.createSession(params)
                installer.openSession(id).use { session ->
                    val digest = MessageDigest.getInstance("SHA-256")
                    DigestInputStream(apk.inputStream(), digest).use { input ->
                        session.openWrite("base.apk", 0, -1).use { output ->
                            input.copyTo(output)
                            session.fsync(output)
                        }
                    }
                    val written = digest.digest().joinToString("") { "%02x".format(it) }
                    if (!written.equals(pending.sha256, ignoreCase = true)) {
                        throw IOException("The update APK changed after verification")
                    }
                    // The APK stays staged until the attempt ends: the system installer fallback
                    // reads it, and the next start clears the staging folder.
                    val sessionId = id
                    main.post { if (attempt == ofAttempt) this.session = sessionId }
                    val status = Intent(context, ApkInstallReceiver::class.java)
                    // The installer adds its status extras, so the explicit intent stays mutable.
                    val flags = PendingIntent.FLAG_UPDATE_CURRENT or
                        (if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0)
                    session.commit(PendingIntent.getBroadcast(context, id, status, flags).intentSender)
                    committed = true
                }
            } catch (e: Exception) {
                if (id >= 0 && !committed) runCatching { installer.abandonSession(id) }
                val message = e.message ?: e.javaClass.simpleName
                main.post { if (attempt == ofAttempt) fail(message) }
            }
        }.start()
    }

    /** Deletes [dir] and what it holds without following links, as the native updater stages. */
    private fun clear(dir: File) {
        runCatching {
            Files.walkFileTree(
                dir.toPath(),
                object : SimpleFileVisitor<Path>() {
                    override fun visitFile(file: Path, attrs: BasicFileAttributes): FileVisitResult {
                        Files.deleteIfExists(file)
                        return FileVisitResult.CONTINUE
                    }

                    override fun postVisitDirectory(entry: Path, error: IOException?): FileVisitResult {
                        Files.deleteIfExists(entry)
                        return FileVisitResult.CONTINUE
                    }
                },
            )
        }
    }

    private fun fail(message: String) {
        // A committed session may still wait for the user: it goes with the attempt.
        if (session >= 0) {
            val committed = session
            runCatching { app?.packageManager?.packageInstaller?.abandonSession(committed) }
        }
        session = -1
        waiting = null
        confirm = null
        confirmShown = false
        handoff = null
        handedOff = -1L
        ApkUpdateProvider.withdraw()
        staged?.let { runCatching { File(it.path).delete() } }
        staged = null
        if (attached) nativeOnFailed(attempt, message)
    }

    private fun sha256(file: File): String {
        val digest = MessageDigest.getInstance("SHA-256")
        file.inputStream().use { input ->
            val buffer = ByteArray(64 * 1024)
            while (true) {
                val read = input.read(buffer)
                if (read < 0) break
                digest.update(buffer, 0, read)
            }
        }
        return digest.digest().joinToString("") { "%02x".format(it) }
    }

    /** The cache folder the native updater stages updates in. */
    private const val STAGING = "codenomad-rune-updates"

    /** [DistributionActivity.onActivityResult] request code of the system installer's page. */
    const val REQUEST_CODE = 0x4350
    private const val MIME_APK = "application/vnd.android.package-archive"
    private const val HYPEROS_REFUSAL = "INSTALL_FAILED_ABORTED: Permission denied"

    private external fun nativeAttach(cacheDir: String)
    private external fun nativeOnFailed(attempt: Long, message: String)
}

/** Receives [PackageInstaller] session status; not exported, so only the system reaches it. */
class ApkInstallReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        ApkInstaller.onStatus(intent)
    }
}
