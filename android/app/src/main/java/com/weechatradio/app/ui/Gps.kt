package com.weechatradio.app.ui

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.location.Location
import android.location.LocationListener
import android.location.LocationManager
import android.os.Build
import android.os.Bundle
import android.os.Looper
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.platform.LocalContext
import androidx.core.content.ContextCompat
import com.weechatradio.app.core.Core
import java.util.Locale

// "Use GPS" on the locator: the phone's position, once, turned into a
// 6-character Maidenhead locator by the core. The position itself is not kept.

private val LOCATION = arrayOf(Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION)

/**
 * Returns "find my locator": asks for location permission the first time,
 * then calls [onResult] with the locator (or null) and a line saying what
 * happened ("Finding your location…", the fix, or why there is none).
 */
@Composable
fun rememberGpsGrid(onResult: (grid: String?, words: String) -> Unit): () -> Unit {
    val context = LocalContext.current
    val result by rememberUpdatedState(onResult)
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { got ->
        if (got.values.any { it }) locateOnce(context) { g, w -> result(g, w) }
        else result(null, "Location permission was not given, so type the locator instead.")
    }
    return {
        val allowed = LOCATION.any { ContextCompat.checkSelfPermission(context, it) == PackageManager.PERMISSION_GRANTED }
        if (allowed) locateOnce(context) { g, w -> result(g, w) } else ask.launch(LOCATION)
    }
}

@SuppressLint("MissingPermission")
private fun locateOnce(context: Context, done: (String?, String) -> Unit) {
    val lm = context.getSystemService(LocationManager::class.java) ?: return done(null, "This phone has no location service.")
    val providers = runCatching { lm.getProviders(true) }.getOrDefault(emptyList())
    if (providers.isEmpty()) return done(null, "Location is off. Turn it on in the phone's quick settings, then try again.")
    fun answer(loc: Location?) {
        if (loc == null) return done(null, "No GPS fix yet. Try again outside or by a window.")
        val grid = Core.gridFromLocation(loc.latitude, loc.longitude) ?: return done(null, "Could not work out the locator.")
        done(grid, "From GPS: %.4f, %.4f (within %d m)".format(Locale.UK, loc.latitude, loc.longitude, loc.accuracy.toInt()))
    }
    // A fix from the last 10 minutes is good enough for a grid square.
    val recent = providers.mapNotNull { runCatching { lm.getLastKnownLocation(it) }.getOrNull() }
        .filter { System.currentTimeMillis() - it.time < 10 * 60_000 }
        .minByOrNull { it.accuracy }
    if (recent != null) return answer(recent)
    val provider = listOf(LocationManager.GPS_PROVIDER, LocationManager.NETWORK_PROVIDER, "fused").firstOrNull { it in providers } ?: providers.first()
    done(null, "Finding your location…")
    if (Build.VERSION.SDK_INT >= 30) {
        lm.getCurrentLocation(provider, null, context.mainExecutor) { answer(it) }
    } else {
        @Suppress("DEPRECATION")
        lm.requestSingleUpdate(provider, object : LocationListener {
            override fun onLocationChanged(location: Location) = answer(location)
            @Deprecated("old platforms call it") override fun onStatusChanged(provider: String?, status: Int, extras: Bundle?) {}
            override fun onProviderEnabled(provider: String) {}
            override fun onProviderDisabled(provider: String) = answer(null)
        }, Looper.getMainLooper())
    }
}
