package com.weechatradio.app

import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onRoot
import com.github.takahirom.roborazzi.captureRoboImage
import com.weechatradio.app.radio.Attachment
import com.weechatradio.app.radio.BtAudio
import com.weechatradio.app.radio.Folder
import com.weechatradio.app.radio.KeySwap
import com.weechatradio.app.radio.Link
import com.weechatradio.app.radio.SimulatedRadio
import com.weechatradio.app.radio.Status
import com.weechatradio.app.ui.App
import com.weechatradio.app.ui.FullScreen
import com.weechatradio.app.ui.HomeTab
import com.weechatradio.app.ui.LocalTilesOn
import com.weechatradio.app.ui.Page
import com.weechatradio.app.ui.SetupStep
import com.weechatradio.app.ui.SheetKind
import com.weechatradio.app.ui.Start
import com.weechatradio.app.ui.theme.Look
import com.weechatradio.app.ui.theme.WeechatTheme
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.ParameterizedRobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * Pictures of every design screen (docs/design/android/material) in dark, light and the modem73 look,
 * rendered on the computer with the simulated radio. Names follow the design PNGs.
 * CI uploads app/build/screens as the "android-screens" artifact. They are for
 * looking at, not compared against saved copies. The map draws without tiles here
 * (no network in tests). The Map tab is the live map; the design's plan panel is now page 11. Design 22, the notification, is drawn by Android itself.
 */
