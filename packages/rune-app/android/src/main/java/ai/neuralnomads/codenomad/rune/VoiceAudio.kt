package ai.neuralnomads.codenomad.rune

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.WindowManager
import java.lang.ref.WeakReference
import java.nio.ByteBuffer

/**
 * Microphone and speaker of calls, dictation and spoken replies. The native side
 * (`platform/speech/android.rs`) calls it from one thread per open device; every method returns an
 * `Int`, negative when it failed.
 *
 * A call lasts as long as its microphone is open: the phone is then in communication mode, whose
 * hardware removes the assistant's voice from the microphone. The screen stays on, because Rune
 * stops the app's updates, and with them the call, when it locks.
 */
object VoiceAudio : Dictation by VoiceRecognizer {

    private const val ASKING = 0
    private const val GRANTED = 1
    private const val DENIED = 2
    private const val FAILED = -1

    private val main = Handler(Looper.getMainLooper())
    private lateinit var app: Context
    private var activity: WeakReference<Activity>? = null
    private var attached = false

    @Volatile private var permission = ASKING
    /** Another call or application took the audio over, or the user closed CodeNomad. */
    @Volatile private var microphoneLost = false
    @Volatile private var speakerLost = false

    @Volatile private var inCall = false
    private var microphone: AudioRecord? = null
    private var canceler: AcousticEchoCanceler? = null
    private var speaker: AudioTrack? = null

    private val callVoice = speech(AudioAttributes.USAGE_VOICE_COMMUNICATION)
    private val spokenReply = speech(AudioAttributes.USAGE_ASSISTANT)
    private val microphoneFocus = focus(callVoice) { microphoneLost = true }
    private val speakerFocus = focus(spokenReply) { speakerLost = true }

    private fun speech(usage: Int) = AudioAttributes.Builder()
        .setUsage(usage)
        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
        .build()

    private fun focus(attributes: AudioAttributes, onLost: () -> Unit) =
        AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
            .setAudioAttributes(attributes)
            .setOnAudioFocusChangeListener(
                { change ->
                    if (change == AudioManager.AUDIOFOCUS_LOSS ||
                        change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT
                    ) {
                        onLost()
                    }
                },
                main,
            )
            .build()

