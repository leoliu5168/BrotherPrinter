package tw.swiftprint.device

import android.content.Context
import android.net.wifi.WifiManager
import android.os.PowerManager

/** What lives as long as the process, with or without an activity. */
internal object Phone {
    lateinit var context: Context
        private set

    fun start(context: Context) {
        this.context = context
    }

    private val wifi get() = context.getSystemService(WifiManager::class.java)
    private var multicast: WifiManager.MulticastLock? = null
    private var radio: WifiManager.WifiLock? = null
    private var processor: PowerManager.WakeLock? = null

    /** Answers to multicast questions only get through while this is on. */
    fun hearMulticast(on: Boolean) {
        val lock = multicast ?: wifi.createMulticastLock("swiftprint").also { multicast = it }
        lock.setReferenceCounted(false)
        if (on) lock.acquire() else if (lock.isHeld) lock.release()
    }

    /** With the screen off a phone would put the processor and the radio to sleep in mid-job. */
    @Suppress("DEPRECATION") // From Android 14 on this mode means "low latency", which is as good.
    fun stayAwake(on: Boolean) {
        val radio = radio ?: wifi.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "swiftprint:job").also { radio = it }
        val processor = processor
            ?: context.getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "swiftprint:job").also { processor = it }
        radio.setReferenceCounted(false)
        processor.setReferenceCounted(false)
        if (on) {
            radio.acquire()
            processor.acquire(LONGEST_JOB)
        } else {
            if (radio.isHeld) radio.release()
            if (processor.isHeld) processor.release()
        }
    }

    /** Milliseconds. Should the end of a job ever get lost, the battery does not go with it. */
    private const val LONGEST_JOB = 2 * 60 * 60 * 1000L
}
