package ai.neuralnomads.codenomad.rune

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import java.io.FileNotFoundException
import java.io.IOException
import java.security.MessageDigest
import java.security.SecureRandom

/**
 * Unexported in-memory [ContentProvider] transferring a single scanned QR payload to Rust
 * through Rune's `FileHandle` pipe without writing secrets to disk, Intent extras, URIs, or logs.
 */
class QrResultProvider : ContentProvider() {

    override fun onCreate(): Boolean = true

    override fun getType(uri: Uri): String? {
        return synchronized(lock) {
            if (peekMatchingLocked(uri) != null) MIME_TEXT else null
        }
    }

    override fun query(
        uri: Uri,
        projection: Array<out String>?,
        selection: String?,
        selectionArgs: Array<out String>?,
        sortOrder: String?,
    ): Cursor? {
        val size = synchronized(lock) {
            peekMatchingLocked(uri)?.bytes?.size ?: return null
        }
        val cols = if (projection != null && projection.isNotEmpty()) {
            projection
        } else {
            DEFAULT_PROJECTION
        }
        val cursor = MatrixCursor(cols, 1)
        val row = arrayOfNulls<Any>(cols.size)
        for (i in cols.indices) {
            row[i] = when (cols[i]) {
                OpenableColumns.DISPLAY_NAME -> DISPLAY_NAME
                OpenableColumns.SIZE -> size.toLong()
                else -> null
            }
        }
        cursor.addRow(row)
        return cursor
    }

    @Throws(FileNotFoundException::class)
    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        if (mode != "r") {
            throw SecurityException("QrResultProvider is read-only")
        }
        val payload = synchronized(lock) {
            val match = peekMatchingLocked(uri)
                ?: throw FileNotFoundException("No pending QR scan result")
            current = null
            match.bytes
        }
        return openPipeHelper(uri, MIME_TEXT, null, payload) { output, _, _, _, data ->
            try {
                ParcelFileDescriptor.AutoCloseOutputStream(output).use { stream ->
                    if (data != null) {
                        stream.write(data)
                        stream.flush()
                    }
                }
            } catch (_: IOException) {
                // Ignore early reader close without logging payload.
            } finally {
                data?.fill(0)
            }
        }
    }

    override fun insert(uri: Uri, values: ContentValues?): Uri? {
        throw UnsupportedOperationException("QrResultProvider is read-only")
    }

    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?): Int {
        throw UnsupportedOperationException("QrResultProvider is read-only")
    }

    override fun update(
        uri: Uri,
        values: ContentValues?,
        selection: String?,
        selectionArgs: Array<out String>?,
    ): Int {
        throw UnsupportedOperationException("QrResultProvider is read-only")
    }

    private fun peekMatchingLocked(uri: Uri): PendingPayload? {
        val ctx = context ?: return null
        if (uri.authority != authority(ctx)) return null
        val segments = uri.pathSegments
        if (segments.size != 2 || segments[0] != PATH_SCAN) return null
        val stored = current ?: return null
        val expected = stored.token.toByteArray(Charsets.UTF_8)
        val actual = segments[1].toByteArray(Charsets.UTF_8)
        return if (MessageDigest.isEqual(expected, actual)) stored else null
    }

    private class PendingPayload(
        val token: String,
        val bytes: ByteArray,
    )

    companion object {
        private const val AUTHORITY_SUFFIX = ".qr.result"
        private const val PATH_SCAN = "scan"
        private const val DISPLAY_NAME = "qr"
        private const val MIME_TEXT = "text/plain"
        private val DEFAULT_PROJECTION = arrayOf(
            OpenableColumns.DISPLAY_NAME,
            OpenableColumns.SIZE,
        )

        private val random = SecureRandom()
        private val lock = Any()
        private var current: PendingPayload? = null

        fun authority(context: Context): String = context.packageName + AUTHORITY_SUFFIX

        /** Replaces any prior unconsumed payload and returns an opaque single-use content URI. */
        fun put(context: Context, payload: ByteArray): Uri {
            val tokenBytes = ByteArray(16)
            random.nextBytes(tokenBytes)
            val token = buildString(32) {
                for (b in tokenBytes) {
                    val v = b.toInt() and 0xff
                    append(HEX_DIGITS[v ushr 4])
                    append(HEX_DIGITS[v and 0x0f])
                }
            }
            val copy = payload.copyOf()
            synchronized(lock) {
                current?.bytes?.fill(0)
                current = PendingPayload(token, copy)
            }
            return Uri.Builder()
                .scheme("content")
                .authority(authority(context))
                .appendPath(PATH_SCAN)
                .appendPath(token)
                .build()
        }

        /** Zeros and drops any unconsumed payload held in memory. */
        fun clear() {
            synchronized(lock) {
                current?.bytes?.fill(0)
                current = null
            }
        }

        private const val HEX_DIGITS = "0123456789abcdef"
    }
}
