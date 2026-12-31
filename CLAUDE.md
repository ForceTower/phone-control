# phone-control

MCP server that drives real phones: iPhones and iPads (iOS 27+, USB or Wi-Fi) through private CoreDevice services using the `idevice` crate, and Android through `adb`. See README.md for setup, tools and user-facing limits.

## Commands

`mise` manages the Rust version and the tasks.

```sh
mise run check      # formatting, lint and tests; no phone needed. Keep it passing
mise run fix        # format
mise run install    # update the copy agents run, in ~/.cargo/bin
mise run helper     # rebuild assets/helper.jar after changing android-helper
```

A running MCP client keeps the old version until its server is restarted.

## Layout

Everything is in `src/`.

- `main.rs`: startup and shutdown. `server.rs`: thin MCP tools.
- `devices.rs`: finds phones, picks the one a call is for, and passes calls to `IPhone` or `AndroidPhone`. A new tool needs both.
- `ios.rs`, `android.rs`: drive the phones.
- `ios_accessibility.rs`: talks to the service that sends the screen. `ios_mirror.rs`: the mirroring session typing needs.
- `ios_wifi.rs`: pairs devices, stores their keys, finds them on the network and opens the tunnel over Wi-Fi.
- `android_wifi.rs`: remembers paired phones, finds them on the network and connects `adb` to them. `storage.rs`: the folder both keep their files in.
- `ios_screen.rs`, `android_screen.rs`: decode each platform's format into the shared `Screen`. Pure, no I/O.
- `ios_panel.rs`: converts between positions on screen and on the upright device. Pure, no I/O.
- `screen.rs`: `Screen`, `Element` and target matching.
- `crash.rs`: summarises `.ips` reports and logcat crashes. Pure, no I/O.

## Rules for both platforms

- **Never print to stdout.** It carries the MCP protocol.
- **Never tap from an old screen.** `tap` re-reads first on purpose, even though that costs about 2 seconds.
- **Never touch the network unless a device is paired.** Searching it makes macOS ask the user for permission, so `phone-control pair` is what turns Wi-Fi on.
- **Never repeat an action by itself after a lost connection.** It may have gone through, and repeating it could send something twice.
- **Never describe the screen of a sleeping device.** Android still returns what it last showed, which looks like a normal screen. Reads fail with `ASLEEP`, and set `is_locked` when the device is locked.
- **Never report an action that worked as failed.** An agent would repeat it. When only the read after it fails, return `Screen::unread`. A read that has to come before the action uses `Error::before_action`.
- **Drop covered elements.** Tapping their position would hit whatever is on top.
- Use `Error::Phone` for anything the agent should read as it is. `Error::Connection` also drops the iPhone connection, so the next call opens a new one.
- Positions are in points (dp on Android), and match pixels in the screenshot.

## iPhone and iPad

- **Always say goodbye to `remoteAXService`.** Every `clientNeedsAccessibility: YES` needs a `NO` that the phone answers by hanging up, including on errors, cancellation and SIGTERM. Otherwise the phone keeps rebuilding the tree and its UI stutters until `axauditd` exits.
- **Run device work through `IPhone::run`.** It takes the lock, keeps a cancelled request from stopping a gesture halfway, applies the timeout and drops the connection after a failure. `ios::finish` waits for it at shutdown.
- `Connection::open` prefers USB, and `IPhone::run` goes back to it once the cable is in again.
- **Pair with this computer's own id.** A device keeps one key per id, so a shared one lets a second computer lock out the first. `computer_id` creates it once. To imitate a second computer, run `pair` with another `HOME`.
- Finding a phone right after it is unplugged is the hard part. Our own mDNS search took over 20 seconds, while macOS already knew the new address, so `ios_wifi.rs` also looks the device up by its `.local` name.
- **Wait before touching.** The phone registers a virtual touchscreen for every new touch connection, which took up to a quarter of a second, and silently drops touches until then. `touchscreen` does the waiting.
- `stay_awake` connects a virtual touchscreen every 20 seconds, which restarts the auto-lock timer without touching anything. The `assertion_agent` service does not work for this: it accepts `PreventUserIdleSystemSleep`, but the screen still locks, and it refuses every display assertion.
- The lock state is lockdown's `PasswordProtected`. CoreDevice advertises `getlockstate`, but answered "not implemented" to every name tried on iOS 27.
- `dim` presses the brightness key and counts the presses that had an effect, so the same number brings the brightness back. The level comes from `AppleARMBacklight` in the hardware registry. It is not on the slider's scale, drifts with the light in the room, takes about 0.35 seconds to settle and reads 0 while the display is off, so never compute steps from it.
- To test staying awake, check that Auto-Lock in Settings is not "Never", and compare with a run that does nothing.
- A read that is cut off without a goodbye, as when the cable is pulled, can make later reads hang for up to a minute or so. Asking again works, so `fetch_screen` does. To reproduce it, kill the server with SIGKILL 2 to 3 seconds into a read that follows a few idle seconds.
- The phone sends the tree twice: a quick dump without identifiers or tap points, then a complete one. Wait for the second.
- Attributes are numbered: 33 label, 25 identifier, 53 value, 21 frame, 112 tap point, 77 traits, 60 owner. These were worked out by observation, not from Apple documentation.
- A tap point of (-1, -1) means the element is covered.
- Row labels are merged, as in "Wi-Fi, HomeNetwork", so prefer identifiers.
- Touches take fractions of the upright device, however it is held. An iPad's panel is mounted sideways, so `currentOrientation` alone does not say how it is held; add `nativeOrientation`.
- Apps report positions as drawn. The system's own screens (Home Screen, Dock, Control Center) have an empty app name and report upright positions, so `Panel::align` turns them.
- Home Screen widgets belong to another process and give positions relative to themselves, so they are left out.
- System swipes only work when the touch is marked with the edge it starts from, counted on the upright device. An app's own swipe back from the left edge needs no mark.
- Keys only arrive while a mirroring session is open and a virtual keyboard is registered. Text is pasted, because key codes follow the phone's keyboard layout and break accents.
- iOS swallows taps right next to a floating bar, even at the tap point it reports; scroll the element clear of it.
- `launch` builds the request itself because the crate cannot pass a link. The link goes in `payloadURL` as `{"relative": link}`; other shapes are rejected or ignored.
- Launching an app succeeds even when the phone is locked, so `launch_app` checks that the pid it started is the one on screen.
- Reading the screen runs the app's accessibility code and can crash it, and the tree still arrives looking normal. `read_screen` therefore checks that the app's pid is still running. If that check itself fails, the read must still succeed.
- `service` is boxed and connects by hand because the compiler cannot prove the crate's own call is `Send`.

