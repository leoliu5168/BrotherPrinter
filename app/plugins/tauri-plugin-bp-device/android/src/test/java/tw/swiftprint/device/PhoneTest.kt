package tw.swiftprint.device

import android.Manifest
import android.app.Activity
import android.app.Application
import android.app.Notification
import android.app.NotificationManager
import android.content.*
import android.database.Cursor
import android.database.MatrixCursor
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.location.LocationManager
import android.net.*
import android.net.wifi.WifiInfo
import android.net.wifi.WifiManager
import android.os.Bundle
import android.os.Environment
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.provider.Settings
import android.view.View
import android.view.WindowManager
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.test.core.app.ApplicationProvider
import app.tauri.plugin.Channel
import app.tauri.plugin.Invoke
import app.tauri.plugin.PluginManager
import com.fasterxml.jackson.databind.ObjectMapper
import java.io.File
import java.time.Duration
import java.util.concurrent.CopyOnWriteArrayList
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.android.controller.ServiceController
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowNetwork
import org.robolectric.shadows.ShadowNetworkCapabilities
import org.robolectric.shadows.ShadowPowerManager
import tw.swiftprint.app.MainActivity

/** Another app with documents. The name and type it reports are in the address. */
class Docs : ContentProvider() {
    override fun onCreate() = true
    override fun query(u: Uri, p: Array<String>?, s: String?, a: Array<String>?, o: String?): Cursor =
        MatrixCursor(arrayOf(OpenableColumns.DISPLAY_NAME)).apply { addRow(arrayOf(u.getQueryParameter("name"))) }
    override fun getType(u: Uri) = u.getQueryParameter("type")
    override fun insert(u: Uri, v: ContentValues?): Uri? = null
    override fun delete(u: Uri, s: String?, a: Array<String>?) = 0
    override fun update(u: Uri, v: ContentValues?, s: String?, a: Array<String>?) = 0
    override fun openFile(u: Uri, mode: String): ParcelFileDescriptor {
        if (u.path == "/gone") throw java.io.FileNotFoundException("gone")
        val f = File(context!!.filesDir, "src"); f.writeText("content of ${u.path}")
        return ParcelFileDescriptor.open(f, ParcelFileDescriptor.MODE_READ_ONLY)
    }
}

/** Android's own list of files. Says that the name was taken; fails for every second file when "full" exists. */
class Media : ContentProvider() {
    companion object { val rows = LinkedHashMap<Int, ContentValues>(); val log = ArrayList<String>() }
    private fun file(u: Uri) = File(context!!.filesDir, "media-${ContentUris.parseId(u)}")
    override fun onCreate() = true
    override fun query(u: Uri, p: Array<String>?, s: String?, a: Array<String>?, o: String?): Cursor =
        MatrixCursor(arrayOf("_display_name")).apply { addRow(arrayOf(rows[ContentUris.parseId(u).toInt()]!!.getAsString("_display_name").replace(".pdf", " (1).pdf"))) }
    override fun getType(u: Uri): String? = null
    override fun insert(u: Uri, v: ContentValues?): Uri { rows[rows.size + 1] = ContentValues(v); log += "insert $u $v"; return ContentUris.withAppendedId(u, rows.size.toLong()) }
    override fun delete(u: Uri, s: String?, a: Array<String>?): Int { log += "delete"; return 1 }
    override fun update(u: Uri, v: ContentValues?, s: String?, a: Array<String>?): Int { log += "update $v"; return 1 }
    override fun openFile(u: Uri, mode: String): ParcelFileDescriptor {
        if (File(context!!.filesDir, "full").exists() && ContentUris.parseId(u) % 2 == 0L) throw java.io.FileNotFoundException("disk full")
        return ParcelFileDescriptor.open(file(u), ParcelFileDescriptor.MODE_WRITE_ONLY or ParcelFileDescriptor.MODE_CREATE)
    }
}

