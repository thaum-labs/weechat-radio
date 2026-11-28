package com.weechatradio.app.radio

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import com.weechatradio.app.MainActivity
import com.weechatradio.app.R

/**
 * New direct messages and new mail as notifications, as the desktop pops up
 * a direct message. The phone's launcher puts the count on the app icon from
 * these. Tapping one opens that chat or that mail; reading it clears it.
 */
object Alerts {
    private const val CHANNEL = "messages"
    /** What a tap opens: "chat:<name>" or "mail:<id>". */
    const val EXTRA_OPEN = "com.weechatradio.app.OPEN"

    private fun manager(context: Context): NotificationManager {
        val m = context.getSystemService(NotificationManager::class.java)
        m.createNotificationChannel(
            NotificationChannel(CHANNEL, "Messages and mail", NotificationManager.IMPORTANCE_HIGH).apply {
                description = "A direct message or a mail that came in"
                setShowBadge(true)
            },
        )
        return m
    }

    private fun opens(context: Context, what: String): PendingIntent {
        val intent = Intent(context, MainActivity::class.java)
            .putExtra(EXTRA_OPEN, what)
            .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        return PendingIntent.getActivity(context, what.hashCode(), intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
    }

    private fun post(context: Context, what: String, title: String, text: String, count: Int) {
        val note = Notification.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_listening)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(Notification.BigTextStyle().bigText(text))
            .setNumber(count)
            .setContentIntent(opens(context, what))
            .setAutoCancel(true)
            .setCategory(Notification.CATEGORY_MESSAGE)
            .build()
        // Without the notification permission Android shows nothing; the app goes on.
        runCatching { manager(context).notify(what.hashCode(), note) }
    }

    /** [unread] lines in chat [name]; [from] and [text] are the newest. */
    fun chat(context: Context, name: String, unread: Int, from: String, text: String) {
        val title = if (name.startsWith("#") || name.startsWith("&")) "$from in $name" else from
        val words = if (unread > 1) "$text  ($unread new)" else text
        post(context, "chat:$name", title, words, unread)
    }

    fun mail(context: Context, id: String, from: String, subject: String) =
        post(context, "mail:$id", "Mail from $from", subject.ifEmpty { "(no subject)" }, 1)

    fun clearChat(context: Context, name: String) = clear(context, "chat:$name")

    fun clearMail(context: Context, id: String) = clear(context, "mail:$id")

    private fun clear(context: Context, what: String) {
        runCatching { context.getSystemService(NotificationManager::class.java).cancel(what.hashCode()) }
    }
}
