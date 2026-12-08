package com.weechatradio.app

import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeLeft
import com.weechatradio.app.radio.SimulatedRadio
import com.weechatradio.app.ui.App
import com.weechatradio.app.ui.theme.Look
import com.weechatradio.app.ui.theme.WeechatTheme
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * The Chats list swipe with a real finger movement (the screenshots only draw a
 * row already open): a swipe left slides the row open, and its Delete button then
 * takes that chat off the list.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w412dp-h880dp-xxhdpi")
class SwipeTest {
    @get:Rule
    val compose = createComposeRule()

    private fun open(look: Look): SimulatedRadio {
        val radio = SimulatedRadio(live = false)
        compose.setContent { WeechatTheme(dark = true, look = look) { App(radio, look = look) } }
        return radio
    }

    private fun swipeThenDelete(look: Look, delete: String) {
        val radio = open(look)
        val before = compose.onNodeWithText("XX0AAA").fetchSemanticsNode().positionInRoot.x
        compose.onNodeWithText("XX0AAA").performTouchInput { swipeLeft() }
        compose.waitForIdle()
        val after = compose.onNodeWithText("XX0AAA").fetchSemanticsNode().positionInRoot.x
        assertTrue("row slid left: $before -> $after", after < before - 100)
        // XX0BBB's button comes first, XX0AAA's second (the list order).
        compose.onAllNodesWithText(delete)[1].performClick()
        compose.waitForIdle()
        assertFalse(radio.channels.any { it.name == "XX0AAA" })
    }

    @Test fun swipeLeftOpensTheRowAndDeleteRemovesTheChat() = swipeThenDelete(Look.Material, "Delete")

    @Test fun theConsoleLookSwipesToo() = swipeThenDelete(Look.Modem73, "DELETE")
}
