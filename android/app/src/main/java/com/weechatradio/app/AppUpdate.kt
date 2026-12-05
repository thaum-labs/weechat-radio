package com.weechatradio.app

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.net.HttpURLConnection
import java.net.URL
import org.json.JSONArray
import org.json.JSONObject

/**
 * The in-app update check, for a phone that got the app from the website or a
 * GitHub release. It works like the desktop app's: look at the GitHub
 * releases every 6 hours while the app is open, and offer the newest release
 * that has an Android APK. Test versions (rc) are offered only to a phone
 * that already runs one, as on the desktop (`wcr update --rc`), so there is
 * no setting for it.
 *
 * Update opens the APK in the browser, which downloads it; opening the file
 * brings up Android's own installer ("Do you want to update this app?"). The
 * app itself needs no install permission.
 *
 * Off on test builds (signed with the test key: a release would not install
 * over them) and when Google Play installed the app, as Play updates it.
 */
object AppUpdate {
    /** A newer release with an APK to download. */
    data class Offer(val version: String, val url: String)

    /** One GitHub release, as far as the check needs it. */
    data class Release(val tag: String, val draft: Boolean, val apkUrl: String?)

    const val CHECK_EVERY_MS = 6L * 60 * 60 * 1000
    private const val REPO = "https://api.github.com/repos/thaum-labs/weechat-radio"
    private const val PLAY = "com.android.vending"
    private const val LATER = "update_later"

    /** What the banner and Settings show; null when up to date. */
    var offer by mutableStateOf<Offer?>(null)

    /** The version Later was tapped for: no banner for it, Settings still shows it. */
    var later by mutableStateOf("")
        private set

    /** True when this copy of the app should look for updates. */
    fun enabled(context: Context): Boolean = BuildConfig.UPDATE_CHECK && installer(context) != PLAY

    fun load(context: Context) {
        later = prefs(context).getString(LATER, "") ?: ""
    }

    fun hide(context: Context, version: String) {
        later = version
        prefs(context).edit().putString(LATER, version).apply()
    }

    /** Look on GitHub now: the offer, or null when up to date. Blocking: run it off the main thread. */
    fun check(): Offer? {
        val current = BuildConfig.WCR_VERSION
        val rc = isRc(current)
        // A final only needs the latest final; a test version looks at the last few releases.
        val body = get(if (rc) "$REPO/releases?per_page=10" else "$REPO/releases/latest")
        val releases = if (rc) JSONArray(body).let { a -> (0 until a.length()).map { release(a.getJSONObject(it)) } }
        else listOf(release(JSONObject(body)))
        return pick(releases, current)
    }

    /** Opens the APK in the browser. */
    fun download(context: Context, offer: Offer) {
        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(offer.url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        android.widget.Toast.makeText(
            context, "Downloading ${offer.version} in your browser. Open the file when it is done to update.",
            android.widget.Toast.LENGTH_LONG,
        ).show()
    }

    /**
     * The newest release over [current] that has an APK, or null. Test
     * versions only when [current] is one. Same rules as the desktop's
     * `update.rs`.
     */
    fun pick(releases: List<Release>, current: String): Offer? {
        val rc = isRc(current)
        return releases
            .filter { !it.draft && it.apkUrl != null }
            .map { it.tag.removePrefix("v") to it.apkUrl!! }
            .filter { (v, _) -> (rc || !isRc(v)) && compare(v, current) > 0 }
            .maxWithOrNull { a, b -> compare(a.first, b.first) }
            ?.let { (v, url) -> Offer(v, url) }
    }

    fun isRc(version: String) = version.contains("-rc")

    /** 1.0.28-rc2 < 1.0.28-rc10 < 1.0.28 < 1.0.29. Versions that do not parse sort first. */
    fun compare(a: String, b: String): Int {
        val x = parse(a) ?: return if (parse(b) == null) 0 else -1
        val y = parse(b) ?: return 1
        return x.zip(y).map { (p, q) -> p.compareTo(q) }.firstOrNull { it != 0 } ?: 0
    }

    private fun parse(version: String): List<Long>? {
        val v = version.removePrefix("v")
        val base = v.substringBefore("-rc")
        val rc = if (v.contains("-rc")) v.substringAfter("-rc").toLongOrNull() ?: return null else Long.MAX_VALUE
        val parts = base.split('.').map { it.toLongOrNull() ?: return null }
        return if (parts.size == 3) parts + rc else null
    }

    private fun release(j: JSONObject): Release {
        val assets = j.optJSONArray("assets") ?: JSONArray()
        val apk = (0 until assets.length()).map { assets.getJSONObject(it) }.firstOrNull {
            val name = it.optString("name")
            name.startsWith("weechat-radio-android-") && name.endsWith(".apk")
        }
        return Release(j.optString("tag_name"), j.optBoolean("draft"), apk?.optString("browser_download_url")?.takeIf { it.isNotEmpty() })
    }

    private fun get(url: String): String {
        val conn = URL(url).openConnection() as HttpURLConnection
        conn.connectTimeout = 15_000
        conn.readTimeout = 15_000
        conn.setRequestProperty("Accept", "application/vnd.github+json")
        conn.setRequestProperty("User-Agent", "weechat-radio-android")
        try {
            if (conn.responseCode != 200) error("GitHub answered ${conn.responseCode}")
            return conn.inputStream.bufferedReader().use { it.readText() }
        } finally {
            conn.disconnect()
        }
    }

    private fun installer(context: Context): String? = runCatching {
        val pm = context.packageManager
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) pm.getInstallSourceInfo(context.packageName).installingPackageName
        else @Suppress("DEPRECATION") pm.getInstallerPackageName(context.packageName)
    }.getOrNull()

    private fun prefs(context: Context) = context.getSharedPreferences("settings", Context.MODE_PRIVATE)
}
