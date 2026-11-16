#!/bin/sh
set -eu

sdk="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
platform="$(ls -d "$sdk"/platforms/android-3[1-9] | tail -1)"
tools="$(ls -d "$sdk"/build-tools/3[5-9].* | tail -1)"
here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

javac --release 11 -cp "$platform/android.jar" -d "$work" "$here/Clipboard.java"
"$tools/d8" --release --min-api 26 --lib "$platform/android.jar" --output "$here/../phone_control/clipboard.jar" "$work"/*.class
