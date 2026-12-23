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
 * Microphone and speaker of a voice call. The native side (`live_audio/android.rs`) calls it from
 * its two audio threads, one per device; every method returns an `Int`, negative when it failed.
 *
 * The call lasts as long as the microphone is open: the phone is then in communication mode, whose
 * hardware removes the assistant's voice from the microphone. The screen stays on, because Rune
 * stops the app's updates, and with them the call, when it locks.
 */
object VoiceCall {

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
    @Volatile private var lost = false

    private var microphone: AudioRecord? = null
    private var canceler: AcousticEchoCanceler? = null
    private var speaker: AudioTrack? = null

    private val speech = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
        .build()

    private val focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
        .setAudioAttributes(speech)
        .setOnAudioFocusChangeListener(
            { change ->
                if (change == AudioManager.AUDIOFOCUS_LOSS ||
                    change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT
                ) {
                    lost = true
                }
            },
            main,
        )
        .build()

    private val devices = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>?) = route()
        override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>?) = route()
    }

    private val audio: AudioManager
        get() = app.getSystemService(AudioManager::class.java)

    fun onCreate(activity: Activity) {
        this.activity = WeakReference(activity)
        if (!attached) {
            attached = true
            app = activity.applicationContext
            nativeAttach()
        }
    }

    fun onDestroy(activity: Activity) {
        if (this.activity?.get() !== activity) return
        this.activity = null
        if (activity.isFinishing) lost = true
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
    fun openMicrophone(rate: Int): Int = attempt {
        lost = false
        audio.mode = AudioManager.MODE_IN_COMMUNICATION
        audio.requestAudioFocus(focus)
        audio.registerAudioDeviceCallback(devices, main)
        keepScreenOn(true)
        val size = AudioRecord.getMinBufferSize(rate, AudioFormat.CHANNEL_IN_MONO, PCM)
        val record = AudioRecord(
            MediaRecorder.AudioSource.VOICE_COMMUNICATION,
            rate,
            AudioFormat.CHANNEL_IN_MONO,
            PCM,
            maxOf(size, rate / 5 * 2),
        )
        microphone = record
        if (AcousticEchoCanceler.isAvailable()) {
            canceler = AcousticEchoCanceler.create(record.audioSessionId)?.apply { enabled = true }
        }
        record.startRecording()
        if (record.recordingState == AudioRecord.RECORDSTATE_RECORDING) 0 else FAILED
    }

    /** Waits for `size` bytes of the user's voice. */
    @Suppress("unused")
    fun readMicrophone(pcm: ByteBuffer, size: Int): Int = attempt {
        if (lost) FAILED else microphone?.read(pcm, size) ?: FAILED
    }

    @Suppress("unused")
    fun closeMicrophone(): Int = attempt {
        canceler?.release()
        canceler = null
        microphone?.release()
        microphone = null
        keepScreenOn(false)
        audio.unregisterAudioDeviceCallback(devices)
        if (Build.VERSION.SDK_INT >= 31) {
            audio.clearCommunicationDevice()
        } else {
            @Suppress("DEPRECATION")
            audio.isSpeakerphoneOn = false
        }
        audio.abandonAudioFocusRequest(focus)
        audio.mode = AudioManager.MODE_NORMAL
        0
    }

    @Suppress("unused")
    fun openSpeaker(rate: Int): Int = attempt {
        val size = AudioTrack.getMinBufferSize(rate, AudioFormat.CHANNEL_OUT_MONO, PCM)
        val track = AudioTrack.Builder()
            .setAudioAttributes(speech)
            .setAudioFormat(
                AudioFormat.Builder()
                    .setEncoding(PCM)
                    .setSampleRate(rate)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                    .build(),
            )
            .setBufferSizeInBytes(size)
            .build()
        speaker = track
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
        0
    }

    private fun keepScreenOn(on: Boolean) {
        main.post {
            val flag = WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
            activity?.get()?.window?.run { if (on) addFlags(flag) else clearFlags(flag) }
        }
    }

    /** Plays through the headset if there is one, else through the loudspeaker. */
    private fun route() {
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

    /** The devices belong to other apps too: whatever they refuse ends the call, not the app. */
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
