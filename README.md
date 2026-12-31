# phone-control

An MCP server that lets an agent see and control real iPhones, iPads and Android phones. Nothing is installed on the phone: no WebDriverAgent, no signing, no root.

## Requirements

- macOS, and Rust 1.100 or later to build it
- **iPhone and iPad:** iOS or iPadOS 27 or later, connected by USB, trusted and in Developer Mode, with the developer disk image mounted (Xcode does this when it prepares the device). "Enable UI Automation" can stay off
- **Android:** USB debugging turned on, and `adb` on the `PATH` or in the Android SDK folder. Emulators work too

## Install

```sh
cargo install --git https://github.com/ForceTower/phone-control
```

Then add it to your agent:

```sh
claude mcp add --scope user phone-control -- ~/.cargo/bin/phone-control
codex mcp add phone-control -- ~/.cargo/bin/phone-control
```

## Wi-Fi

Phones and iPads can keep working after you unplug them. Connect them by USB once and run:

```sh
phone-control pair
```

From then on the cable is used when it is plugged in, and Wi-Fi when it is not. The device has to be awake and on the same network. macOS asks once whether `phone-control`, or the app you run agents from, may find devices on your network.

- **iPhone and iPad:** pairing saves a key for each device in `~/Library/Application Support/phone-control`, readable only by you. Anyone who gets that key and is on your network can control the device.
- **Android:** needs Android 11 or later. Pairing turns on wireless debugging if it is off, which the phone may ask you to allow. Only computers you allowed to debug the phone can connect. If Android turns wireless debugging off again, run `phone-control pair` once more.
Several computers can pair with the same device. Run `phone-control pair` on each.

`phone-control unpair` deletes the keys and stops using Wi-Fi, but leaves wireless debugging on. Without pairing, `phone-control` does not look for devices on the network.

## Tools

| Tool | What it does |
|---|---|
| `list_devices` | Lists the connected phones |
| `read_screen` | Lists visible elements with their labels, ids, values and positions |
| `screenshot` | Takes a picture of the screen |
| `tap`, `tap_point` | Taps an element or a position; `hold` makes it a long press, and `times=2` a double tap |
| `scroll`, `drag` | Scrolls, or drags between two positions. Dragging from the top or bottom edge does system swipes, such as going Home |
| `type_text` | Types into the focused field, accents included |
| `press_button` | Home, lock, volume, and back on Android |
| `set_display` | Turns an Android phone's display off while it keeps working, or back on. iPhones and iPads go to their lowest brightness instead |
| `wait_for` | Waits until an element appears or disappears, up to a timeout |
| `launch_app`, `list_apps` | Opens an app, or lists the installed ones. `options` passes iOS environment variables or Android string extras to a debug build, and `arguments` passes iOS launch arguments |
| `open_link` | Opens a web page or deep link. On iOS a deep link also needs its app's bundle id |

With one phone connected, tools use it automatically. With several, pass `device`.

If an app crashes during an action, the tool returns an error with a summary of the crash. If the device is asleep the tool says so, and a locked device is marked as locked.

A device stays awake, and so unlocked, until about 5 minutes after the last action. After that it goes to sleep as usual. No setting is changed.

An Android phone can also work with its display off. It then looks asleep but is still unlocked, so keep it somewhere safe. The display comes back on after the same 5 minutes, or when the connection is lost.

To go past the 5 minutes, ask to keep the display off indefinitely. It then stays off, with the phone awake, until you ask for it back on, press the power button, close the agent or lose the connection.

For an Android phone that stays plugged in, there is also a command that needs no agent:

```sh
phone-control screen-off    # display off, phone awake
phone-control screen-on     # back to normal
```

It runs on the phone itself, so it goes on without the computer until `screen-on`, the power button or a restart. A phone that was unlocked stays unlocked all that time.

iPhones and iPads can only be dimmed, as no way to turn off their display without locking them is known. The brightness goes back to within a few percent of what it was after the same 5 minutes, or when the server closes. If the connection is lost or the device is locked first, it can stay dim; use `set_display` again or raise it by hand.

## How it works

| Job | iPhone and iPad | Android |
|---|---|---|
| Connection | A tunnel inside the server over USB or Wi-Fi, from [idevice](https://github.com/jkcoxson/idevice) | `adb`, over USB or wireless debugging |
| Reading the screen | `axAuditDaemon.remoteAXService` | The classes behind `uiautomator dump` |
| Touches and buttons | `coredevice.hid.indigo` | `input` |
| Typing | Clipboard, then ⌘V from a virtual keyboard | `input text`, or clipboard and paste for text beyond ASCII |
| Screenshots | `coredevice.screencaptureservice` | `screencap` |

## Limits

- Typing can briefly replace the phone's clipboard. Text is put back afterwards, but a copied image is lost.
- Face ID, fingerprints and passcodes still need a person.
- There are no two-finger gestures, such as pinch.
- Unplugging in the middle of an action can make that action fail. The next one uses Wi-Fi.
- **iPhone and iPad:** rely on private Apple services, so an iOS update can break this. Typing interrupts the camera. The contents of Home Screen widgets are not listed; use `screenshot`.
- **Android:** on a screen that never stops changing, reading takes a few seconds longer and may be slightly out of date. Reading the screen fails while a UI test is running on the phone.

## Development

With [mise](https://mise.jdx.dev), `mise install` gets the right Rust version, and `mise run check` runs the formatting, lint and test checks. They need no phone. `mise tasks` lists the rest.

`assets/helper.jar` is built from `android-helper` by `mise run helper`, which needs a JDK and the Android SDK. It runs from the phone's temporary folder and is not installed as an app. Turning the display off follows how [scrcpy](https://github.com/Genymobile/scrcpy) does it.

## License

Copyright (C) 2026 João Sena, https://github.com/ForceTower/phone-control

GPL-3.0-or-later. You may use, change and share it, as long as you keep this notice and share your version under the same license. See [LICENSE](LICENSE).
