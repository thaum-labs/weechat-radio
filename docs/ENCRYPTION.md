# Encryption

Optional. Direct chats and email over the radio can be encrypted. The two
stations swap keys over the air by themselves on the first message: nothing
to copy or type by hand. Web page: https://weechatradio.com/docs/encryption.html

## Read this first: the law

Encryption may be illegal on your band. Amateur licences in the UK, the US
and most countries forbid messages that hide their meaning. Only switch this
on where your licence and band rules allow it. You are responsible for how
you use it. It is off by default, and the warning shows once before anything
can be switched on.

## What gets encrypted

| | Encrypted? |
|---|---|
| Direct chat messages | Yes, when the padlock is closed |
| Files in that direct chat | Yes |
| Email over the radio (Radio+) | Yes, on the radio hop to and from the gateway |
| Groups and #bulletin | No, never |
| Callsigns, time, size | No: stations and relays need them |

Email: the gateway opens the mail to send it on over the internet, like any
mail server. The gateway's owner could read it.

## Switch it on

- One chat: the padlock at the top of a direct chat (desktop, Pi page,
  Android). In WeeChat: `/encrypt on` or `/encrypt off` in the private buffer.
- One email: the padlock in New mail (Radio+ only).
- By default: desktop STATION panel ENCRYPT; Pi Station page, Dial, mode and
  preset, Encryption; Android Settings, Encryption; `/encrypt default on`.
  Saved in `wcr.toml`:

      [encryption]
      warning_accepted = true
      default_on = true

- `/encrypt accept` accepts the licence warning from WeeChat.

## How the keys swap

1. You send the first message with the padlock closed. It waits.
2. Your station sends a key ask with its public key (up to 3 tries).
3. The other station answers with its own public key, automatically.
4. Each station works out the same secret from its private key and the
   other's public key. The secret never goes on the air.
5. Your message goes, sealed. The keys are kept: this happens once.

The other operator does not have to switch anything on to read you: their
station answers the key ask and opens your messages by itself. Their replies
still go as plain text until they switch on the padlock in that chat
themselves (each operator decides about their own transmissions). The first
time, their chat says so.

If the other station never answers (out of range, or older than v1.0.28),
the message is not sent. It never falls back to plain text by itself: open
the padlock to send it plain.

## Key changes

A reinstall or new device means a new key. Your station takes it, says
"key changed" in the chat, and sends your unanswered messages again with the
new key.

## Check it is really them

Keys are trusted the first time they are heard. To be sure nobody is in the
middle, type `/encrypt` in the direct chat: once keys are swapped it shows
two 12-letter key codes, theirs and yours. Read them to the other operator by
phone or in person; their station shows the same two the other way round.

## Cost

20 extra bytes per sealed line (4 random + 16-byte check). One key swap per
pair of stations. Works on every preset, hf-deep to vhf-fast.

## Technical

Ed25519 identity key converted to X25519; static Diffie-Hellman, BLAKE3 key
derivation; ChaCha20-Poly1305 with the header (callsigns, message number,
type, minute) as associated data. Flag bit 11 = sealed; message type 12 =
key (ask or answer + 32-byte public key). No forward secrecy: keep
`identity.key` safe.