    private val devices = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>?) = reroute()
        override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>?) = reroute()

        // A device unplugged meanwhile is refused; its removal calls this again.
        private fun reroute() {
            attempt {
                route()
                0
            }
        }
    }

    private val audio: AudioManager
        get() = app.getSystemService(AudioManager::class.java)

    fun onCreate(activity: Activity) {
        this.activity = WeakReference(activity)
        if (!attached) {
            attached = true
            app = activity.applicationContext
            VoiceRecognizer.attach(app)
            nativeAttach()
        }
        if (inCall) keepScreenOn(true)
    }

    fun onDestroy(activity: Activity) {
        if (this.activity?.get() !== activity) return
        this.activity = null
        if (activity.isFinishing) {
            microphoneLost = true
            speakerLost = true
        }
    }

    fun onPermission(granted: Boolean) {
        permission = if (granted) GRANTED else DENIED
    }

    /** Shows the system's question if the microphone is not allowed yet. */
    @Suppress("unused")
    fun askPermission(): Int {
        permission = ASKING
        main.post {
            val asker = activity?.get()
            when {
                app.checkSelfPermission(Manifest.permission.RECORD_AUDIO) ==
                    PackageManager.PERMISSION_GRANTED -> permission = GRANTED
                asker == null -> permission = DENIED
                else -> asker.requestPermissions(
                    arrayOf(Manifest.permission.RECORD_AUDIO),
                    REQUEST_CODE,
                )
            }
        }
        return 0
    }

    @Suppress("unused")
    fun permission(): Int = permission

    @Suppress("unused")
    fun openMicrophone(rate: Int, call: Boolean): Int = attempt {
        microphoneLost = false
        // Refused while the phone is ringing or in a phone call.
        if (audio.requestAudioFocus(microphoneFocus) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
            return@attempt FAILED
        }
        if (call) {
            inCall = true
            audio.mode = AudioManager.MODE_IN_COMMUNICATION
            audio.registerAudioDeviceCallback(devices, main)
            keepScreenOn(true)
        }
        val size = AudioRecord.getMinBufferSize(rate, AudioFormat.CHANNEL_IN_MONO, PCM)
        val record = AudioRecord(
            if (call) {
                MediaRecorder.AudioSource.VOICE_COMMUNICATION
            } else {
                MediaRecorder.AudioSource.VOICE_RECOGNITION
            },
            rate,
            AudioFormat.CHANNEL_IN_MONO,
            PCM,
            maxOf(size, rate / 5 * 2),
        )
        microphone = record
        if (call && AcousticEchoCanceler.isAvailable()) {
            canceler = AcousticEchoCanceler.create(record.audioSessionId)?.apply { enabled = true }
        }
        record.startRecording()
        if (record.recordingState == AudioRecord.RECORDSTATE_RECORDING) 0 else FAILED
    }

    /** Waits for `size` bytes of the user's voice. */
    @Suppress("unused")
    fun readMicrophone(pcm: ByteBuffer, size: Int): Int = attempt {
        if (microphoneLost) FAILED else microphone?.read(pcm, size) ?: FAILED
    }

    @Suppress("unused")
    fun closeMicrophone(): Int = attempt {
        canceler?.release()
        canceler = null
        microphone?.release()
        microphone = null
        if (inCall) {
            keepScreenOn(false)
            audio.unregisterAudioDeviceCallback(devices)
            unroute()
            audio.mode = AudioManager.MODE_NORMAL
        }
        audio.abandonAudioFocusRequest(microphoneFocus)
        0
    }

    @Suppress("unused")
    fun openSpeaker(rate: Int, call: Boolean): Int = attempt {
        speakerLost = false
        // During a call, the microphone holds the focus for both.
        if (!call &&
            audio.requestAudioFocus(speakerFocus) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED
        ) {
            return@attempt FAILED
        }
        val size = AudioTrack.getMinBufferSize(rate, AudioFormat.CHANNEL_OUT_MONO, PCM)
        val track = AudioTrack.Builder()
            .setAudioAttributes(if (call) callVoice else spokenReply)
            .setAudioFormat(
                AudioFormat.Builder()
                    .setEncoding(PCM)
                    .setSampleRate(rate)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                    .build(),
            )
            .setBufferSizeInBytes(maxOf(size, rate / 10 * 2))
            .build()
        speaker = track
        // Before Android 12, a track only starts once its buffer is full: the native side fills it.
        if (Build.VERSION.SDK_INT >= 31) track.setStartThresholdInFrames(1)
        track.play()
        track.bufferSizeInFrames * 2
    }

    /** Queues what fits of `pcm` and returns how many bytes that was. */
    @Suppress("unused")
    fun writeSpeaker(pcm: ByteBuffer, size: Int): Int = attempt {
        speaker?.write(pcm, size, AudioTrack.WRITE_NON_BLOCKING) ?: FAILED
    }

    /** Frames played since the speaker was opened or flushed. */
    @Suppress("unused")
    fun playedFrames(): Int = attempt { speaker?.playbackHeadPosition ?: FAILED }

    /** 1 once something else took the audio over. */
    @Suppress("unused")
    fun speakerLost(): Int = if (speakerLost) 1 else 0

    @Suppress("unused")
    fun flushSpeaker(): Int = attempt {
        speaker?.run {
            pause()
            flush()
            play()
        }
        0
    }

    @Suppress("unused")
    fun closeSpeaker(): Int = attempt {
        speaker?.release()
        speaker = null
        audio.abandonAudioFocusRequest(speakerFocus)
        0
    }

    private fun keepScreenOn(on: Boolean) {
        main.post {
            val flag = WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
            activity?.get()?.window?.run { if (on) addFlags(flag) else clearFlags(flag) }
        }
    }

    /** Ends the call's routing, whatever [route] is still queued on the main thread. */
    @Synchronized
    private fun unroute() {
        inCall = false
        if (Build.VERSION.SDK_INT >= 31) {
            audio.clearCommunicationDevice()
        } else {
            @Suppress("DEPRECATION")
            audio.isSpeakerphoneOn = false
        }
    }

    /** Plays through the headset if there is one, else through the loudspeaker. */
    @Synchronized
    private fun route() {
        if (!inCall) return
        if (Build.VERSION.SDK_INT >= 31) {
            val known = audio.availableCommunicationDevices
            val device = known.firstOrNull { it.type in HEADSETS }
                ?: known.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }
            if (device != null) audio.setCommunicationDevice(device)
        } else {
            val headset = audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS).any { it.type in HEADSETS }
            @Suppress("DEPRECATION")
            audio.isSpeakerphoneOn = !headset
        }
    }

    /** The devices belong to other apps too: whatever they refuse ends the sound, not the app. */
    private inline fun attempt(step: () -> Int): Int = try {
        step()
    } catch (_: RuntimeException) {
        FAILED
    }

    private external fun nativeAttach()

    const val REQUEST_CODE: Int = 0x4350
    private const val PCM = AudioFormat.ENCODING_PCM_16BIT
    private val HEADSETS = setOf(
        AudioDeviceInfo.TYPE_WIRED_HEADSET,
        AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
        AudioDeviceInfo.TYPE_USB_HEADSET,
        AudioDeviceInfo.TYPE_BLUETOOTH_SCO,
        AudioDeviceInfo.TYPE_BLE_HEADSET,
    )
}
