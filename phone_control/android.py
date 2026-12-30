import asyncio
import base64
import contextlib
import os
import re
import shlex
import shutil
from collections.abc import AsyncIterator, Awaitable, Callable
from importlib.resources import files
from pathlib import Path

from phone_control.android_screen import parse_screen
from phone_control.crash import describe_logcat_crash
from phone_control.picture import scaled_jpeg
from phone_control.screen import SCROLL_STROKES, PhoneError, Screen

BUTTONS = {"home": 3, "back": 4, "volume_up": 24, "volume_down": 25, "lock": 26}
ENTER = 66
DELETE = 67
PASTE = 279
SELECT_ALL = "input keycombination 113 29"
MULTI_TAP_GAP = "; sleep 0.05; "

COMMAND_TIMEOUT = 30
SETTLE_AFTER_INPUT = 0.3
PASTE_SETTLE = 0.5
READ_ATTEMPTS = 3

HELPER = "/data/local/tmp/phone-control-clipboard.jar"
SDK_LOCATIONS = ("~/Library/Android/sdk", "~/Android/Sdk")


def find_adb() -> str | None:
    if adb := shutil.which("adb"):
        return adb
    roots = (os.environ.get("ANDROID_HOME"), os.environ.get("ANDROID_SDK_ROOT"), *SDK_LOCATIONS)
    candidates = (Path(root).expanduser() / "platform-tools" / "adb" for root in roots if root)
    return next((str(path) for path in candidates if path.exists()), None)


async def run_adb(*arguments: str) -> bytes:
    adb = find_adb()
    if adb is None:
        raise PhoneError("adb was not found. Install Android platform-tools or set ANDROID_HOME.")
    process = await asyncio.create_subprocess_exec(
        adb,
        *arguments,
        stdin=asyncio.subprocess.DEVNULL,
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.PIPE,
    )
    try:
        async with asyncio.timeout(COMMAND_TIMEOUT):
            output, errors = await process.communicate()
    except TimeoutError:
        raise PhoneError(f"The Android phone did not answer within {COMMAND_TIMEOUT} seconds.") from None
    finally:
        if process.returncode is None:
            process.kill()
            await process.wait()
    if process.returncode:
        message = (errors or output).decode(errors="replace").strip()
        raise PhoneError(f"The Android phone did not complete that: {message[:500]}")
    return output


