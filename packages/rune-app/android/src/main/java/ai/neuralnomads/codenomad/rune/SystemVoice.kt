package ai.neuralnomads.codenomad.rune

import android.content.Context
import android.content.Intent
import android.media.AudioFormat
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.ByteBuffer
import java.util.Locale

/** What the native side (`platform/speech/android/synthesis.rs`) calls on [VoiceAudio]. */
interface Synthesis {
    fun synthesisAvailable(): Int
    fun startSynthesis(text: String, language: String): Int
    fun synthesisState(): Int
    fun synthesisRate(): Int
    fun synthesisSize(): Int
    fun readSynthesis(pcm: ByteBuffer, size: Int): Int
    fun closeSynthesis(): Int
}

/**
 * Text to PCM by the phone's text-to-speech engine, with a voice that needs no network. Nothing is
 * played. `TextToSpeech` is driven from the main thread; the native side polls from its own.
 */
object SystemVoice : Synthesis {

    private const val SPEAKING = 0
    private const val DONE = 1
    private const val FAILED = 2

    /** An engine that stays silent this long is given up. */
    private const val SILENCE_MS = 30_000L

    private val main = Handler(Looper.getMainLooper())
    private lateinit var app: Context
    @Volatile private var session: Session? = null

    fun attach(context: Context) {
        app = context
    }

    override fun synthesisAvailable(): Int {
        val engines = Intent(TextToSpeech.Engine.INTENT_ACTION_TTS_SERVICE)
        return if (app.packageManager.queryIntentServices(engines, 0).isEmpty()) 0 else 1
    }

    /** [language] is a tag such as `fr`, empty to follow the system. */
    override fun startSynthesis(text: String, language: String): Int {
        val started = Session(text, language)
        session = started
        main.post { started.open() }
        return 0
    }

    override fun synthesisState(): Int {
        val current = session ?: return FAILED
        val state = current.state
        val silent = SystemClock.elapsedRealtime() - current.heard > SILENCE_MS
        return if (state == SPEAKING && silent) FAILED else state
    }

    override fun synthesisRate(): Int = session?.rate ?: 0

    override fun synthesisSize(): Int = session?.pcm?.size() ?: 0

    override fun readSynthesis(pcm: ByteBuffer, size: Int): Int {
        val bytes = session?.pcm?.toByteArray() ?: return -1
        val length = minOf(size, bytes.size)
        pcm.put(bytes, 0, length)
        return length
    }

    override fun closeSynthesis(): Int {
        val closing = session ?: return 0
        session = null
        main.post { closing.close() }
        return 0
    }

    /** The engine refuses longer texts: cuts after a sentence, else between two words. */
    private fun split(text: String): ArrayDeque<String> {
        val limit = TextToSpeech.getMaxSpeechInputLength() - 1
        val pieces = ArrayDeque<String>()
        var rest = text.trim()
        while (rest.length > limit) {
            val head = rest.substring(0, limit)
            var cut = head.indexOfLast { it in ".!?\n。！？" } + 1
            if (cut <= limit / 2) cut = head.indexOfLast { it.isWhitespace() } + 1
            if (cut == 0) cut = if (head.last().isHighSurrogate()) limit - 1 else limit
            pieces.add(rest.substring(0, cut))
            rest = rest.substring(cut)
        }
        if (rest.isNotBlank()) pieces.add(rest)
        return pieces
    }

    /** One text, on an engine of its own. */
    private class Session(
        private val text: String,
        private val language: String,
    ) : UtteranceProgressListener() {
        @Volatile var state = SPEAKING
        @Volatile var rate = 0
        @Volatile var heard = SystemClock.elapsedRealtime()
        /** Complete once [state] is [DONE]. */
        val pcm = ByteArrayOutputStream()
        private lateinit var pieces: ArrayDeque<String>
        private var engine: TextToSpeech? = null
        /** `synthesizeToFile` wants a file; the audio is taken from the callbacks. */
        private var sink: File? = null

        fun open() {
            try {
                // Posted: a failing engine answers before the constructor returns.
                engine = TextToSpeech(app) { status -> main.post { begin(status) } }
            } catch (_: RuntimeException) {
                state = FAILED
            }
        }

        private fun begin(status: Int) {
            val engine = engine ?: return
            try {
                if (status != TextToSpeech.SUCCESS) {
                    state = FAILED
                    return
                }
                choose(engine)
                heard = SystemClock.elapsedRealtime()
                engine.setOnUtteranceProgressListener(this)
                sink = File.createTempFile("speech", ".wav", app.cacheDir)
                pieces = split(text)
                next()
            } catch (_: Exception) {
                state = FAILED
            }
        }

        /** Selects the language, then a voice of it that needs no network; else the engine's own. */
        private fun choose(engine: TextToSpeech) {
            if (language.isNotEmpty()) engine.setLanguage(Locale.forLanguageTag(language))
            val voice = engine.voice ?: return
            if (!voice.isNetworkConnectionRequired) return
            val local = engine.voices?.firstOrNull {
                it.locale.language == voice.locale.language && !it.isNetworkConnectionRequired &&
                    TextToSpeech.Engine.KEY_FEATURE_NOT_INSTALLED !in it.features.orEmpty()
            }
            if (local != null) engine.setVoice(local)
        }

        private fun next() {
            val engine = engine ?: return
            val sink = sink ?: return
            if (state != SPEAKING) return
            val piece = pieces.removeFirstOrNull()
            if (piece == null) {
                state = DONE
                return
            }
            val started = try {
                engine.synthesizeToFile(piece, null, sink, "speech")
            } catch (_: RuntimeException) {
                TextToSpeech.ERROR
            }
            if (started != TextToSpeech.SUCCESS) state = FAILED
        }

        fun close() {
            engine?.stop()
            engine?.shutdown()
            engine = null
            sink?.delete()
        }

        override fun onBeginSynthesis(id: String?, sampleRateInHz: Int, format: Int, channels: Int) {
            heard = SystemClock.elapsedRealtime()
            val changed = rate != 0 && rate != sampleRateInHz
            if (changed || format != AudioFormat.ENCODING_PCM_16BIT || channels != 1) {
                state = FAILED
            }
            rate = sampleRateInHz
        }

        override fun onAudioAvailable(id: String?, audio: ByteArray) {
            heard = SystemClock.elapsedRealtime()
            pcm.write(audio, 0, audio.size)
        }

        override fun onDone(id: String?) {
            heard = SystemClock.elapsedRealtime()
            main.post { next() }
        }

        override fun onStart(id: String?) = Unit

        @Deprecated("Deprecated in Java")
        override fun onError(id: String?) {
            state = FAILED
        }

        override fun onError(id: String?, errorCode: Int) {
            state = FAILED
        }
    }
}
