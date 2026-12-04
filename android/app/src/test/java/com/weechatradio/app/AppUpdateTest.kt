package com.weechatradio.app

import com.weechatradio.app.AppUpdate.Release
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Which release the update check offers: the same rules as the desktop's update.rs. */
class AppUpdateTest {
    private fun rel(tag: String, apk: Boolean = true, draft: Boolean = false) =
        Release(tag, draft, if (apk) "https://github.com/x/$tag/weechat-radio-android.apk" else null)

    @Test fun versionsSortLikeTheDesktop() {
        assertTrue(AppUpdate.compare("1.0.28-rc2", "1.0.28-rc10") < 0)
        assertTrue(AppUpdate.compare("1.0.28-rc10", "1.0.28") < 0)
        assertTrue(AppUpdate.compare("1.0.28", "1.0.29-rc1") < 0)
        assertTrue(AppUpdate.compare("v1.0.29", "1.0.29") == 0)
        assertTrue(AppUpdate.compare("1.1.0", "1.0.99") > 0)
    }

    @Test fun aFinalIsOfferedTheNewestFinal() {
        val offer = AppUpdate.pick(listOf(rel("v1.0.29"), rel("v1.0.30"), rel("v1.0.28")), "1.0.28")
        assertEquals("1.0.30", offer?.version)
        assertEquals("https://github.com/x/v1.0.30/weechat-radio-android.apk", offer?.url)
    }

    @Test fun aFinalIsNotOfferedTestVersions() {
        assertNull(AppUpdate.pick(listOf(rel("v1.0.29-rc1")), "1.0.28"))
    }

    @Test fun aTestVersionIsOfferedTheNextTestOrTheFinal() {
        assertEquals("1.0.28-rc9", AppUpdate.pick(listOf(rel("v1.0.28-rc9"), rel("v1.0.28-rc7")), "1.0.28-rc8")?.version)
        assertEquals("1.0.28", AppUpdate.pick(listOf(rel("v1.0.28-rc9"), rel("v1.0.28")), "1.0.28-rc8")?.version)
    }

    @Test fun nothingOlderOrTheSame() {
        assertNull(AppUpdate.pick(listOf(rel("v1.0.27"), rel("v1.0.28")), "1.0.28"))
    }

    @Test fun onlyReleasesWithAnApk() {
        // A release still building has no APK yet: wait for it.
        assertEquals("1.0.29", AppUpdate.pick(listOf(rel("v1.0.30", apk = false), rel("v1.0.29")), "1.0.28")?.version)
        assertNull(AppUpdate.pick(listOf(rel("v1.0.30", draft = true)), "1.0.28"))
    }
}
