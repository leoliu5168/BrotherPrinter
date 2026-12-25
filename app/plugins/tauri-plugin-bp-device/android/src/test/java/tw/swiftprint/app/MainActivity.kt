package tw.swiftprint.app

import android.content.Intent
import android.os.Bundle
import androidx.activity.enableEdgeToEdge
import androidx.appcompat.app.AppCompatActivity
import app.tauri.plugin.PluginManager

/** Like the generated one, without Rust. */
class MainActivity : AppCompatActivity() {
    override fun onCreate(state: Bundle?) {
        setTheme(com.google.android.material.R.style.Theme_Material3_DayNight_NoActionBar)
        enableEdgeToEdge()
        super.onCreate(state)
        PluginManager.onCreate(this)
    }
    override fun onNewIntent(intent: Intent) { super.onNewIntent(intent); PluginManager.onNewIntent(intent) }
    override fun onDestroy() { super.onDestroy(); PluginManager.onDestroy(this) }
}
