package com.weechatradio.app

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.core.content.ContextCompat
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import com.weechatradio.app.radio.Alerts
import com.weechatradio.app.radio.ListeningService
import com.weechatradio.app.radio.Station
import com.weechatradio.app.ui.App
import com.weechatradio.app.ui.theme.Look
import com.weechatradio.app.ui.theme.WeechatTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

fun hasBluetooth(context: Context) = Build.VERSION.SDK_INT < Build.VERSION_CODES.S ||
    ContextCompat.checkSelfPermission(context, Manifest.permission.BLUETOOTH_CONNECT) == PackageManager.PERMISSION_GRANTED

class MainActivity : ComponentActivity() {
    // Without it the radio cannot be reached; the Radio tab then says so. The link
    // tries again on its own, so a yes here works without a restart.
    private val askBluetooth = registerForActivityResult(ActivityResultContracts.RequestPermission()) {}

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val prefs = getSharedPreferences("settings", MODE_PRIVATE)
        // The app always runs the real station with the radio paired to this
        // phone (the sample radio is only for the screenshot tests).
        Station.useReal(this, true)
        opened(intent)
        // On the very first start setup asks for every permission on its first page.
        if (!hasBluetooth(this) && Station.radio.status.setUp) askBluetooth.launch(Manifest.permission.BLUETOOTH_CONNECT)
        setContent {
            val radio = Station.radio
            var look by remember { mutableStateOf(runCatching { Look.valueOf(prefs.getString("look", "")!!) }.getOrDefault(Look.Material)) }
            // Background listening (on by default) runs as a foreground service once setup is done.
            val s = radio.status
            val listen = s.setUp && s.listenInBackground && s.listening
            LaunchedEffect(listen) {
                if (listen) ListeningService.start(this@MainActivity) else ListeningService.stop(this@MainActivity)
            }
            // Website and GitHub copies look for a newer release now and every 6 hours.
            LaunchedEffect(Unit) {
                if (!AppUpdate.enabled(this@MainActivity)) return@LaunchedEffect
                AppUpdate.load(this@MainActivity)
                while (true) {
                    // No network or GitHub busy: try again next time.
                    withContext(Dispatchers.IO) { runCatching { AppUpdate.check() } }.onSuccess { AppUpdate.offer = it }
                    delay(AppUpdate.CHECK_EVERY_MS)
                }
            }
            // Material: dark first, light when the phone is in light mode. modem73 is always dark.
            WeechatTheme(look = look) {
                App(radio, look = look, onLook = { look = it; prefs.edit().putString("look", it.name).apply() })
            }
        }
    }

    // On screen: new lines in the open chat count as read and do not notify.
    override fun onStart() {
        super.onStart()
        Station.visible = true
    }

    override fun onStop() {
        Station.visible = false
        super.onStop()
    }

    /** A tapped message or mail notification brings the app back here. */
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        opened(intent)
    }

    private fun opened(intent: Intent?) {
        intent?.getStringExtra(Alerts.EXTRA_OPEN)?.let { Station.openRequest = it }
        // Once: turning the phone must not open it again.
        intent?.removeExtra(Alerts.EXTRA_OPEN)
    }
}
