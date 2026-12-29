package ai.neuralnomads.codenomad.rune

import android.annotation.TargetApi
import android.content.Context
import android.content.Intent
import android.media.AudioFormat
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import java.io.FileInputStream
import java.io.IOException
import java.nio.ByteBuffer

/** What the native side (`platform/speech/android/recognition.rs`) calls on [VoiceAudio]. */
interface Transcription {
    fun recordedAvailable(): Int
    fun loadRecorded(pcm: ByteBuffer, size: Int): Int
    fun startRecorded(rate: Int, language: String): Int
    fun recordedState(): Int
    fun recordedText(): String
    fun closeRecorded(): Int
}

/**
 * Transcription of audio the app recorded itself (mono 16-bit PCM), by the phone's on-device
 * recognizer only, as for [VoiceRecognizer]. It reads the audio from a pipe (Android 13+), so the
 * app keeps the microphone. `SpeechRecognizer` lives on the main thread; the native side polls
 * from its own.
 */
object RecordedRecognizer : Transcription {

    private const val RUNNING = 0
    private const val DONE = 2
    private const val FAILED = 3

    /** The time a recognizer has on top of the recording's own length. */
    private const val GRACE_MS = 30_000L
    /** Feed recorded audio at 4x real-time so the on-device recognizer's queue does not overflow. */
    private const val PACING_SPEED = 4
    private const val PACE_STEP_MS = 20L
    /** Wait this long without recognizer callbacks after draining the pipe before sending EOF. */
    private const val IDLE_CLOSE_MS = 300L
    /** Up to 1.5 s of trailing quiet may go unread, covering Direct's 1.4 s end-of-utterance quiet. */
    private const val TRAILING_QUIET_MS = 1_500L

    private val main = Handler(Looper.getMainLooper())
    private lateinit var app: Context
    private var audio = ByteArray(0)
    @Volatile private var session: Session? = null

    fun attach(context: Context) {
        app = context
    }

    override fun recordedAvailable(): Int =
        if (Build.VERSION.SDK_INT >= 33) VoiceRecognizer.recognizerAvailable() else 0

    /** [pcm] borrows native memory for this call only. */
    override fun loadRecorded(pcm: ByteBuffer, size: Int): Int {
        audio = ByteArray(size).also { pcm.get(it) }
        return size
    }

    /** [language] is a tag such as `fr`, empty to follow the system. */
    override fun startRecorded(rate: Int, language: String): Int {
        if (Build.VERSION.SDK_INT < 33 || rate <= 0) return -1
        val started = Session(audio, rate, language)
        audio = ByteArray(0)
        session = started
        main.post { started.open() }
        return 0
    }

    override fun recordedState(): Int {
        val current = session ?: return FAILED
        val state = current.state
        val late = SystemClock.elapsedRealtime() > current.deadline
        return if (state == RUNNING && late) FAILED else state
    }

    override fun recordedText(): String = session?.text.orEmpty()

    override fun closeRecorded(): Int {
        audio = ByteArray(0)
        val closing = session ?: return 0
        session = null
        main.post { closing.close() }
        return 0
    }

