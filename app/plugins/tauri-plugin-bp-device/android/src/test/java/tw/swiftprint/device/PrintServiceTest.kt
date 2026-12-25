package tw.swiftprint.device

import android.app.Application
import android.app.NotificationManager
import android.content.ComponentName
import android.content.Intent
import android.net.wifi.WifiManager
import android.os.Binder
import android.os.IBinder
import android.os.IInterface
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.print.PrintAttributes
import android.print.PrintAttributes.MediaSize
import android.print.PrintDocumentInfo
import android.print.PrintJobId
import android.print.PrintJobInfo
import android.print.PrinterId
import android.print.PrinterInfo
import android.provider.Settings
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.lang.reflect.InvocationHandler
import java.lang.reflect.Proxy
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowPowerManager

/**
 * [SwiftPrintService] as Android's print spooler uses it: through the framework's own binder
 * interface, which is hidden and therefore reached by reflection. Rust is played by the test.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [26, 31, 36])
class PrintServiceTest {
    private val app = ApplicationProvider.getApplicationContext<Application>()
    private val asked = ArrayList<Pair<String, JSONObject>>()
    private var saved: JSONObject? = printer("SN123", "Brother DCP-1610W", "192.168.1.9")
    private var refusal: String? = null
    private lateinit var service: SwiftPrintService
    private lateinit var binder: Any

    // what Android has been told
    private val printers = LinkedHashMap<PrinterId, PrinterInfo>()
    private val states = ArrayList<Pair<Int, String?>>()
    private var progress = 0f
    private var status: String? = null
    private var document = "%PDF-1.7 pages"

    private fun printer(id: String, name: String, description: String) =
        JSONObject().put("id", id).put("name", name).put("description", description)

    @Before
    fun setUp() {
        newProcess(app)
        SwiftPrintService.replacement = object : Core {
            override fun ask(command: String, args: JSONObject): JSONObject {
                asked += command to args
                return when (command) {
                    "saved" -> JSONObject().put("printer", saved)
                    "print" -> JSONObject().apply { refusal?.let { put("error", it) } }
                    else -> JSONObject()
                }
            }
        }
        service = Robolectric.buildService(SwiftPrintService::class.java, Intent("android.printservice.PrintService")).create().get()
        binder = service.onBind(null)!!
        send("setClient", client())
    }

    @After
    fun tearDown() {
        SwiftPrintService.replacement = null
    }

    private fun send(method: String, vararg args: Any?) {
        val found = binder.javaClass.methods.single { it.name == method && it.parameterCount == args.size }
        found.isAccessible = true
        found.invoke(binder, *args)
        shadowOf(Looper.getMainLooper()).idle()
    }

    /** The print spooler. */
    private fun client(): Any {
        val type = Class.forName("android.printservice.IPrintServiceClient")
        val own = Binder()
        val handler = InvocationHandler { proxy, method, args ->
            when (method.name) {
                "asBinder" -> own.apply { attachInterface(proxy as IInterface, "android.printservice.IPrintServiceClient") }
                "onPrintersAdded" -> {
                    @Suppress("UNCHECKED_CAST")
                    val list = args[0].javaClass.methods.first { it.name == "getList" }.invoke(args[0]) as List<PrinterInfo>
                    list.forEach { printers[it.id] = it }
                    null
                }
                "setPrintJobState" -> {
                    states += (args[1] as Int) to (args[2] as String?)
                    true
                }
                "setProgress" -> null.also { progress = args[1] as Float }
                "setStatus" -> null.also { status = args[1]?.toString() }
                "writePrintJobData" -> null.also {
                    ParcelFileDescriptor.AutoCloseOutputStream(args[0] as ParcelFileDescriptor).use { it.write(document.toByteArray()) }
                }
                "getPrintJobInfo", "getPrintJobInfos" -> null
                "equals" -> proxy === args[0]
                "hashCode" -> 1
                "toString" -> "client"
                else -> if (method.returnType == Boolean::class.java) false else null
            }
        }
        return Proxy.newProxyInstance(type.classLoader, arrayOf(type), handler)
    }

    private fun PrintJobInfo.set(name: String, value: Any?): PrintJobInfo = apply {
        PrintJobInfo::class.java.methods.first { it.name == name && it.parameterCount == 1 }.invoke(this, value)
    }

    private fun job(to: PrinterId?, size: MediaSize, dpi: Int, copies: Int): PrintJobInfo {
        val attributes = PrintAttributes.Builder().setMediaSize(size).setResolution(PrintAttributes.Resolution("r", "r", dpi, dpi))
            .setMinMargins(PrintAttributes.Margins.NO_MARGINS).setColorMode(PrintAttributes.COLOR_MODE_MONOCHROME).build()
        return PrintJobInfo::class.java.getConstructor().newInstance()
            .set("setId", PrintJobId::class.java.getConstructor().newInstance())
            .set("setLabel", "報告.docx").set("setPrinterId", to).set("setAttributes", attributes).set("setCopies", copies)
            .set("setDocumentInfo", PrintDocumentInfo.Builder("報告.pdf").build())
            .set("setState", PrintJobInfo.STATE_QUEUED)
    }

    private fun waitFor(what: () -> Boolean) {
        val end = System.currentTimeMillis() + 10_000
        while (!what() && System.currentTimeMillis() < end) { shadowOf(Looper.getMainLooper()).idle(); Thread.sleep(5) }
        assertTrue(what())
    }

    private fun news(state: String, text: String, progress: Double?) {
        val key = asked.last { it.first == "print" }.second.getString("key")
        Bridge.tell("systemJob", JSONObject().put("key", key).put("state", state).put("text", text).put("progress", progress ?: JSONObject.NULL).toString())
        shadowOf(Looper.getMainLooper()).idle()
    }

    private fun startPrinting(info: PrintJobInfo = job(service.generatePrinterId("SN123"), MediaSize.JIS_B5.asLandscape(), 1200, 3)): JSONObject {
        send("onPrintJobQueued", info)
        waitFor { asked.any { it.first == "print" } }
        return asked.last { it.first == "print" }.second
    }

    @Test
    fun androidListsTheServiceWithOurNameAndIcon() {
        @Suppress("DEPRECATION")
        val found = app.packageManager.queryIntentServices(Intent("android.printservice.PrintService"), android.content.pm.PackageManager.GET_META_DATA).single()
        assertEquals("android.permission.BIND_PRINT_SERVICE", found.serviceInfo.permission)
        assertTrue(found.serviceInfo.exported)
        assertEquals(0, found.serviceInfo.labelRes)
        // read by the framework's own parser, the one the print settings use
        val info = Class.forName("android.printservice.PrintServiceInfo")
            .getMethod("create", android.content.Context::class.java, android.content.pm.ResolveInfo::class.java).invoke(null, app, found)
        fun name(getter: String) = info.javaClass.getMethod(getter).invoke(info)
        assertEquals("tw.swiftprint.app.MainActivity", name("getAddPrintersActivityName"))
        assertEquals("tw.swiftprint.app.MainActivity", name("getSettingsActivityName"))
    }

    @Test
    fun theSavedPrinterIsThereAtOnce() {
        send("createPrinterDiscoverySession")
        send("startPrinterDiscovery", null)
        val shown = printers.values.single()
        assertEquals("Brother DCP-1610W" to PrinterInfo.STATUS_IDLE, shown.name to shown.status)
        // the same in every process, or Android could not remember it
        assertEquals("SN123", shown.id.localId)
        assertEquals(ComponentName(app, SwiftPrintService::class.java), shown.id.javaClass.getMethod("getServiceName").invoke(shown.id))
        val can = shown.capabilities!!
        assertEquals(
            listOf(MediaSize.ISO_A4, MediaSize.ISO_A5, MediaSize.ISO_A6, MediaSize.JIS_B5, MediaSize.NA_LETTER, MediaSize.NA_LEGAL),
            can.mediaSizes,
        )
        assertEquals(MediaSize.ISO_A4, can.defaults.mediaSize)
        assertEquals(listOf(600, 1200), can.resolutions.map { it.horizontalDpi })
        assertEquals(600, can.defaults.resolution!!.horizontalDpi)
        assertEquals(PrintAttributes.COLOR_MODE_MONOCHROME, can.colorModes)
        assertEquals(1, shadowOf(app.getSystemService(WifiManager::class.java)).activeLockCount)

        // the search finds another one, and more about ours
        Bridge.tell("printer", printer("MAC9", "Brother HL-1210W", "192.168.1.20").toString())
        send("startPrinterStateTracking", shown.id)
        assertEquals("SN123", asked.single { it.first == "look" }.second.getString("id"))
        Bridge.tell("printer", printer("SN123", "Brother DCP-1610W", "沒有紙了").toString())
        shadowOf(Looper.getMainLooper()).idle()
        assertEquals(2, printers.size)
        assertEquals("沒有紙了", printers[shown.id]!!.description)

        send("stopPrinterDiscovery")
        send("destroyPrinterDiscoverySession")
        assertEquals(listOf(true, false), asked.filter { it.first == "discover" }.map { it.second.getBoolean("on") })
        assertEquals(0, shadowOf(app.getSystemService(WifiManager::class.java)).activeLockCount)
        Bridge.tell("printer", printer("LATE", "too late", "").toString())
        shadowOf(Looper.getMainLooper()).idle()
        assertEquals(2, printers.size)
    }

    @Test
    fun withoutASavedPrinterTheSearchFillsTheList() {
        saved = null
        send("createPrinterDiscoverySession")
        send("startPrinterDiscovery", ArrayList<PrinterId>())
        assertTrue(printers.isEmpty())
        Bridge.tell("printer", printer("SN123", "Brother DCP-1610W", "192.168.1.9").toString())
        shadowOf(Looper.getMainLooper()).idle()
        assertEquals(1, printers.size)
    }

    @Test
    fun printsAndTellsHowItGoes() {
        val request = startPrinting()
        assertEquals(PrintJobInfo.STATE_STARTED, states.single().first)
        assertEquals(listOf("SN123", "報告.docx", "b5", "fine"), listOf("printer", "title", "paper", "quality").map { request.getString(it) })
        assertEquals(3, request.getInt("copies"))
        val file = File(request.getString("path"))
        assertEquals(document, file.readText())
        assertTrue(ShadowPowerManager.getLatestWakeLock().isHeld)

        news("running", "正在傳送到印表機", 0.4)
        assertEquals("正在傳送到印表機", status)
        assertEquals(0.4f, progress)
        news("blocked", "沒有紙了。把紙放進前方紙匣。", 0.4)
        assertEquals(PrintJobInfo.STATE_BLOCKED to "沒有紙了。把紙放進前方紙匣。", states.last())
        news("running", "正在傳送到印表機", 0.6)
        assertEquals(PrintJobInfo.STATE_STARTED, states.last().first)
        news("blocked", "沒有紙了。", 0.9)
        news("done", "", 1.0)
        assertEquals(listOf(PrintJobInfo.STATE_STARTED, PrintJobInfo.STATE_COMPLETED), states.takeLast(2).map { it.first })
        assertFalse(file.exists())
        assertFalse(ShadowPowerManager.getLatestWakeLock().isHeld)
        // Android shows its jobs itself
        assertTrue(shadowOf(app.getSystemService(NotificationManager::class.java)).allNotifications.isEmpty())
    }

    @Test
    fun failuresAndRefusals() {
        startPrinting(job(service.generatePrinterId("SN123"), MediaSize.UNKNOWN_PORTRAIT, 600, 1)).let {
            assertEquals(listOf("a4", "normal"), listOf(it.getString("paper"), it.getString("quality")))
            assertEquals(1, it.getInt("copies"))
        }
        news("failed", "連不到印表機。請確認電源。", null)
        assertEquals(PrintJobInfo.STATE_FAILED to "連不到印表機。請確認電源。", states.last())

        asked.clear()
        refusal = "連不到印表機。"
        startPrinting()
        waitFor { states.last() == PrintJobInfo.STATE_FAILED to "連不到印表機。" }
        assertFalse(ShadowPowerManager.getLatestWakeLock().isHeld)
    }

    @Test
    fun cancelling() {
        val info = job(service.generatePrinterId("SN123"), MediaSize.ISO_A4, 600, 1)
        val key = startPrinting(info).getString("key")
        send("requestCancelPrintJob", info)
        assertEquals(key, asked.single { it.first == "cancel" }.second.getString("key"))
        assertEquals(PrintJobInfo.STATE_STARTED, states.last().first)
        news("cancelled", "", null)
        assertEquals(PrintJobInfo.STATE_CANCELED, states.last().first)
        // one that we know nothing about
        send("requestCancelPrintJob", job(service.generatePrinterId("SN123"), MediaSize.ISO_A4, 600, 1))
        assertEquals(PrintJobInfo.STATE_CANCELED, states.last().first)
        assertEquals(1, asked.count { it.first == "cancel" })
    }

    @Test
    fun tellsRustWhileAndroidNeedsUs() {
        assertEquals(true, asked.first { it.first == "connected" }.second.getBoolean("on"))
        send("setClient", null)
        assertEquals(false, asked.last { it.first == "connected" }.second.getBoolean("on"))
    }

    @Test
    fun knowsWhetherItIsSwitchedOn() {
        shadowOf(app.packageManager).setSystemFeature("android.software.print", true)
        if (android.os.Build.VERSION.SDK_INT >= 33) return // there the framework answers
        val own = ComponentName(app, SwiftPrintService::class.java)
        Settings.Secure.putString(app.contentResolver, "disabled_print_services", "a.b/a.b.C")
        assertTrue(DevicePlugin.printServiceEnabled(app)!!)
        Settings.Secure.putString(app.contentResolver, "disabled_print_services", "a.b/.C:${own.flattenToString()}")
        assertFalse(DevicePlugin.printServiceEnabled(app)!!)
    }
}