@RunWith(ParameterizedRobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w412dp-h880dp-xxhdpi")
class ScreenshotTest(private val look: String) {
    companion object {
        @JvmStatic
        @ParameterizedRobolectricTestRunner.Parameters(name = "{0}")
        fun looks() = listOf("dark", "light", "modem73")
    }

    @get:Rule
    val compose = createComposeRule()

    private val theme = if (look == "modem73") Look.Modem73 else Look.Material
    private val usb = Status()
    private val bluetooth = Status(link = Link.Bluetooth, rig = "VR-N76", preset = "vhf-fm", inLevel = 0.5f, inDb = -19)
    private val headset = bluetooth.copy(btAudio = BtAudio.HeadsetVox, rig = "UV-36 Pro", preset = "hf-poor")

    private fun shot(name: String, start: Start, status: Status = usb, onAir: Boolean = false) {
        val radio = SimulatedRadio(status, startOnAir = onAir, live = false)
        compose.setContent {
            CompositionLocalProvider(LocalTilesOn provides false) {
                WeechatTheme(dark = look != "light", look = theme) { App(radio, start, theme) }
            }
        }
        compose.onRoot().captureRoboImage("build/screens/$look/$name.png")
    }

    @Test fun chats() = shot("01-chats", Start())
    // Swipe left on a chat (2026-12-07): Clear and Delete, Leave for a group, Clear only on #bulletin.
    @Test fun chatsSwipeDirect() = shot("01d-chats-swipe-direct", Start(swiped = "XX0BBB"))
    @Test fun chatsSwipeGroup() = shot("01e-chats-swipe-group", Start(swiped = "#frome-bath-net"))
    @Test fun chatsSwipeBulletin() = shot("01f-chats-swipe-bulletin", Start(swiped = "#bulletin"))
    @Test @Config(sdk = [34], qualifiers = "w360dp-h780dp-xxhdpi")
    fun chatsSwipeNarrow() = shot("01g-chats-swipe-360dp", Start(swiped = "XX0BBB"))
    @Test fun chat() = shot("02-chat", Start(page = Page.Conversation("#bulletin")))
    @Test fun chatOnAir() = shot("02b-chat-tx", Start(page = Page.Conversation("#bulletin")), onAir = true)
    @Test fun chatDirect() = shot("03-chat-direct", Start(page = Page.Conversation("XX0BBB")))
    @Test fun chatDirectEncrypted() = shot("03b-chat-direct-encrypted", Start(page = Page.Conversation("XX0BBB")), usb.copy(encryptAccepted = true, encryptDefault = true))
    // The lock bar while keys swap (2026-12-07). The clock is held so its animations settle for the picture.
    private fun lockShot(name: String, swap: KeySwap) {
        compose.mainClock.autoAdvance = false
        val sealed = usb.copy(encryptAccepted = true, encryptDefault = true, encryptSwaps = mapOf("XX0BBB" to swap))
        shot(name, Start(page = Page.Conversation("XX0BBB")), sealed)
    }
    private val now = System.currentTimeMillis() / 1000
    @Test fun lockAsking() = lockShot("03c-chat-lock-asking", KeySwap("asking", 1))
    @Test fun lockWaiting() = lockShot("03d-chat-lock-waiting", KeySwap("waiting", 1, 3, now + 42, now - 18))
    @Test fun lockFailed() = lockShot("03e-chat-lock-failed", KeySwap("failed", 3))
    @Test fun newChat() = shot("04-new-chat", Start(sheet = SheetKind.NewChat))
    @Test fun mailList() = shot("05-mail-list", Start(HomeTab.Mail))
    @Test fun mailOpen() = shot("06-mail-open", Start(HomeTab.Mail, Page.MailOpen(3)))
    @Test fun mailOpenSent() = shot("07-mail-open-sent", Start(HomeTab.Mail, Page.MailOpen(7), folder = Folder.Sent))
    private val draft = Page.Compose(
        "wcr-qa@mail.grokbot.com", "Phone attachment test",
        "Sending qa-32k.bin from the phone. Please confirm it arrives intact. 73 de M7TJF", Attachment("qa-32k.bin", "32.0 KB"),
    )
    @Test fun mailCompose() = shot("08-mail-compose", Start(HomeTab.Mail, draft))
    @Test fun mailComposeBluetooth() = shot("08b-mail-compose-bluetooth", Start(HomeTab.Mail, draft), bluetooth)
    @Test fun mailSettings() = shot("09-mail-settings", Start(HomeTab.Mail, sheet = SheetKind.MailSettings))
    @Test fun map() = shot("10-map", Start(HomeTab.Map))
    @Test fun planVhf() = shot("11-plan-vhf", Start(HomeTab.Map, Page.PlanVhf))
    @Test fun planHf() = shot("12-plan-hf-sky", Start(HomeTab.Map, Page.PlanHf))
    @Test fun radioUsb() = shot("13-radio-usb", Start(HomeTab.Radio))
    @Test fun radioBluetooth() = shot("14-radio-bluetooth", Start(HomeTab.Radio), bluetooth)
    @Test fun radioHeadsetVox() = shot("14b-radio-headset-vox", Start(HomeTab.Radio), headset)
    @Test fun station() = shot("15-radio-stats-on-air", Start(HomeTab.Radio, Page.Station))
    @Test fun setupRadio() = shot("16-onboarding-1-radio", Start(full = FullScreen.Setup(SetupStep.Radio)))
    @Test fun setupBluetooth() = shot("17-onboarding-1b-bluetooth", Start(full = FullScreen.Setup(SetupStep.Bluetooth)), bluetooth)
    @Test fun setupHeadsetVox() = shot("17b-onboarding-1b-headset-vox", Start(full = FullScreen.Setup(SetupStep.Bluetooth)), headset)
    @Test fun setupYou() = shot("18-onboarding-2-you", Start(full = FullScreen.Setup(SetupStep.You)))
    @Test fun setupLevels() = shot("19-onboarding-3-levels", Start(full = FullScreen.Setup(SetupStep.Levels)))
    @Test fun setupPermissions() = shot("20-onboarding-4-permissions", Start(full = FullScreen.Setup(SetupStep.Permissions)))
    @Test fun settings() = shot("21-settings", Start(full = FullScreen.Settings))

    // A newer release is out (website and GitHub copies of the app only).
    private fun withUpdate(version: String = "1.0.29", block: () -> Unit) {
        AppUpdate.offer = AppUpdate.Offer(version, "https://github.com/thaum-labs/weechat-radio/releases")
        try { block() } finally { AppUpdate.offer = null }
    }
    @Test fun chatsUpdate() = withUpdate { shot("01b-chats-update", Start()) }
    @Test fun radioUpdate() = withUpdate { shot("13b-radio-update", Start(HomeTab.Radio)) }
    @Test @Config(sdk = [34], qualifiers = "w360dp-h780dp-xxhdpi")
    fun chatsUpdateNarrow() = withUpdate("1.0.29-rc10") { shot("01c-chats-update-360dp", Start()) }
    @Test @Config(sdk = [34], qualifiers = "w412dp-h1400dp-xxhdpi")
    fun settingsUpdate() = withUpdate { shot("21b-settings-update", Start(full = FullScreen.Settings)) }
}
