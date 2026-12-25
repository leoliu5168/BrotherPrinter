package tw.swiftprint.device

import android.app.Activity
import android.content.res.Configuration
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ColorFilter
import android.graphics.Paint
import android.graphics.PixelFormat
import android.graphics.drawable.Drawable
import android.os.Build
import android.view.View
import android.view.ViewGroup
import android.webkit.WebView
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import kotlin.math.max

/**
 * Android draws the app behind the status bar, the navigation bar and the camera. The page gets
 * the space that is left, and this paints the rest so that it looks like the page goes on there.
 */
internal object SystemBars {
    /** As chosen in the app; until then as the phone is set. */
    private var chosen: Boolean? = null
    private var edges = Insets.NONE

    fun setDark(dark: Boolean) {
        chosen = dark
        MainScreen.activity?.let(::paint)
    }

    /** The page's parent exists before the page does, and keeps this when the page is replaced. */
    fun attach(activity: Activity) {
        val parent = activity.findViewById<ViewGroup>(android.R.id.content)
        if (parent.background is Backdrop) return
        parent.background = Backdrop()
        ViewCompat.setOnApplyWindowInsetsListener(parent) { view, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
            val keyboard = insets.getInsets(WindowInsetsCompat.Type.ime())
            edges = Insets.of(bars.left, bars.top, bars.right, max(bars.bottom, keyboard.bottom))
            view.setPadding(edges.left, edges.top, edges.right, edges.bottom)
            paint(activity)
            // Used up. Otherwise the page would make room for the keyboard a second time.
            WindowInsetsCompat.CONSUMED
        }
        parent.addOnLayoutChangeListener { _, left, _, right, _, oldLeft, _, oldRight, _ ->
            if (right - left != oldRight - oldLeft) paint(activity)
        }
        parent.setOnHierarchyChangeListener(object : ViewGroup.OnHierarchyChangeListener {
            /** A page is white until it has loaded. */
            override fun onChildViewAdded(parent: View, child: View) {
                if (child is WebView) child.setBackgroundColor(if (isDark(activity)) BODY_DARK else BODY_LIGHT)
            }

            override fun onChildViewRemoved(parent: View, child: View) {}
        })
        ViewCompat.requestApplyInsets(parent)
        paint(activity)
    }

    private fun isDark(activity: Activity) = chosen
        ?: (activity.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES)

    private fun paint(activity: Activity) {
        val parent = activity.findViewById<View>(android.R.id.content)
        val backdrop = parent.background as? Backdrop ?: return
        val dark = isDark(activity)
        val density = activity.resources.displayMetrics.density
        val wide = parent.width - edges.left - edges.right >= WIDE * density
        backdrop.set(
            body = if (dark) BODY_DARK else BODY_LIGHT,
            panel = if (dark) PANEL_DARK else PANEL_LIGHT,
            edges = edges,
            rail = if (wide) (RAIL * density).toInt() else 0,
        )

        val window = activity.window
        val icons = WindowCompat.getInsetsController(window, window.decorView)
        icons.isAppearanceLightStatusBars = !dark
        // "Light" means dark icons. They lie on the dark tabs, except next to the rail.
        icons.isAppearanceLightNavigationBars = !dark && wide && edges.left == 0
        // Without these Android paints its own shade over ours.
        @Suppress("DEPRECATION")
        window.statusBarColor = Color.TRANSPARENT
        @Suppress("DEPRECATION")
        window.navigationBarColor = Color.TRANSPARENT
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            @Suppress("DEPRECATION")
            window.isStatusBarContrastEnforced = false
            window.isNavigationBarContrastEnforced = false
        }
    }

    // From app/ui/src/styles/tokens.css: --body, --panel, --rail, and the width where the tabs at
    // the bottom become a rail at the left.
    private val BODY_LIGHT = Color.parseColor("#F6F7F6")
    private val BODY_DARK = Color.parseColor("#1D2223")
    private val PANEL_LIGHT = Color.parseColor("#1E2223")
    private val PANEL_DARK = Color.parseColor("#0F1213")
    private const val RAIL = 88
    private const val WIDE = 720
}

/** The colour of the page, and that of the navigation where the navigation touches the edge. */
private class Backdrop : Drawable() {
    private val body = Paint()
    private val panel = Paint()
    private var edges = Insets.NONE
    private var rail = 0

    fun set(body: Int, panel: Int, edges: Insets, rail: Int) {
        this.body.color = body
        this.panel.color = panel
        this.edges = edges
        this.rail = rail
        invalidateSelf()
    }

    override fun draw(canvas: Canvas) {
        val left = bounds.left.toFloat()
        val right = bounds.right.toFloat()
        val bottom = bounds.bottom.toFloat()
        canvas.drawRect(bounds, body)
        if (rail == 0) {
            canvas.drawRect(left, bottom - edges.bottom, right, bottom, panel)
        } else {
            canvas.drawRect(left, bounds.top.toFloat() + edges.top, left + edges.left + rail, bottom, panel)
        }
    }

    override fun setAlpha(alpha: Int) {}
    override fun setColorFilter(filter: ColorFilter?) {}

    @Deprecated("Deprecated in Java")
    override fun getOpacity() = PixelFormat.OPAQUE
}
