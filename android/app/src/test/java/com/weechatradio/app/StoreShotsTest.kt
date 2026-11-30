package com.weechatradio.app

import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onRoot
import com.github.takahirom.roborazzi.captureRoboImage
import com.weechatradio.app.radio.Link
import com.weechatradio.app.radio.SimulatedRadio
import com.weechatradio.app.radio.Status
import com.weechatradio.app.ui.App
import com.weechatradio.app.ui.LocalTilesOn
import com.weechatradio.app.ui.Page
import com.weechatradio.app.ui.Start
import com.weechatradio.app.ui.theme.Look
import com.weechatradio.app.ui.theme.WeechatTheme
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * Phone screenshots for the Google Play listing: 1080 x 2160 (360 x 720 dp at
 * xxhdpi), as Play takes no more than 2:1. Written to app/build/store/; the
 * android workflow, run by hand, copies them to android/store/screenshots/.
 * Chat screens only, with the design's sample stations (XX0… are made up):
 * they look the same on the real radio, and they claim nothing about mail.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w360dp-h720dp-xxhdpi")
class StoreShotsTest {
    @get:Rule
    val compose = createComposeRule()

    private val vrN76 = Status(link = Link.Bluetooth, rig = "VR-N76", preset = "vhf-fm", inLevel = 0.5f, inDb = -19)

    private fun shot(name: String, start: Start, look: Look = Look.Material, dark: Boolean = true) {
        val radio = SimulatedRadio(vrN76, live = false)
        compose.setContent {
            CompositionLocalProvider(LocalTilesOn provides false) {
                WeechatTheme(dark = dark, look = look) { App(radio, start, look) }
            }
        }
        compose.onRoot().captureRoboImage("build/store/$name.png")
    }

    @Test fun chats() = shot("1-chats", Start())
    @Test fun direct() = shot("2-direct-chat", Start(page = Page.Conversation("XX0BBB")))
    @Test fun directLight() = shot("3-direct-chat-light", Start(page = Page.Conversation("XX0BBB")), dark = false)
    @Test fun chatsModem73() = shot("4-chats-modem73-look", Start(), Look.Modem73)
}
