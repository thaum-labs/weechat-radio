package com.weechatradio.app.ui

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.LockOpen
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.unit.sp
import com.weechatradio.app.radio.Radio

// Encryption (2026-12): the same words as the desktop app and the Pi page
// (wcr sealing::words), so every screen says the same thing.

const val ENCRYPT_WARNING =
    "Encryption may be illegal on your band. Amateur licences in the UK, the US and most countries forbid " +
        "messages that hide their meaning. Only switch this on where your licence and band rules allow it. " +
        "You are responsible for how you use it."

const val MAIL_SEALED_WORDS = "Encrypted over the radio. Your mail gateway opens it to send it on, like any mail server."

/** The licence warning, shown before anything is first switched on. */
@Composable
fun EncryptWarning(onYes: () -> Unit, onNo: () -> Unit) {
    AlertDialog(
        onDismissRequest = onNo,
        title = { Text("Encryption and your licence") },
        text = { Text(ENCRYPT_WARNING, fontSize = 15.sp, lineHeight = 21.sp) },
        confirmButton = { Button(onYes) { Text("I understand, switch on") } },
        dismissButton = { TextButton(onNo) { Text("Cancel") } },
    )
}

/**
 * Turn something on, through the warning the first time: [turnOn] runs once
 * the user has accepted it. Returns the pending action to show the dialog for.
 */
fun encryptOn(radio: Radio, turnOn: () -> Unit, ask: (() -> Unit) -> Unit) {
    if (radio.status.encryptAccepted) turnOn() else ask { radio.encrypt("accept"); turnOn() }
}

/** The padlock in a direct chat's top bar. */
@Composable
fun LockButton(sealed: Boolean, onClick: () -> Unit) {
    IconBtn(
        if (sealed) Icons.Filled.Lock else Icons.Filled.LockOpen,
        if (sealed) "Encrypted. Tap to send unencrypted" else "Unencrypted. Tap to encrypt",
        tint = if (sealed) radioColors().ok else colors().onSurfaceVariant,
        onClick = onClick,
    )
}
