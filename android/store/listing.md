# Google Play listing (drafts)

Drafts for the store listing. Keep them to what the app does on a real
radio today. While `LiveRadio` still says "Mail is not on the real radio
yet", say nothing about mail over the radio.

Check on a real phone and radio before publishing (built, not yet seen
working by a person):
- signal report button and its answer (build 38)
- a file and a picture in a direct chat (build 36 limits)
- direct message notifications (build 37)
- listening with the screen off: left out of the description until the
  screen-off receive test passes; add "Keeps listening with the screen off."
  back then.

## App name (30 characters max)

WeeChat Radio

## Short description (80 characters max)

Text chat over amateur radio from your phone. Licence needed to transmit.

## Full description (4000 characters max)

WeeChat Radio turns your phone and a Bluetooth handheld radio into a digital
text station. Type a message and the app sends it over the air as data, then
shows whether it got through.

You need an amateur radio licence to transmit. The app asks for your own
callsign and sends it with everything it transmits. Check the rules for your
licence and band before you go on the air.

What it does
- Runs a full WeeChat Radio station on the phone, with the modem73 data modem
  built in. No computer needed.
- Talks to the radio over Bluetooth: the radio's audio and push-to-talk go
  over its own Bluetooth data channel. Tested with the VR-N76.
- #bulletin for everyone listening on your frequency, and direct chats with
  one station.
- Shows what happened to each message you send: on the air, heard again,
  received by the other station.
- Signal reports: ask a station how well it hears you, and the answer comes
  back in the chat.
- Small files (up to 4 KB) in direct chats, and small pictures on the
  vhf-fast preset.
- A map of the stations you have heard and the wider WeeChat Radio network.
- Tells you when a direct message comes in.
- Works with WeeChat Radio on Windows, macOS, Linux and the Raspberry Pi.
- Two looks: standard, or the modem73 console look.

Good to know
- Frequencies come from the same calling list as the desktop app. You pick the
  frequency and preset; the radio must be set to that frequency, with squelch
  at 0.
- WeeChat Radio is open source (Apache-2.0): https://github.com/thaum-labs/weechat-radio
- No analytics and no ads.

## Category

Communication

## Contact

Website: https://weechatradio.com
Privacy policy: https://weechatradio.com/privacy.html
