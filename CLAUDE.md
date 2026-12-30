# phone-control

MCP server that drives real phones: iPhones and iPads (iOS 27+, USB) through private CoreDevice services using pymobiledevice3, and Android through `adb`. See README.md for setup, tools and user-facing limits.

## Commands

```sh
.venv/bin/pip install -e '.[dev]'
.venv/bin/python -m pytest          # decoders only, no phone needed
.venv/bin/phone-control             # stdio server
./android-helper/build.sh           # rebuild clipboard.jar after changing Clipboard.java
```

A running MCP client keeps the old code until its server is restarted.

## Layout

Everything is in `phone_control/`.

- `server.py`: thin MCP tools, plus shutdown handling.
- `devices.py`: finds phones and picks the one a call is for.
- `ios.py`, `android.py`: `IPhone` and `AndroidPhone`, with the same public methods. A new tool needs both.
- `ios_screen.py`, `android_screen.py`: decode each platform's format into the shared `Screen`. Pure, no I/O.
- `ios_panel.py`: converts between positions on screen and on the upright device. Pure, no I/O.
- `screen.py`: `Screen`, `Element`, target matching and `PhoneError`.
- `crash.py`: summarises `.ips` reports and logcat crashes. Pure, no I/O.

## Rules for both platforms

- **Raise `PhoneError` for anything the agent should read.** The MCP SDK hides the text of other exceptions.
- **Never print to stdout.** It carries the MCP protocol.
- **Never tap from an old screen.** `tap` re-reads first on purpose, even though that costs about 2 seconds.
- **Drop covered elements.** Tapping their position would hit whatever is on top.
- Positions are in points (dp on Android), and match pixels in the screenshot.

## iPhone

- **Always say goodbye to `remoteAXService`.** Every `clientNeedsAccessibility: YES` needs an acknowledged `NO` before the connection closes, including on errors, cancellation and SIGTERM. Otherwise the phone keeps rebuilding the tree and its UI stutters until `axauditd` exits.
- **Run device work through `IPhone._run`.** It takes the lock, shields the work from client cancellation, applies the timeout and drops the tunnel after a failure. pymobiledevice3 allows one tunnel per process, so the lock is shared by all iPhones.
- The phone sends the tree twice: a quick dump without identifiers or tap points, then a complete one. Wait for the second.
- Attributes are numbered: 33 label, 25 identifier, 53 value, 21 frame, 112 tap point, 77 traits. These were worked out by observation, not from Apple documentation.
- A tap point of (-1, -1) means the element is covered.
- Row labels are merged, as in "Wi-Fi, HomeNetwork", so prefer identifiers.
- Indigo touches take fractions of the upright device, however it is held. They need no media stream, but the virtual keyboard does (`touch_session`).
- `ios_panel.py` handles orientation. An iPad's panel is mounted sideways, so `currentOrientation` alone does not say how it is held; add `nativeOrientation`.
- Apps report positions as drawn. The system's own screens (Home Screen, Dock, Control Center) have an empty app name and report upright positions, so `Panel.align` turns them.
- Home Screen widgets belong to another process and give positions relative to themselves, so they are left out.
- System swipes only work when the touch is marked with the edge it starts from, counted on the upright device. An app's own swipe back from the left edge needs no mark.
- To test orientations, use `xcrun devicectl device orientation set`, with rotation unlocked. The screen can take seconds to turn, so wait for the panel's `turn` to change.
- Text is pasted because key codes follow the phone's keyboard layout and break accents.
- Touches are fire-and-forget. A dropped one raises nothing, so check the screen afterwards. iOS swallows taps right next to a floating bar, even at the tap point it reports; scroll the element clear of it.
- `_launch` builds the launch request itself because pymobiledevice3 cannot pass a link. The link goes in `payloadURL` as `{"relative": link}`; other shapes are rejected or ignored.
- Launching an app succeeds even when the phone is locked, so `launch_app` checks that the pid it started is the one on screen.
- Reading the screen runs the app's accessibility code and can crash it, and the tree still arrives looking normal. `_read_screen` therefore checks that the app's pid is still running. If that check itself fails, the read must still succeed.

## Android

- Labels usually sit in children of the clickable node, so `android_screen.py` merges them into it.
- `input text` crashes on anything beyond ASCII and turns `%s` into a space. Other text goes through `clipboard.jar`, run with `app_process` from `/data/local/tmp`.
- An empty text field reports its hint as its text.
- `am start -S` can leave another app's screen on top of the task, so restarting also needs `--activity-clear-task`.
- `am start` succeeds while the phone is locked, so `launch_app` checks the lock state when another package is on screen.
- Crashes come from logcat's crash buffer, read from the time the action started.

## Testing on a phone

Unit tests do not cover `ios.py`, `android.py`, `devices.py` or `server.py`, so try changes to them on a real phone or an Android emulator.

- These are personal phones. Check that nothing else is using one first, stick to harmless navigation such as opening Settings, and do not change settings or send anything.
- Do not commit captured trees or screenshots; they contain personal data. Build fixtures with the helpers in `tests/`.
- After changing iPhone connection or shutdown code, watch the phone's side while reading the screen and while killing the server mid-read:

  ```sh
  .venv/bin/pymobiledevice3 syslog live --process-name axauditd
  ```

  Each `needsAX: 1` must be followed by `needsAX: 0`, `cancel` and `dealloc`.
