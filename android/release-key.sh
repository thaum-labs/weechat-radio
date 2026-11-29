#!/usr/bin/env bash
# Writes the release key from the four GitHub secrets to the file in $1 and
# checks it opens, so a bad paste fails with a clear message instead of deep
# inside Gradle. Prints only public facts: lengths and the certificate's
# fingerprint, never a secret.
#
#   KEYSTORE_BASE64            the .jks file, base64
#   ANDROID_KEYSTORE_PASSWORD  its password
#   ANDROID_KEY_ALIAS          the key's name inside it
#   ANDROID_KEY_PASSWORD       the key's password
set -euo pipefail
out="$1"
keytool="${JAVA_HOME:+$JAVA_HOME/bin/}keytool"

missing=""
for name in KEYSTORE_BASE64 ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_ALIAS ANDROID_KEY_PASSWORD; do
  [ -n "${!name:-}" ] || missing="$missing ${name/#KEYSTORE_BASE64/ANDROID_KEYSTORE_BASE64}"
done
if [ -n "$missing" ]; then
  echo "::error title=No release key::Missing repository secrets:$missing. The release APK and app bundle are never signed with the test key."
  exit 1
fi

# Line breaks and spaces from a paste are fine; anything else is not.
b64=$(printf '%s' "$KEYSTORE_BASE64" | tr -d '[:space:]')
bad=$(printf '%s' "$b64" | tr -d 'A-Za-z0-9+/=' | wc -c)
if [ "$bad" -ne 0 ] || [ $(( ${#b64} % 4 )) -ne 0 ]; then
  echo "::error title=Release key secret is damaged::ANDROID_KEYSTORE_BASE64 is ${#b64} characters long and $bad of them are not base64. A whole copy is one unbroken line whose length is a multiple of 4, so it was cut short or picked up extra text. Paste it again from ANDROID_KEYSTORE_BASE64.txt."
  exit 1
fi
printf '%s' "$b64" | base64 -d > "$out"

if ! "$keytool" -list -keystore "$out" -storepass "$ANDROID_KEYSTORE_PASSWORD" >/dev/null 2>&1; then
  echo "::error title=Release key does not open::The keystore decoded, but ANDROID_KEYSTORE_PASSWORD does not open it."
  exit 1
fi
if ! certs=$("$keytool" -list -v -keystore "$out" -storepass "$ANDROID_KEYSTORE_PASSWORD" -alias "$ANDROID_KEY_ALIAS" 2>/dev/null); then
  echo "::error title=Release key alias is wrong::The keystore opens, but holds no key named as in ANDROID_KEY_ALIAS."
  exit 1
fi
echo "release key OK: $(echo "$certs" | grep -m1 'Owner:')"
echo "$certs" | grep -m1 'SHA256:'