/**
 * The plugin on real Android framework code, without a phone. In app/src-tauri/gen/android:
 * ./gradlew :tauri-plugin-bp-device:testDebugUnitTest
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PhoneTest {
    private val app = ApplicationProvider.getApplicationContext<Application>()
    private val events = CopyOnWriteArrayList<JSONObject>()
    private lateinit var plugin: DevicePlugin
    private lateinit var controller: ActivityController<MainActivity>
    private val pdf = "application/pdf"

    private fun doc(path: String, name: String, type: String?) =
        Uri.Builder().scheme("content").authority("other.docs").path(path).appendQueryParameter("name", name)
            .apply { if (type != null) appendQueryParameter("type", type) }.build()

    @Before
    fun setUp() {
        PluginManager.activity = null
        // On a phone these live and die with the process; here all tests share one.
        fun reset(of: Any, field: String, value: Any?) = of.javaClass.getDeclaredField(field).apply { isAccessible = true }.set(of, value)
        reset(Events, "channel", null)
        reset(Incoming, "started", false)
        reset(SystemBars, "chosen", null)
        reset(MainScreen, "visible", false)
        reset(Jobs, "current", null)
        reset(Phone, "multicast", null)
        reset(Phone, "radio", null)
        reset(Phone, "processor", null)
        JobService::class.java.getDeclaredField("running").apply { isAccessible = true }.set(null, null)
        MainScreen.onVisible = null
        MainScreen.keepAwake(false)
        Media.rows.clear(); Media.log.clear()
        Robolectric.buildContentProvider(Docs::class.java).create("other.docs")
        Robolectric.buildContentProvider(Media::class.java).create("media")
        @Suppress("DEPRECATION")
        val declared = app.packageManager.resolveContentProvider(SharedFiles.authority(app.packageName), android.content.pm.PackageManager.GET_META_DATA)!!
        Robolectric.buildContentProvider(SharedFiles::class.java).create(declared)
    }

    private fun open(intent: Intent = Intent(Intent.ACTION_MAIN), state: Bundle? = null) {
        controller = Robolectric.buildActivity(MainActivity::class.java, intent)
        if (state == null) controller.setup() else controller.create(state).start().resume().visible()
        plugin = DevicePlugin(controller.get())
        PluginManager.load(null, "bp-device", plugin, "null")
        take() // answers once earlier work is done
    }

    private fun listen() = Events.watch(Channel(1, { events += JSONObject(it) }, ObjectMapper()))

    private fun start(command: String, args: String = "null"): () -> Pair<Boolean, String>? {
        var answer: Pair<Boolean, String>? = null
        plugin.handle!!.invoke(Invoke(1, command, 0, 1, { which, data -> answer = (which == 0L) to data }, args, ObjectMapper()))
        return { answer }
    }

    private fun wait(answer: () -> Pair<Boolean, String>?): Pair<Boolean, String> {
        val end = System.currentTimeMillis() + 10_000
        while (answer() == null && System.currentTimeMillis() < end) { shadowOf(Looper.getMainLooper()).idle(); Thread.sleep(5) }
        return answer() ?: throw AssertionError("no answer")
    }
    private fun call(command: String, args: String = "null") = wait(start(command, args))

    /** As Rust does it, without an activity. */
    private fun tell(command: String, args: String) {
        Bridge.tell(command, args)
        shadowOf(Looper.getMainLooper()).idle()
    }

    /** What the start of the app brought in. */
    private var first: List<String>? = null

    private fun take(): List<String> {
        val (ok, json) = call("takeIncoming"); assertTrue(ok)
        val a = JSONObject(json).getJSONArray("paths")
        return (0 until a.length()).map { a.getString(it) }.also { if (first == null) first = it }
    }
    private fun event(n: Int): JSONObject {
        val end = System.currentTimeMillis() + 10_000
        while (events.size <= n && System.currentTimeMillis() < end) Thread.sleep(5)
        return events[n]
    }

    @Test @Config(sdk = [28, 36])
    fun coldStartAndWarmStart() {
        open(Intent(Intent.ACTION_SEND).setType(pdf).putExtra(Intent.EXTRA_STREAM, doc("/1", "../報告", pdf)))
        val path = File(first!!.single())
        assertEquals("報告.pdf", path.name)
        assertEquals("content of /1", path.readText())
        assertTrue(path.path.startsWith(File(app.cacheDir, "incoming").path + "/"))

        listen()
        controller.newIntent(Intent(Intent.ACTION_SEND_MULTIPLE).setType("image/*")
            .putParcelableArrayListExtra(Intent.EXTRA_STREAM, arrayListOf(doc("/2", "a.png", "image/png"), doc("/3", "a.png", "image/png"))))
        val got = event(0)
        assertEquals("incoming", got.getString("event"))
        assertEquals(2, got.getJSONArray("paths").length())
        assertNotEquals(got.getJSONArray("paths").getString(0), got.getJSONArray("paths").getString(1))
        controller.newIntent(Intent(Intent.ACTION_VIEW).setDataAndType(doc("/4", "x.docx", null), pdf))
        assertTrue(event(1).getJSONArray("paths").getString(0).endsWith("/x.docx"))

        // recreated: nothing is taken a second time
        controller.recreate()
        assertEquals(emptyList<String>(), take())
        Thread.sleep(100)
        assertEquals(2, events.size)
        // and the new activity still listens
        controller.newIntent(Intent(Intent.ACTION_VIEW).setDataAndType(doc("/5", "y.pdf", pdf), pdf))
        assertTrue(event(2).getJSONArray("paths").getString(0).endsWith("/y.pdf"))
    }

    @Test @Config(sdk = [36])
    fun oldIntentsAndForeignTricks() {
        val send = Intent(Intent.ACTION_SEND).setType(pdf).putExtra(Intent.EXTRA_STREAM, doc("/1", "a.pdf", pdf))
        open(Intent(send).addFlags(Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY))
        assertEquals(emptyList<String>(), first)
        for (uri in listOf(Uri.parse("file:///data/data/x/y.pdf"), Uri.parse("content://${SharedFiles.authority(app.packageName)}/cache/secret"))) {
            controller.newIntent(Intent(Intent.ACTION_SEND).setType(pdf).putExtra(Intent.EXTRA_STREAM, uri))
        }
        controller.newIntent(Intent(Intent.ACTION_SEND_MULTIPLE).setType(pdf).putExtra(Intent.EXTRA_STREAM, "no list"))
        controller.newIntent(Intent("something.else"))
        controller.newIntent(Intent())
        assertEquals(emptyList<String>(), take())
        // one of two cannot be read: the other one arrives, and the user is told
        controller.newIntent(Intent(Intent.ACTION_SEND_MULTIPLE).setType(pdf)
            .putParcelableArrayListExtra(Intent.EXTRA_STREAM, arrayListOf(doc("/gone", "g.pdf", pdf), doc("/7", "h.pdf", pdf))))
        assertTrue(take().single().endsWith("/h.pdf"))
        shadowOf(Looper.getMainLooper()).idle()
        assertEquals("有 1 個檔案讀不到，請先存到手機再試", org.robolectric.shadows.ShadowToast.getTextOfLatestToast())
        controller.newIntent(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_SUBJECT, "買菜: 清單").putExtra(Intent.EXTRA_TEXT, "蔥\n蒜"))
        val text = File(take().single())
        assertEquals("買菜_ 清單.txt" to "蔥\n蒜", text.name to text.readText())
    }

    @Test @Config(sdk = [36])
    fun leftoversAreRemoved() {
        val old = File(app.cacheDir, "incoming/abcdef-1/x.pdf"); old.parentFile!!.mkdirs(); old.writeText("x")
        open()
        assertFalse(old.parentFile!!.exists())
    }

    @Test @Config(sdk = [29, 36])
    fun saveToMediaStore() {
        open()
        val a = File(app.cacheDir, "掃描.pdf").apply { writeText("pdf") }
        val b = File(app.cacheDir, "掃描-2.jpg").apply { writeText("jpg") }
        assertEquals(true to """{"place":"下載\/SwiftPrint\/掃描 (1).pdf"}""", call("saveToDownloads", JSONObject().put("paths", org.json.JSONArray(listOf(a.path))).toString()))
        assertEquals("Download/SwiftPrint", Media.rows[1]!!.getAsString("relative_path"))
        assertEquals("application/pdf", Media.rows[1]!!.getAsString("mime_type"))
        assertEquals("pdf", File(app.filesDir, "media-1").readText())
        assertTrue(Media.log.last().contains("is_pending=0"))
        assertEquals("下載/SwiftPrint（2 個檔案）", JSONObject(call("saveToDownloads", JSONObject().put("paths", org.json.JSONArray(listOf(a.path, b.path))).toString()).second).getString("place"))
        File(app.filesDir, "full").writeText("")
        Media.log.clear(); Media.rows.clear()
        val (ok, json) = call("saveToDownloads", JSONObject().put("paths", org.json.JSONArray(listOf(a.path, b.path))).toString())
        assertFalse(ok)
        assertEquals("fileAccess", JSONObject(json).getString("code"))
        assertEquals(2, Media.log.count { it == "delete" })
        assertEquals("fileAccess", JSONObject(call("saveToDownloads", """{"paths":["/nowhere"]}""").second).getString("code"))
    }

    @Test @Config(sdk = [28])
    fun saveOnOldPhones() {
        open()
        val a = File(app.cacheDir, "a.pdf").apply { writeText("1") }
        val args = JSONObject().put("paths", org.json.JSONArray(listOf(a.path))).toString()
        val refused = start("saveToDownloads", args)
        shadowOf(Looper.getMainLooper()).idle()
        val asked = shadowOf(controller.get()).lastRequestedPermission
        controller.get().onRequestPermissionsResult(asked.requestCode, asked.requestedPermissions, intArrayOf(-1))
        wait(refused).let { (ok, json) -> assertFalse(ok); assertEquals("fileAccess", JSONObject(json).getString("code")) }
        shadowOf(app).grantPermissions(Manifest.permission.WRITE_EXTERNAL_STORAGE)
        assertEquals(true to """{"place":"下載\/SwiftPrint\/a.pdf"}""", call("saveToDownloads", args))
        assertEquals(true to """{"place":"下載\/SwiftPrint\/a (1).pdf"}""", call("saveToDownloads", args))
        val folder = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), "SwiftPrint")
        assertEquals(listOf("a (1).pdf", "a.pdf"), folder.list()!!.sorted())
    }

    @Test @Config(sdk = [28, 36])
    fun share() {
        open()
        val a = File(app.cacheDir, "work/exports/1/掃描-1.jpg").apply { parentFile!!.mkdirs(); writeText("one") }
        val b = File(app.cacheDir, "work/exports/1/掃描-2.jpg").apply { writeText("two") }
        assertEquals(true to "null", call("share", JSONObject().put("paths", org.json.JSONArray(listOf(a.path, b.path))).toString()))
        val sheet = shadowOf(controller.get()).nextStartedActivity
        assertEquals(Intent.ACTION_CHOOSER, sheet.action)
        @Suppress("DEPRECATION") val send = sheet.getParcelableExtra<Intent>(Intent.EXTRA_INTENT)!!
        assertEquals(Intent.ACTION_SEND_MULTIPLE to "image/jpeg", send.action to send.type)
        @Suppress("DEPRECATION") val uris = send.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)!!
        assertEquals(listOf("one", "two"), uris.map { app.contentResolver.openInputStream(it)!!.use { s -> s.reader().readText() } })
        assertEquals(2, send.clipData!!.itemCount)
        assertNotEquals(0, send.flags and Intent.FLAG_GRANT_READ_URI_PERMISSION)
        assertNotEquals(0, sheet.flags and Intent.FLAG_GRANT_READ_URI_PERMISSION)
        assertEquals("fileAccess", JSONObject(call("share", """{"paths":["/etc/hosts"]}""").second).getString("code"))
    }

    @Test @Config(sdk = [28, 36])
    fun pick() {
        open()
        val abandoned = start("pickFiles")
        val cancelled = start("pickFiles")
        assertEquals("""{"paths":[]}""", wait(abandoned).second)
        val chooser = shadowOf(controller.get()).nextStartedActivityForResult
        assertEquals(Intent.ACTION_OPEN_DOCUMENT, chooser.intent.action)
        assertTrue(chooser.intent.getBooleanExtra(Intent.EXTRA_ALLOW_MULTIPLE, false))
        shadowOf(controller.get()).receiveResult(shadowOf(controller.get()).nextStartedActivityForResult.intent, Activity.RESULT_CANCELED, null)
        assertEquals(true to """{"paths":[]}""", wait(cancelled))

        val picked = start("pickFiles")
        val result = Intent().apply { clipData = ClipData.newRawUri("x", doc("/1", "a.pdf", pdf)).apply { addItem(ClipData.Item(doc("/2", "照片", "image/jpeg"))) } }
        shadowOf(controller.get()).receiveResult(shadowOf(controller.get()).nextStartedActivityForResult.intent, Activity.RESULT_OK, result)
        val paths = JSONObject(wait(picked).second).getJSONArray("paths")
        assertEquals(listOf("a.pdf", "照片.jpg"), (0 until 2).map { File(paths.getString(it)).name })

        val broken = start("pickFiles")
        shadowOf(controller.get()).receiveResult(shadowOf(controller.get()).nextStartedActivityForResult.intent, Activity.RESULT_OK, Intent().setData(doc("/gone", "a.pdf", pdf)))
        assertEquals("fileAccess", JSONObject(wait(broken).second).getString("code"))
    }

    @Test @Config(sdk = [26, 29, 36], qualifiers = "w400dp-h800dp-port-notnight-mdpi")
    fun systemBars() {
        open()
        val activity = controller.get()
        val page = View(activity)
        activity.setContentView(page)
        tell("setDark", """{"dark":false}""")
        shadowOf(Looper.getMainLooper()).idle()
        val parent = page.parent as View
        assertEquals(android.R.id.content, parent.id)
        fun insets(keyboard: Int) = WindowInsetsCompat.Builder()
            .setInsets(WindowInsetsCompat.Type.statusBars(), Insets.of(0, 30, 0, 0))
            .setInsets(WindowInsetsCompat.Type.navigationBars(), Insets.of(0, 0, 0, 48))
            .setInsets(WindowInsetsCompat.Type.ime(), Insets.of(0, 0, 0, keyboard)).build()
        val left = ViewCompat.dispatchApplyWindowInsets(parent, insets(0))
        assertTrue(left.isConsumed)
        assertEquals(listOf(0, 30, 0, 48), listOf(parent.paddingLeft, parent.paddingTop, parent.paddingRight, parent.paddingBottom))
        fun colours(w: Int, h: Int, vararg at: Pair<Int, Int>): List<String> {
            parent.measure(View.MeasureSpec.makeMeasureSpec(w, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(h, View.MeasureSpec.EXACTLY))
            parent.layout(0, 0, w, h)
            val bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
            parent.background.setBounds(0, 0, w, h)
            parent.background.draw(Canvas(bitmap))
            return at.map { (x, y) -> String.format("%06X", bitmap.getPixel(x, y) and 0xFFFFFF) }
        }
        assertEquals(listOf("F6F7F6", "F6F7F6", "1E2223"), colours(400, 800, 200 to 10, 200 to 740, 200 to 790))
        assertEquals(30 to 800 - 48, page.top to page.bottom)
        // wide: a rail at the left instead of tabs at the bottom
        assertEquals(listOf("F6F7F6", "1E2223", "1E2223", "F6F7F6"), colours(900, 400, 40 to 10, 40 to 200, 80 to 390, 500 to 390))
        tell("setDark", """{"dark":true}""")
        ViewCompat.dispatchApplyWindowInsets(parent, insets(0))
        assertEquals(listOf("1D2223", "0F1213"), colours(400, 800, 200 to 10, 200 to 790))
        if (android.os.Build.VERSION.SDK_INT >= 30) {
            ViewCompat.dispatchApplyWindowInsets(parent, insets(300))
            assertEquals(300, parent.paddingBottom)
        }
        assertEquals(Color.TRANSPARENT, @Suppress("DEPRECATION") activity.window.navigationBarColor)
    }

    @Test @Config(sdk = [36])
    fun screenAndVisibility() {
        open(); listen()
        tell("keepScreenOn", """{"on":true}""")
        fun awake() = controller.get().window.attributes.flags and WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON != 0
        assertTrue(awake())
        controller.pause()
        controller.stop()
        assertEquals("""{"event":"visible","visible":false}""", event(0).toString())
        controller.restart().start().resume()
        assertEquals("""{"event":"visible","visible":true}""", event(1).toString())
        controller.recreate()
        assertTrue(awake())
        assertEquals(2, events.size)
        tell("keepScreenOn", """{"on":false}""")
        assertFalse(awake())
        for (on in listOf(true, true, false, false)) tell("setMulticast", """{"on":$on}""")
        call("openWifiSettings")
        assertEquals(Settings.ACTION_WIFI_SETTINGS, shadowOf(controller.get()).nextStartedActivity.action)
    }

    private val notifications get() = shadowOf(app.getSystemService(NotificationManager::class.java))
    private fun job(title: String, progress: Int?) = """{"job":{"id":"job-3","title":"$title","text":"正在傳送","progress":$progress}}"""
    private fun shown(n: Notification) = listOf(Notification.EXTRA_TITLE, Notification.EXTRA_TEXT).map { n.extras.getCharSequence(it).toString() }

    /** What Android does when a service is started. */
    private fun runService(): ServiceController<JobService> {
        val intent = shadowOf(app).nextStartedService
        assertEquals(JobService::class.java.name, intent.component!!.className)
        return Robolectric.buildService(JobService::class.java, intent).create().startCommand(0, 1)
    }

    @Test @Config(sdk = [26, 29, 36])
    fun jobsGoOnWithoutTheApp() {
        open(); listen()
        tell("job", job("正在列印 報告.docx", null))
        val service = runService()
        val shadow = shadowOf(service.get())
        val first = shadow.lastForegroundNotification
        assertEquals(listOf("正在列印 報告.docx", "正在傳送"), shown(first))
        assertTrue(first.extras.getBoolean(Notification.EXTRA_PROGRESS_INDETERMINATE))
        assertEquals("取消", first.actions.single().title)
        if (android.os.Build.VERSION.SDK_INT >= 29) assertEquals(16, service.get().foregroundServiceType)
        assertTrue(ShadowPowerManager.getLatestWakeLock().isHeld)
        assertEquals(1, shadowOf(app.getSystemService(WifiManager::class.java)).activeLockCount)

        tell("job", job("正在列印 報告.docx", 40))
        assertEquals(40, notifications.getNotification(Jobs.RUNNING_ID).extras.getInt(Notification.EXTRA_PROGRESS))
        assertNull(shadowOf(app).nextStartedService)

        // the button
        service.get().onStartCommand(shadowOf(first.actions.single().actionIntent).savedIntent, 0, 2)
        assertEquals("""{"event":"cancelJob","id":"job-3"}""", event(0).toString())
        assertFalse(shadow.isStoppedBySelf)

        // the user leaves for good; everything still arrives
        controller.pause().stop().destroy()
        assertNull(MainScreen.activity)
        tell("keepScreenOn", """{"on":false}""")
        tell("setMulticast", """{"on":false}""")
        tell("job", """{"job":null}""")
        assertTrue(shadow.isStoppedBySelf)
        assertTrue(shadow.isForegroundStopped)
        assertFalse(ShadowPowerManager.getLatestWakeLock().isHeld)
        assertEquals(0, shadowOf(app.getSystemService(WifiManager::class.java)).activeLockCount)
        tell("jobEnded", """{"id":"job-3","title":"列印完成","text":"報告.docx"}""")
        assertEquals(listOf("列印完成", "報告.docx"), shown(notifications.allNotifications.single { it.channelId == "ended" }))

        // the app is opened again: a new activity in the same process
        open()
        assertTrue(notifications.allNotifications.none { it.channelId == "ended" })
        tell("jobEnded", """{"id":"job-4","title":"掃描完成","text":""}""")
        assertTrue(notifications.allNotifications.none { it.channelId == "ended" })
    }

    @Test @Config(sdk = [36])
    fun aJobThatIsOverAtOnce() {
        open()
        tell("job", job("正在影印", null))
        tell("job", """{"job":null}""")
        // Android starts the service only now, and insists that it comes forward
        val service = runService()
        assertEquals(Jobs.RUNNING_ID, shadowOf(service.get()).lastForegroundNotificationId)
        assertTrue(shadowOf(service.get()).isStoppedBySelf)
        assertNull(JobService.running)
        // the next job gets a service again
        tell("job", job("正在影印", null))
        assertFalse(shadowOf(runService().get()).isStoppedBySelf)
    }

    @Test @Config(sdk = [31, 36])
    fun aJobThatStartsInTheBackground() {
        open()
        controller.pause().stop()
        Phone.start(object : ContextWrapper(app) {
            override fun startForegroundService(service: Intent) = throw IllegalStateException("app is in background")
        })
        tell("job", job("正在列印 a.pdf", null))
        assertNull(JobService.running)
        Phone.start(app)
        controller.restart().start().resume()
        runService()
        assertNotNull(JobService.running)
    }

    @Test @Config(sdk = [28, 36])
    fun notificationsAreAskedForOnce() {
        open()
        tell("job", job("正在影印", null))
        val asked = shadowOf(controller.get()).lastRequestedPermission
        if (android.os.Build.VERSION.SDK_INT < 33) return assertNull(asked)
        assertEquals(listOf(Manifest.permission.POST_NOTIFICATIONS), asked.requestedPermissions.toList())
        controller.get().onRequestPermissionsResult(asked.requestCode, asked.requestedPermissions, intArrayOf(-1))
        tell("job", """{"job":null}""")
        controller.recreate()
        tell("job", job("正在影印", null))
        assertNull(shadowOf(controller.get()).lastRequestedPermission)
    }

    @Test @Config(sdk = [28, 36])
    fun backGoesBackInThePageOfAnyActivity() {
        for (round in 1..2) {
            open()
            var steps = 1
            val page = object : android.webkit.WebView(controller.get()) {
                override fun canGoBack() = steps > 0
                override fun goBack() { steps--; plugin.onWebViewHistoryChanged(this) }
            }
            controller.get().setContentView(page)
            assertNotEquals(0, shadowOf(page).backgroundColor)
            plugin.onWebViewHistoryChanged(page)
            controller.get().onBackPressedDispatcher.onBackPressed()
            assertEquals(0, steps)
            assertFalse(controller.get().isFinishing)
            controller.get().onBackPressedDispatcher.onBackPressed()
            assertTrue(controller.get().isFinishing)
            controller.pause().stop().destroy()
        }
    }

    @Test @Config(sdk = [31, 36])
    fun wifi() {
        val connectivity = app.getSystemService(ConnectivityManager::class.java)
        val location = app.getSystemService(LocationManager::class.java)
        shadowOf(location).setLocationEnabled(true)
        shadowOf(connectivity).clearAllNetworks()
        open(); listen()
        assertEquals("""{"needsPermission":false}""", call("wifi").second)

        val network = ShadowNetwork.newInstance(7)
        fun facts(ssid: String, rssi: Int): NetworkCapabilities {
            val info = WifiInfo.Builder().apply { if (!ssid.startsWith("<")) setSsid(ssid.toByteArray()) }.setRssi(rssi).build()
            shadowOf(info).setFrequency(5180)
            val caps = ShadowNetworkCapabilities.newInstance()
            shadowOf(caps).addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
            shadowOf(caps).setTransportInfo(info)
            return caps
        }
        val link = LinkProperties().apply {
            val add = LinkProperties::class.java.getMethod("addLinkAddress", LinkAddress::class.java)
            val make = LinkAddress::class.java.getConstructor(java.net.InetAddress::class.java, Int::class.java)
            add.invoke(this, make.newInstance(java.net.InetAddress.getByName("fe80::1"), 64))
            add.invoke(this, make.newInstance(java.net.InetAddress.getByName("192.168.1.7"), 24))
        }
        fun report(ssid: String, rssi: Int) = shadowOf(connectivity).networkCallbacks.toList().forEach {
            it.onAvailable(network); it.onCapabilitiesChanged(network, facts(ssid, rssi)); it.onLinkPropertiesChanged(network, link)
        }
        val main = shadowOf(Looper.getMainLooper())
        report("<unknown ssid>", -60)
        main.idleFor(Duration.ofSeconds(2))
        val hidden = event(events.size.coerceAtLeast(1) - 1)
        assertTrue(hidden.getJSONObject("wifi").getBoolean("needsPermission"))
        assertEquals("""{"signal":80,"band":"5 GHz","ip":"192.168.1.7","needsPermission":true}""", call("wifi").second)

        // the question, answered with yes
        val before = events.size
        val answer = start("requestWifiPermission")
        main.idle()
        val asked = shadowOf(controller.get()).lastRequestedPermission
        assertEquals(setOf(Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION), asked.requestedPermissions.toSet())
        shadowOf(app).grantPermissions(*asked.requestedPermissions)
        shadowOf(connectivity).addNetwork(network, connectivity.activeNetworkInfo)
        shadowOf(connectivity).setNetworkCapabilities(network, facts("x", -60))
        controller.get().onRequestPermissionsResult(asked.requestCode, asked.requestedPermissions, intArrayOf(0, 0))
        assertNull(answer())
        report("家裡", -60)
        assertEquals("""{"ssid":"家裡","signal":80,"band":"5 GHz","ip":"192.168.1.7","needsPermission":false}""", wait(answer).second)

        // only the signal changes: no news. Another name: news, once.
        report("家裡", -80); main.idleFor(Duration.ofSeconds(2)); Thread.sleep(50)
        assertEquals(before, events.size)
        report("樓上", -80); report("樓上", -81); main.idleFor(Duration.ofSeconds(2))
        assertEquals("樓上", event(before).getJSONObject("wifi").getString("ssid")); Thread.sleep(50)
        assertEquals(before + 1, events.size)

        // hidden for a moment although allowed: asks again instead of reporting that
        report("<unknown ssid>", -60); main.idleFor(Duration.ofMillis(600))
        report("<unknown ssid>", -60); main.idleFor(Duration.ofMillis(600)); report("樓上", -60)
        main.idleFor(Duration.ofSeconds(2)); Thread.sleep(50)
        assertEquals(before + 1, events.size)

        // the phone's location switch is off
        shadowOf(location).setLocationEnabled(false)
        val off = start("requestWifiPermission"); main.idle()
        assertEquals(Settings.ACTION_LOCATION_SOURCE_SETTINGS, shadowOf(controller.get()).peekNextStartedActivityForResult().intent.action)
        shadowOf(location).setLocationEnabled(true)
        shadowOf(controller.get()).receiveResult(shadowOf(controller.get()).nextStartedActivityForResult.intent, Activity.RESULT_CANCELED, null)
        report("樓上", -60)
        assertTrue(wait(off).second.contains("樓上"))

        // a question that is open when the app leaves the screen still gets its answer
        val open = start("requestWifiPermission")
        controller.pause().stop()
        assertNotNull(wait(open))
        assertTrue(shadowOf(connectivity).networkCallbacks.isEmpty())
    }
}
