package ai.neuralnomads.codenomad.rune

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import java.io.File
import java.io.FileNotFoundException
import java.security.MessageDigest
import java.security.SecureRandom

/**
 * Unexported read-only [ContentProvider] serving the one verified update APK to the system package
 * installer, for systems that refuse an app installing itself through [android.content.pm.PackageInstaller]
 * (HyperOS). The installer reads it through a URI permission granted with the install intent; the
 * URI names a random token, so no other file of the app can be reached.
 */
class ApkUpdateProvider : ContentProvider() {

    override fun onCreate(): Boolean = true

    override fun getType(uri: Uri): String? = matching(uri)?.let { MIME_APK }

    override fun query(
        uri: Uri,
        projection: Array<out String>?,
        selection: String?,
        selectionArgs: Array<out String>?,
        sortOrder: String?,
    ): Cursor? {
        val apk = matching(uri) ?: return null
        val cols = if (projection.isNullOrEmpty()) DEFAULT_PROJECTION else projection
        val cursor = MatrixCursor(cols, 1)
        cursor.addRow(
            Array<Any?>(cols.size) { i ->
                when (cols[i]) {
                    OpenableColumns.DISPLAY_NAME -> apk.name
                    OpenableColumns.SIZE -> apk.length()
                    else -> null
                }
            },
        )
        return cursor
    }

    @Throws(FileNotFoundException::class)
    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        if (mode != "r") throw SecurityException("ApkUpdateProvider is read-only")
        val apk = matching(uri) ?: throw FileNotFoundException("No update APK")
        return ParcelFileDescriptor.open(apk, ParcelFileDescriptor.MODE_READ_ONLY)
    }

    override fun insert(uri: Uri, values: ContentValues?): Uri? =
        throw UnsupportedOperationException("ApkUpdateProvider is read-only")

    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?): Int =
        throw UnsupportedOperationException("ApkUpdateProvider is read-only")

    override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<out String>?): Int =
        throw UnsupportedOperationException("ApkUpdateProvider is read-only")

    private fun matching(uri: Uri): File? {
        val ctx = context ?: return null
        if (uri.authority != authority(ctx)) return null
        val segments = uri.pathSegments
        if (segments.size != 2 || segments[0] != PATH) return null
        val (token, apk) = synchronized(lock) { current } ?: return null
        val same = MessageDigest.isEqual(token.toByteArray(Charsets.UTF_8), segments[1].toByteArray(Charsets.UTF_8))
        return if (same && apk.isFile) apk else null
    }

    companion object {
        private const val PATH = "update"
        private const val MIME_APK = "application/vnd.android.package-archive"
        private val DEFAULT_PROJECTION = arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
        private val lock = Any()
        private val random = SecureRandom()
        private var current: Pair<String, File>? = null

        private fun authority(context: Context) = "${context.packageName}.update.apk"

        /** Serves [apk] alone from now on, under a fresh URI that the install intent grants. */
        fun publish(context: Context, apk: File): Uri {
            val bytes = ByteArray(24).also(random::nextBytes)
            val token = bytes.joinToString("") { "%02x".format(it) }
            synchronized(lock) { current = token to apk }
            return Uri.Builder().scheme("content").authority(authority(context)).appendPath(PATH).appendPath(token).build()
        }

        fun withdraw() {
            synchronized(lock) { current = null }
        }
    }
}