## Android

- **Start every action with `AndroidPhone::reserve`.** It takes the lock and picks the connection: USB if it is there, otherwise Wi-Fi for a paired phone.
- **Close the Wi-Fi connection when the cable is in.** While a phone is connected twice, the user's own `adb` commands fail with "more than one device".
- Find phones with macOS's `dns-sd`, not `adb mdns services`. `adb` often lost the phone for over 10 seconds after a disconnect, and a fresh `adb` server did not find it at all, while `dns-sd` answered in 0.03 seconds.
- A computer allowed to debug over USB is also accepted over wireless debugging, so there is no pairing code.
- `adb` connects by itself to a phone it already knew once wireless debugging is on, as `adb-<serial>-…._adb-tls-connect._tcp`. `pair` closes that connection.
- A phone that is new to this computer is `unauthorized` until its prompt is accepted, and must not be reported as not connected. To test this without a phone, put a script named `adb` that prints such a device first on the `PATH`.
- `ReadScreen.java` reads the screen, because `uiautomator dump` waits 10 seconds for it to stop changing and then gives up. A running stopwatch reproduces that. `uiautomator dump` is only the fallback.
- Labels usually sit in children of the clickable node, so `android_screen.rs` merges them into it.
- `input text` crashes on anything beyond ASCII and turns `%s` into a space. Other text goes through the clipboard, using `helper.jar`, run with `app_process` from `/data/local/tmp`.
- `android_awake.rs` keeps one `KeepAwake` helper running per phone. It holds a wake lock, since scrcpy's `-w` only works while charging, and does all the timing itself, so the phone recovers even if the server is killed.
- The helper exits with code 3 once the phone sleeps, so the power button also ends a display kept off indefinitely. The server must not turn the display off again after that; `display_after` decides.
- `phone-control screen-off` starts a second, detached helper (`KeepAwake forever`) that outlives the connection. `set_display` stops it, so the latest request wins.
- **The helper must ignore SIGHUP.** Android sends it when the connection is lost. Without that the helper dies, the display stays off and the phone falls asleep and locks. After changing it, test by dropping the connection while the display is off and waiting past the phone's screen timeout.
- `DisplayManager.requestDisplayPower` looks like the right way to turn the display off, but its signature changed in Android 17 and scrcpy found it unreliable. `DisplayPower.java` uses `SurfaceControl` as scrcpy does.
- An empty text field reports its hint as its text.
- `am start -S` can leave another app's screen on top of the task, so restarting also needs `--activity-clear-task`.
- `am start` succeeds while the phone is locked, so opening an app checks the lock state when another package is on screen.
- Crashes come from logcat's crash buffer, read from the time the action started.

## Testing on a phone

Unit tests do not cover `ios.rs`, `android.rs`, `devices.rs` or `server.rs`, so try changes to them on a real phone or an Android emulator.

- These are personal phones. Check that nothing else is using one first, stick to harmless navigation such as opening Settings, and do not change settings or send anything.
- Do not commit captured trees or screenshots; they contain personal data. Build fixtures with the helpers in the tests.
- To test orientations, use `xcrun devicectl device orientation set`, with rotation unlocked. The screen can take seconds to turn.
- After changing iPhone connection or shutdown code, watch `axauditd` in the phone's log while reading the screen and while killing the server mid-read. Each `needsAX: 1` must be followed by `needsAX: 0`, `cancel` and `dealloc`.
