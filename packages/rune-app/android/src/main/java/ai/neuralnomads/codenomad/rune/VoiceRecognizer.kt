package ai.neuralnomads.codenomad.rune

import android.content.Context
import android.content.Intent
import android.icu.util.ULocale
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import java.util.Locale
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** What the native side (`platform/speech/android/recognition.rs`) calls on [VoiceAudio]. */
interface Dictation {
    fun recognizerAvailable(): Int
    fun startRecognition(language: String): Int
    fun recognitionState(): Int
    fun recognizedText(): String
    /** [recognizedText] and the segment still being heard, for the preview. */
    fun heardSoFar(): String
    fun stopRecognition(): Int
    fun closeRecognition(): Int
}

/**
 * Dictation by the phone's on-device recognizer, which owns the microphone. Only that recognizer is
 * created: another one may send the audio to a third party. `SpeechRecognizer` lives on the main
 * thread; the native side polls from its own.
 */
object VoiceRecognizer : Dictation {

    private const val STARTING = 0
    private const val LISTENING = 1
    private const val DONE = 2
    private const val FAILED = 3
    private const val DENIED = 4

    private val main = Handler(Looper.getMainLooper())
    private lateinit var app: Context
    @Volatile private var session: Session? = null

    fun attach(context: Context) {
        app = context
    }

    override fun recognizerAvailable(): Int =
        if (Build.VERSION.SDK_INT >= 31 && SpeechRecognizer.isOnDeviceRecognitionAvailable(app)) 1 else 0

    /** [language] is the app's selected locale, empty while it follows the system. */
    override fun startRecognition(language: String): Int {
        val started = Session(language)
        session = started
        main.post { started.open() }
        return 0
    }

    override fun recognitionState(): Int = session?.state ?: FAILED

    override fun recognizedText(): String = session?.text.orEmpty()

    override fun heardSoFar(): String = session?.soFar.orEmpty()

    /** The user released the microphone: the recognizer delivers its last words. */
    override fun stopRecognition(): Int {
        session?.let { main.post { it.stop() } }
        return 0
    }

    /** Waits for the recognizer to be gone: the next recording opens the microphone right after. */
    override fun closeRecognition(): Int {
        val closing = session ?: return 0
        session = null
        val closed = CountDownLatch(1)
        main.post {
            try {
                closing.close()
            } finally {
                closed.countDown()
            }
        }
        if (!main.looper.isCurrentThread) closed.await(1, TimeUnit.SECONDS)
        return 0
    }

    /**
     * The tags to try: the system's region when it speaks the wanted language, then the language's
     * usual one (`fr` alone names no installed model).
     */
    internal fun tags(wanted: String): List<String> {
        val system = likely(Locale.getDefault().toLanguageTag())
        if (wanted.isEmpty()) return listOf(tag(system))
        val chosen = likely(wanted)
        val same = chosen.language == system.language && chosen.script == system.script
        return listOfNotNull(tag(system).takeIf { same }, tag(chosen)).distinct()
    }

    private fun likely(tag: String): ULocale = ULocale.addLikelySubtags(ULocale.forLanguageTag(tag))

    private fun tag(locale: ULocale) = "${locale.language}-${locale.country}"

    /** One hold of the microphone. Everything but the volatile reads runs on the main thread. */
    private class Session(language: String) : RecognitionListener {
        @Volatile var state = STARTING
        @Volatile var text = ""
        /** [text] and the segment being heard, one value so a reader never sees words twice. */
        @Volatile var soFar = ""
        private val languages = ArrayDeque(tags(language))
        private var recognizer: SpeechRecognizer? = null
        private var released = false
        /** A tag the recognizer knows but has no model for yet. */
        private var missing: String? = null

        fun open() {
            if (Build.VERSION.SDK_INT < 31) {
                state = FAILED
                return
            }
            try {
                recognizer = SpeechRecognizer.createOnDeviceSpeechRecognizer(app).also {
                    it.setRecognitionListener(this)
                }
                listen()
            } catch (_: RuntimeException) {
                state = FAILED
            }
        }

        fun stop() {
            released = true
            recognizer?.stopListening()
        }

        fun close() {
            try {
                recognizer?.destroy()
            } catch (_: IllegalArgumentException) {
                // The recognition service is already gone.
            }
            recognizer = null
        }

        private fun intent(language: String) = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
            .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            .putExtra(RecognizerIntent.EXTRA_LANGUAGE, language)
            .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)

        private fun words(results: Bundle?) = results
            ?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
            ?.firstOrNull()?.trim().orEmpty()

        private fun joined(segment: String) =
            listOf(text, segment).filter { it.isNotEmpty() }.joinToString(" ")

        /** Fails once the permission is revoked or the service dies. */
        private fun listen() {
            try {
                recognizer?.startListening(intent(languages.first()))
            } catch (_: RuntimeException) {
                state = if (text.isEmpty()) FAILED else DONE
            }
        }

        /** The recognizer ends at each pause: listen again while the microphone is held. */
        private fun resume() {
            soFar = text
            if (released) {
                state = DONE
            } else {
                main.post { if (released) state = DONE else listen() }
            }
        }

        override fun onResults(results: Bundle?) {
            text = joined(words(results))
            resume()
        }

        override fun onError(error: Int) {
            val unavailable = Build.VERSION.SDK_INT >= 31 &&
                error == SpeechRecognizer.ERROR_LANGUAGE_UNAVAILABLE
            val unsupported = Build.VERSION.SDK_INT >= 31 &&
                error == SpeechRecognizer.ERROR_LANGUAGE_NOT_SUPPORTED
            if (unavailable) missing = languages.first()
            when {
                // Stopping a recognizer between two segments answers with a client error.
                error == SpeechRecognizer.ERROR_NO_MATCH ||
                    error == SpeechRecognizer.ERROR_SPEECH_TIMEOUT ||
                    released && error == SpeechRecognizer.ERROR_CLIENT -> resume()
                // Words already heard are worth more than the error that followed them.
                text.isNotEmpty() -> state = DONE
                error == SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS -> state = DENIED
                (unavailable || unsupported) && languages.size > 1 -> {
                    languages.removeFirst()
                    resume()
                }
                else -> {
                    // The model arrives for a later press; this one reports the failure.
                    if (Build.VERSION.SDK_INT >= 33) {
                        try {
                            missing?.let { recognizer?.triggerModelDownload(intent(it)) }
                        } catch (_: RuntimeException) {
                            // The recognition service is already gone.
                        }
                    }
                    state = FAILED
                }
            }
        }

        override fun onReadyForSpeech(params: Bundle?) {
            state = LISTENING
        }

        override fun onBeginningOfSpeech() = Unit
        override fun onRmsChanged(rmsdB: Float) = Unit
        override fun onBufferReceived(buffer: ByteArray?) = Unit
        override fun onEndOfSpeech() = Unit
        override fun onPartialResults(partialResults: Bundle?) {
            soFar = joined(words(partialResults))
        }
        override fun onEvent(eventType: Int, params: Bundle?) = Unit
    }
}
