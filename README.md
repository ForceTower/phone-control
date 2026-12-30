# phone-control

An MCP server that lets an agent see and control real iPhones, iPads and Android phones. Nothing is installed on the phone: no WebDriverAgent, no signing, no root.

## Requirements

- Python 3.11 or later
- **iPhone and iPad:** iOS or iPadOS 27 or later, connected by USB, trusted and in Developer Mode, with the developer disk image mounted (Xcode does this when it prepares the device). "Enable UI Automation" can stay off
- **Android:** USB debugging turned on, and `adb` on the `PATH` or in the Android SDK folder. Emulators work too

## Install

```sh
python3.13 -m venv .venv
.venv/bin/pip install -e '.[dev]'
claude mcp add --scope user phone-control -- "$PWD/.venv/bin/phone-control"
```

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
| `wait_for` | Waits until an element appears or disappears, up to a timeout |
| `launch_app`, `list_apps` | Opens an app, or lists the installed ones. `options` passes iOS environment variables or Android string extras to a debug build, and `arguments` passes iOS launch arguments |
| `open_link` | Opens a web page or deep link. On iOS a deep link also needs its app's bundle id |

With one phone connected, tools use it automatically. With several, pass `device`.

If an app crashes during an action, the tool returns an error with a summary of the crash.

## How it works

| Job | iPhone | Android |
|---|---|---|
| Connection | A tunnel inside the server, from [pymobiledevice3](https://github.com/doronz88/pymobiledevice3) | `adb` |
| Reading the screen | `axAuditDaemon.remoteAXService` | `uiautomator dump` |
| Touches and buttons | `coredevice.hid.indigo` | `input` |
| Typing | Clipboard, then ⌘V from a virtual keyboard | `input text`, or clipboard and paste for text beyond ASCII |
| Screenshots | `coredevice.screencaptureservice` | `screencap` |

## Limits

- Typing can briefly replace the phone's clipboard. Text is put back afterwards, but a copied image is lost.
- Face ID, fingerprints and passcodes still need a person.
- There are no two-finger gestures, such as pinch.
- **iPhone and iPad:** rely on private Apple services, so an iOS update can break this. Typing interrupts the camera. Several devices take turns rather than running at once. The contents of Home Screen widgets are not listed; use `screenshot`.
- **Android:** a screen that never stops animating may not be readable; use `screenshot`. Reading the screen fails while a UI test is running on the phone.

## Development

`.venv/bin/python -m pytest` covers the screen and crash decoders and needs no phone.

`phone_control/clipboard.jar` is built from `android-helper/Clipboard.java` by `android-helper/build.sh`, which needs a JDK and the Android SDK.

## License

GPL-3.0-or-later, the same as pymobiledevice3. See [LICENSE](LICENSE).
