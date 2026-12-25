package tw.swiftprint.device

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.location.LocationManager
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.annotation.RequiresApi
import androidx.core.content.ContextCompat
import androidx.core.location.LocationManagerCompat
import app.tauri.plugin.JSObject
import java.net.Inet4Address

/** `WifiInfo` in lib.rs. */
internal data class WifiFacts(
    val ssid: String? = null,
    val signal: Int? = null,
    val band: String? = null,
    val ip: String? = null,
    val needsPermission: Boolean = false,
) {
    fun toJson(): JSObject = JSObject()
        .put("ssid", ssid)
        .put("signal", signal as Any?)
        .put("band", band)
        .put("ip", ip)
        .put("needsPermission", needsPermission)

    companion object {
        /** Android puts quotes around a name, and has a word for "I must not tell". */
        fun name(raw: String?): String? {
            if (raw.isNullOrEmpty() || raw == "<unknown ssid>" || raw == "0x") return null
            val quoted = raw.length >= 2 && raw.startsWith('"') && raw.endsWith('"')
            return (if (quoted) raw.substring(1, raw.length - 1) else raw).ifEmpty { null }
        }

        /** The scale Windows uses, so that both apps show the same: -100 dBm is 0, -50 dBm is 100. */
        fun signal(rssi: Int): Int? = if (rssi in -126..-1) ((rssi + 100) * 2).coerceIn(0, 100) else null

        fun band(megahertz: Int): String? = when (megahertz) {
            in 2400..2500 -> "2.4 GHz"
            in 4900..5924 -> "5 GHz"
            in 5925..7125 -> "6 GHz"
            else -> null
        }
    }
}

/** What the phone knows about the Wi-Fi network it is in. Only used on the UI thread. */
internal class Wifi(private val context: Context, private val changed: (WifiFacts) -> Unit) {
    private val connectivity = context.getSystemService(ConnectivityManager::class.java)
    private val manager = context.getSystemService(WifiManager::class.java)
    private val location = context.getSystemService(LocationManager::class.java)
    private val main = Handler(Looper.getMainLooper())

    private class Seen {
        var info: WifiInfo? = null
        var link: LinkProperties? = null
    }

    private val networks = LinkedHashMap<Network, Seen>()
    private var watcher: Watcher? = null
    private val asking = ArrayList<(WifiFacts) -> Unit>()

    /** What Rust was told last. */
    private var last: WifiFacts? = null
    private var attempts = 0

    private val multicast by lazy { manager.createMulticastLock("swiftprint").apply { setReferenceCounted(false) } }

    fun multicast(on: Boolean) = if (on) multicast.acquire() else multicast.release()

    fun mayKnowName() =
        ContextCompat.checkSelfPermission(context, Manifest.permission.ACCESS_FINE_LOCATION) == PackageManager.PERMISSION_GRANTED

    /** Without it Android hides the name even from an app that has the permission. */
    fun locationIsOn() = location != null && LocationManagerCompat.isLocationEnabled(location)

    /** Starts over when already watching: Android decides at that moment whether it tells the name. */
    fun watch() {
        attempts = 0
        register()
    }

    fun stop() {
        unregister()
        answerAll()
    }

    private fun register() {
        unregister()
        val request = NetworkRequest.Builder().addTransportType(NetworkCapabilities.TRANSPORT_WIFI).build()
        val new = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            Watcher(ConnectivityManager.NetworkCallback.FLAG_INCLUDE_LOCATION_INFO)
        } else {
            Watcher()
        }
        connectivity.registerNetworkCallback(request, new, main)
        watcher = new
        // Nothing at all is reported when there is no Wi-Fi.
        reportSoon(NO_ANSWER)
    }

    private fun unregister() {
        watcher?.let(connectivity::unregisterNetworkCallback)
        watcher = null
        networks.clear()
        main.removeCallbacks(report)
        main.removeCallbacks(retry)
    }

    /**
     * An app that has just come to the front still counts as being in the background for a moment,
     * and is not told the name then. Better a little later than wrong.
     */
    private fun askAgain(): Boolean {
        if (watcher == null || attempts == ATTEMPTS || !nameIsMissing()) return false
        attempts++
        main.removeCallbacks(report)
        main.postDelayed(retry, SETTLED)
        return true
    }

    private val retry = Runnable { register() }

    private fun nameIsMissing() = networks.isNotEmpty() && current().ssid == null && mayKnowName() && locationIsOn()

    /** `again`: something was just allowed, so what is known already does not count. */
    fun read(again: Boolean = false, answer: (WifiFacts) -> Unit) {
        val known = watcher != null && networks.values.any { it.link != null }
        // Missing although it may be told: the switch or the permission has changed meanwhile.
        if (known && !again && !nameIsMissing()) {
            val facts = current()
            last = facts
            answer(facts)
            return
        }
        asking += answer
        watch()
        if (!connected()) answerAll()
    }

    private fun answerAll() {
        if (asking.isEmpty() || askAgain()) return
        val facts = current()
        last = facts
        val waiting = asking.toList()
        asking.clear()
        waiting.forEach { it(facts) }
    }

    private val report = Runnable {
        if (askAgain()) return@Runnable
        answerAll()
        val facts = current()
        // The signal goes up and down all the time; that alone is no news.
        if (facts.copy(signal = null) != last?.copy(signal = null)) {
            last = facts
            changed(facts)
        }
    }

    private fun reportSoon(delay: Long) {
        main.removeCallbacks(report)
        main.postDelayed(report, delay)
    }

    @Suppress("DEPRECATION") // There is no other way to just ask.
    private fun connected() = connectivity.allNetworks.any {
        connectivity.getNetworkCapabilities(it)?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) == true
    }

    private fun current(): WifiFacts {
        val seen = networks[connectivity.activeNetwork] ?: networks.values.lastOrNull() ?: return WifiFacts()
        @Suppress("DEPRECATION") // The only source before Android 12.
        val info = seen.info ?: manager.connectionInfo
        val ssid = WifiFacts.name(info?.ssid)
        return WifiFacts(
            ssid = ssid,
            signal = info?.let { WifiFacts.signal(it.rssi) },
            band = info?.let { WifiFacts.band(it.frequency) },
            ip = seen.link?.let(::address),
            needsPermission = ssid == null && !(mayKnowName() && locationIsOn()),
        )
    }

    private fun address(link: LinkProperties): String? {
        val all = link.linkAddresses.map { it.address }
        val best = all.firstOrNull { it is Inet4Address } ?: all.firstOrNull { !it.isLinkLocalAddress }
        return best?.hostAddress?.substringBefore('%')
    }

    private inner class Watcher : ConnectivityManager.NetworkCallback {
        constructor() : super()

        @RequiresApi(Build.VERSION_CODES.S)
        constructor(flags: Int) : super(flags)

        private fun seen(network: Network) = networks.getOrPut(network) { Seen() }

        override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
            if (watcher !== this) return
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                seen(network).info = capabilities.transportInfo as? WifiInfo
            }
            reportSoon(SETTLED)
        }

        /** Comes after the capabilities when a network is new, so now everything is known. */
        override fun onLinkPropertiesChanged(network: Network, link: LinkProperties) {
            if (watcher !== this) return
            seen(network).link = link
            reportSoon(SETTLED)
            answerAll()
        }

        override fun onLost(network: Network) {
            if (watcher !== this) return
            networks.remove(network)
            reportSoon(SETTLED)
        }
    }

    private companion object {
        /** Changing networks takes several steps; one report at the end is enough. */
        const val SETTLED = 500L
        const val NO_ANSWER = 1000L
        const val ATTEMPTS = 2
    }
}