    /** One utterance. Everything but the volatile reads runs on the main thread. */
    @TargetApi(33)
    private class Session(
        private val audio: ByteArray,
        private val rate: Int,
        language: String,
    ) : RecognitionListener {
        @Volatile var state = RUNNING
        @Volatile var text = ""
        val deadline = SystemClock.elapsedRealtime() + audio.size * 500L / rate + GRACE_MS
        private val languages = ArrayDeque(VoiceRecognizer.tags(language))
        private var recognizer: SpeechRecognizer? = null
        private var pipe: Pipe? = null
        /** Unfinalized words of the current segment, promoted if the session closes without a final segment. */
        private var partial = ""
        /** A tag the recognizer knows but has no model for yet. */
        private var missing: String? = null

        fun open() {
            try {
                recognizer = SpeechRecognizer.createOnDeviceSpeechRecognizer(app).also {
                    it.setRecognitionListener(this)
                }
                listen()
            } catch (_: RuntimeException) {
                state = FAILED
            }
        }

        fun close() {
            try {
                recognizer?.destroy()
            } catch (_: IllegalArgumentException) {
                // The recognition service is already gone.
            }
            recognizer = null
            pipe?.close()
        }

        private fun intent(language: String) = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
            .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            .putExtra(RecognizerIntent.EXTRA_LANGUAGE, language)

        /** Each try reads the recording from its start, through a new pipe. */
        private fun listen() {
            val recognizer = recognizer ?: return
            try {
                pipe?.close()
                text = ""
                partial = ""
                val feed = Pipe(audio, rate, deadline).also { pipe = it }
                recognizer.startListening(
                    intent(languages.first())
                        .putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE, feed.source)
                        .putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_CHANNEL_COUNT, 1)
                        .putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_ENCODING, AudioFormat.ENCODING_PCM_16BIT)
                        .putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_SAMPLING_RATE, rate)
                        .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
                        // A pause ends a segment; the session ends with the audio.
                        .putExtra(RecognizerIntent.EXTRA_SEGMENTED_SESSION, RecognizerIntent.EXTRA_AUDIO_SOURCE),
                )
            } catch (_: Exception) {
                state = FAILED
            }
        }

        private fun words(results: Bundle?) = results
            ?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
            ?.firstOrNull()?.trim().orEmpty()

        private fun append(segment: String) {
            if (segment.isEmpty()) return
            text = listOf(text, segment).filter { it.isNotEmpty() }.joinToString(" ")
        }

        private fun flushPartial() {
            if (partial.isNotEmpty()) {
                append(partial)
                partial = ""
            }
        }

        /**
         * The words count only if the recognizer read the recording: an engine that ignores
         * `EXTRA_AUDIO_SOURCE` listens to the microphone and leaves the pipe unread. Up to
         * [TRAILING_QUIET_MS] of closing quiet may be skipped.
         */
        private fun finish() {
            if (state != RUNNING) return
            val read = pipe?.read() ?: 0
            pipe?.stopFeeding()
            val allowedUnread = rate.toLong() * 2L * TRAILING_QUIET_MS / 1_000L
            val unread = (audio.size - read).toLong()
            state = if (audio.isEmpty() || (read > 0 && unread <= allowedUnread)) DONE else FAILED
        }

        override fun onSegmentResults(segmentResults: Bundle) {
            if (state != RUNNING) return
            pipe?.noteActivity()
            partial = ""
            append(words(segmentResults))
        }

        override fun onEndOfSegmentedSession() {
            if (state != RUNNING) return
            flushPartial()
            finish()
        }

        override fun onResults(results: Bundle?) {
            if (state != RUNNING) return
            val heard = words(results)
            if (heard.isNotEmpty()) {
                partial = ""
                append(heard)
            } else {
                flushPartial()
            }
            finish()
        }

        override fun onError(error: Int) {
            if (state != RUNNING) return
            if (error == SpeechRecognizer.ERROR_NO_MATCH || error == SpeechRecognizer.ERROR_SPEECH_TIMEOUT) {
                finish()
                return
            }
            val unavailable = error == SpeechRecognizer.ERROR_LANGUAGE_UNAVAILABLE
            val language = unavailable || error == SpeechRecognizer.ERROR_LANGUAGE_NOT_SUPPORTED
            if (unavailable) missing = languages.first()
            if (language && languages.size > 1) {
                languages.removeFirst()
                main.post { listen() }
                return
            }
            if (language) {
                // The model arrives for a later utterance; this one reports the failure.
                try {
                    missing?.let { recognizer?.triggerModelDownload(intent(it)) }
                } catch (_: RuntimeException) {
                    // The recognition service is already gone.
                }
            }
            pipe?.stopFeeding()
            state = FAILED
        }

        override fun onReadyForSpeech(params: Bundle?) {
            pipe?.noteActivity()
        }
        override fun onBeginningOfSpeech() {
            pipe?.noteActivity()
        }
        override fun onRmsChanged(rmsdB: Float) = Unit
        override fun onBufferReceived(buffer: ByteArray?) = Unit
        override fun onEndOfSpeech() {
            pipe?.noteActivity()
        }
        override fun onPartialResults(partialResults: Bundle?) {
            if (state != RUNNING) return
            val heard = words(partialResults)
            if (heard.isNotEmpty()) {
                pipe?.noteActivity()
                partial = heard
            }
        }
        override fun onEvent(eventType: Int, params: Bundle?) = Unit
    }

    /**
     * Feeds [audio] into a pipe at a capped pace from a thread of its own, then waits briefly for
     * the recognizer to drain and go quiet before closing the write end (EOF).
     */
    @TargetApi(33)
    private class Pipe(
        private val audio: ByteArray,
        private val rate: Int,
        private val deadline: Long,
    ) : Runnable {
        private val ends = ParcelFileDescriptor.createPipe()
        /** The recognizer's end, kept open until [close]: it is sent after `startListening`. */
        val source: ParcelFileDescriptor = ends[0]
        private val sink = ends[1]
        private val sourceLock = Any()
        private val thread: Thread
        @Volatile private var written = 0
        @Volatile private var lastActivity = SystemClock.elapsedRealtime()
        @Volatile private var feeding = true
        @Volatile private var closed = false

        init {
            // Never blocks: a pipe that nobody reads would hold the thread for ever.
            Os.fcntlInt(sink.fileDescriptor, OsConstants.F_SETFL, OsConstants.O_NONBLOCK)
            thread = Thread(this, "recorded-speech").also { it.start() }
        }

        fun noteActivity() {
            lastActivity = SystemClock.elapsedRealtime()
        }

        override fun run() {
            try {
                val pacedBytesPerSecond = rate.toLong() * 2L * PACING_SPEED
                val stepBytes = ((pacedBytesPerSecond * PACE_STEP_MS) / 1_000L)
                    .coerceAtLeast(2L)
                    .toInt() and 1.inv()
                var nextAt = SystemClock.elapsedRealtime()
                while (written < audio.size && feeding) {
                    val wait = nextAt - SystemClock.elapsedRealtime()
                    if (wait > 0L) {
                        Thread.sleep(wait)
                        continue
                    }
                    val remaining = audio.size - written
                    val chunk = minOf(stepBytes, remaining).let { if (it > 1) it and 1.inv() else it }
                    try {
                        val wrote = synchronized(sourceLock) {
                            if (!feeding || closed) {
                                -1
                            } else {
                                Os.write(sink.fileDescriptor, audio, written, chunk)
                                    .also { written += it }
                            }
                        }
                        if (wrote < 0) break
                        noteActivity()
                        val pause = (wrote.toLong() * 1_000L / pacedBytesPerSecond).coerceAtLeast(1L)
                        nextAt = SystemClock.elapsedRealtime() + pause
                    } catch (e: ErrnoException) {
                        if (e.errno != OsConstants.EAGAIN) throw e
                        Thread.sleep(10)
                    }
                }
                if (audio.isNotEmpty()) {
                    while (feeding && SystemClock.elapsedRealtime() < deadline) {
                        if (buffered() > 0) {
                            noteActivity()
                        } else if (SystemClock.elapsedRealtime() - lastActivity >= IDLE_CLOSE_MS) {
                            break
                        }
                        Thread.sleep(PACE_STEP_MS)
                    }
                }
            } catch (_: InterruptedException) {
                // Stopped by stopFeeding() or close().
            } catch (_: Exception) {
                // The reader is gone.
            } finally {
                // The recognizer's end of input.
                closeQuietly(sink)
            }
        }

        private fun buffered(): Int = synchronized(sourceLock) {
            if (closed) return 0
            try {
                // Not closed: the descriptor belongs to [source].
                FileInputStream(source.fileDescriptor).available()
            } catch (_: IOException) {
                0
            }
        }

        /** How many bytes the recognizer took: those written and no longer in the pipe. */
        fun read(): Int = synchronized(sourceLock) {
            if (closed) return 0
            try {
                // Not closed: the descriptor belongs to [source].
                written - FileInputStream(source.fileDescriptor).available()
            } catch (_: IOException) {
                0
            }
        }

        fun stopFeeding() {
            feeding = false
            thread.interrupt()
        }

        fun close() {
            stopFeeding()
            synchronized(sourceLock) {
                if (closed) return
                closed = true
                closeQuietly(source)
            }
        }

        private fun closeQuietly(end: ParcelFileDescriptor) {
            try {
                end.close()
            } catch (_: IOException) {
                // Nothing left to release.
            }
        }
    }
}