class AndroidPhone:
    def __init__(self, serial: str):
        self._serial = serial
        self._lock = asyncio.Lock()
        self._has_helper = False

    async def read_screen(self) -> Screen:
        async with self._lock:
            return await self._read_checked(await self._now())

    async def screenshot(self) -> bytes:
        async with self._lock:
            png = await run_adb("-s", self._serial, "exec-out", "screencap -p")
            return scaled_jpeg(png[png.index(b"\x89PNG") :], await self._scale())

    async def tap(self, target: str, hold: float, times: int) -> Screen:
        async def action() -> None:
            x, y = (await self._read()).pick(target).point
            await self._swipe(x, y, x, y, hold, times)

        return await self._perform(action)

    async def tap_point(self, x: float, y: float, hold: float, times: int) -> Screen:
        return await self._perform(lambda: self._swipe(x, y, x, y, hold, times))

    async def drag(self, x1: float, y1: float, x2: float, y2: float, duration: float) -> Screen:
        return await self._perform(lambda: self._swipe(x1, y1, x2, y2, duration))

    async def scroll(self, direction: str) -> Screen:
        async def action() -> None:
            width, height = await self._size()
            x1, y1, x2, y2 = SCROLL_STROKES[direction]
            await self._swipe(x1 * width, y1 * height, x2 * width, y2 * height, 0.4)

        return await self._perform(action)

    async def type_text(self, text: str, replace: bool, submit: bool) -> Screen:
        async def action() -> None:
            if replace:
                await self._shell(f"{SELECT_ALL}; input keyevent {DELETE}")
            if _is_plain(text):
                await self._shell(f"input text {shlex.quote(text)}")
            elif text:
                async with self._borrowed_clipboard(text):
                    await self._shell(f"input keyevent {PASTE}")
                    await asyncio.sleep(PASTE_SETTLE)
            if submit:
                await self._shell(f"input keyevent {ENTER}")

        return await self._perform(action)

    async def press_button(self, name: str) -> None:
        async with self._lock:
            await self._shell(f"input keyevent {BUTTONS[name]}")

    async def launch_app(self, app: str, restart: bool, options: dict[str, str], arguments: list[str]) -> Screen:
        if arguments:
            raise PhoneError("Android apps take no launch arguments. Use options instead.")

        async def action() -> None:
            query = "cmd package resolve-activity --brief -a android.intent.action.MAIN"
            answer = await self._shell(f"{query} -c android.intent.category.LAUNCHER {shlex.quote(app)}")
            activity = answer.strip().splitlines()[-1] if answer.strip() else ""
            if "/" not in activity:
                raise PhoneError(f'"{app}" is not installed or cannot be opened. Use list_apps to find its id.')
            # Another app's screen can sit on top of this one's task and survive a force stop.
            # A running app may ignore new options, so they need a fresh start.
            fresh = "-S --activity-clear-task " if restart or options else ""
            extras = "".join(f" --es {shlex.quote(name)} {shlex.quote(value)}" for name, value in options.items())
            await self._start(f"{fresh}-n {shlex.quote(activity)}{extras}")

        return await self._opened(await self._perform(action), app)

    async def open_link(self, link: str, app: str | None) -> Screen:
        target = f" -p {shlex.quote(app)}" if app else ""
        action = f"-a android.intent.action.VIEW -d {shlex.quote(link)}{target}"
        return await self._opened(await self._perform(lambda: self._start(action)), app)

    async def _start(self, intent: str) -> None:
        await self._shell(f"am start -W {intent}")

    async def _opened(self, screen: Screen, app: str | None) -> Screen:
        # An app may open another app's screen, so a different package alone is not a failure.
        if screen.app != app and await self._is_locked():
            raise PhoneError(f"{app or 'It'} was opened but is not in front, because the phone is locked or its screen is off.")
        return screen

    async def list_apps(self) -> dict[str, str]:
        query = "cmd package query-activities --brief -a android.intent.action.MAIN -c android.intent.category.LAUNCHER"
        async with self._lock:
            activities = re.findall(r"^\s*([\w.]+)/", await self._shell(query), re.MULTILINE)
        return dict.fromkeys(activities, "")

    async def close(self) -> None:
        pass

    async def _perform(self, action: Callable[[], Awaitable[None]]) -> Screen:
        async with self._lock:
            started = await self._now()
            await action()
            await asyncio.sleep(SETTLE_AFTER_INPUT)
            return await self._read_checked(started)

    async def _now(self) -> str:
        return (await self._shell("date +%s.%N")).strip()[:14]

    async def _read_checked(self, started: str) -> Screen:
        screen = await self._read()
        log = await self._shell(f"logcat -b crash -d -v raw -T {started}")
        if crash := describe_logcat_crash(log):
            raise PhoneError(f"{crash}\n\nThe screen now:\n{screen.describe()}")
        return screen

    async def _read(self) -> Screen:
        output = ""
        for _ in range(READ_ATTEMPTS):
            output = (await run_adb("-s", self._serial, "exec-out", "uiautomator dump /dev/tty")).decode(errors="replace")
            if "</hierarchy>" in output:
                return parse_screen(output, await self._scale())
        if "Awake" not in await self._shell("dumpsys power | grep mWakefulness="):
            raise PhoneError("The phone's screen is off. Wake it with press_button lock.")
        raise PhoneError(f"The screen could not be read, so take a screenshot instead. Android said: {output.strip()[:300]}")

    async def _is_locked(self) -> bool:
        state = await self._shell("dumpsys power | grep mWakefulness=; dumpsys window policy")
        if "mWakefulness=Awake" not in state:
            return True
        return bool(re.search(r"^\s*showing=true", state, re.MULTILINE)) and "occluded=true" not in state

    async def _swipe(self, x1: float, y1: float, x2: float, y2: float, duration: float, times: int = 1) -> None:
        width, height = await self._size()
        for x, y in ((x1, y1), (x2, y2)):
            if not (0 <= x <= width and 0 <= y <= height):
                raise PhoneError(f"({x:.0f}, {y:.0f}) is outside the {width:.0f}x{height:.0f} screen.")
        scale = await self._scale()
        points = " ".join(str(round(value * scale)) for value in (x1, y1, x2, y2))
        await self._shell(MULTI_TAP_GAP.join([f"input swipe {points} {round(duration * 1000)}"] * times))

    async def _scale(self) -> float:
        return int(re.findall(r"density: (\d+)", await self._shell("wm density"))[-1]) / 160

    async def _size(self) -> tuple[float, float]:
        output = await self._shell("dumpsys window displays | grep -m1 -oE 'cur=[0-9]+x[0-9]+'")
        width, height = (int(side) for side in re.findall(r"\d+", output))
        scale = await self._scale()
        return width / scale, height / scale

    @contextlib.asynccontextmanager
    async def _borrowed_clipboard(self, text: str) -> AsyncIterator[None]:
        previous = await self._swap_clipboard(base64.b64encode(text.encode()).decode())
        try:
            yield
        finally:
            await self._swap_clipboard(previous)

    async def _swap_clipboard(self, encoded: str) -> str:
        if not self._has_helper:
            await run_adb("-s", self._serial, "push", str(files("phone_control") / "clipboard.jar"), HELPER)
            self._has_helper = True
        output = await self._shell(f"CLASSPATH={HELPER} app_process / Clipboard {encoded}")
        found = re.search(r"^previous:(\S*)", output, re.MULTILINE)
        if found is None:
            raise PhoneError(f"The phone's clipboard could not be used: {output.strip()[:300]}")
        return found[1]

    async def _shell(self, command: str) -> str:
        return (await run_adb("-s", self._serial, "shell", command)).decode(errors="replace")


def _is_plain(text: str) -> bool:
    # Android's input command only knows ASCII, and turns "%s" into a space.
    return bool(re.fullmatch(r"[ -~]+", text)) and "%s" not in text
