import asyncio
import contextlib
import plistlib
import re
from collections.abc import AsyncIterator, Awaitable, Callable
from typing import Any, ClassVar, TypeVar

from pymobiledevice3.dtx_service_provider import DtxServiceProvider
from pymobiledevice3.remote.core_device.app_service import AppServiceService
from pymobiledevice3.remote.core_device.device_info import DeviceInfoService, select_display
from pymobiledevice3.remote.core_device.hid_service import (
    HID_BUTTON_STATE_DOWN,
    HID_BUTTON_STATE_UP,
    KEY_A,
    KEY_BACKSPACE,
    KEY_ENTER,
    KEY_LEFT_GUI,
    KEY_V,
    IndigoHIDService,
    UniversalHIDServiceService,
    touch_session,
)
from pymobiledevice3.remote.core_device.pasteboard_service import PasteboardService
from pymobiledevice3.remote.core_device.screen_capture_service import ScreenCaptureService
from pymobiledevice3.remote.remote_service_discovery import RemoteServiceDiscoveryService
from pymobiledevice3.remote.userspace_tunnel import UserspaceRsdTunnel
from pymobiledevice3.services.crash_reports import CrashReportsManager

from phone_control.crash import describe_crash
from phone_control.ios_panel import Panel
from phone_control.ios_screen import parse_screen
from phone_control.picture import scaled_jpeg
from phone_control.screen import SCROLL_STROKES, PhoneError, Screen

BROWSER = "com.apple.mobilesafari"

CONSUMER_PAGE = 0x0C
BUTTONS = {"home": 0x40, "lock": 0x30, "volume_up": 0xE9, "volume_down": 0xEA}

MULTI_TAP_GAP = 0.1

OPERATION_TIMEOUT = 40
TREE_TIMEOUT = 15
TREE_QUIET = 0.3
GOODBYE_TIMEOUT = 1.5
SETTLE_AFTER_INPUT = 0.6
LAUNCH_READS = 2
PASTE_SETTLE = 0.5
PROCESS_CHECK_TIMEOUT = 2
CRASH_REPORT_TIMEOUT = 5
CRASH_FILE = re.compile(r"-(\d{4}-\d{2}-\d{2}-\d{6})[^/]*\.ips$")

T = TypeVar("T")


class _RemoteAccessibility(DtxServiceProvider):
    SERVICE_NAME = "com.apple.accessibility.axAuditDaemon.remoteAXService"
    RSD_SERVICE_NAME = SERVICE_NAME


class IPhone:
    # pymobiledevice3 allows one tunnel per process, so iPhones take turns.
    _lock: ClassVar[asyncio.Lock] = asyncio.Lock()
    _connected: ClassVar["IPhone | None"] = None

    def __init__(self, udid: str):
        self._udid = udid
        self._tunnel: UserspaceRsdTunnel | None = None
        self._running: set[asyncio.Task[Any]] = set()

    async def read_screen(self) -> Screen:
        return await self._run(_read_screen)

    async def screenshot(self) -> bytes:
        return await self._run(_screenshot)

    async def tap(self, target: str, hold: float, times: int) -> Screen:
        async def operation(rsd: RemoteServiceDiscoveryService) -> Screen:
            element = (await _read_screen(rsd)).pick(target)
            await _tap(rsd, *element.point, hold, times)
            return await _settled_screen(rsd)

        return await self._run(operation)

    async def tap_point(self, x: float, y: float, hold: float, times: int) -> Screen:
        async def operation(rsd: RemoteServiceDiscoveryService) -> Screen:
            await _tap(rsd, x, y, hold, times)
            return await _settled_screen(rsd)

        return await self._run(operation)

    async def drag(self, x1: float, y1: float, x2: float, y2: float, duration: float) -> Screen:
        async def operation(rsd: RemoteServiceDiscoveryService) -> Screen:
            await _drag(rsd, await _panel(rsd), x1, y1, x2, y2, duration)
            return await _settled_screen(rsd)

        return await self._run(operation)

    async def scroll(self, direction: str) -> Screen:
        async def operation(rsd: RemoteServiceDiscoveryService) -> Screen:
            panel = await _panel(rsd)
            x1, y1, x2, y2 = SCROLL_STROKES[direction]
            width, height = panel.width, panel.height
            await _drag(rsd, panel, x1 * width, y1 * height, x2 * width, y2 * height, 0.4)
            return await _settled_screen(rsd)

        return await self._run(operation)

    async def type_text(self, text: str, replace: bool, submit: bool) -> Screen:
        async def operation(rsd: RemoteServiceDiscoveryService) -> Screen:
            async with _keyboard(rsd) as press:
                if replace:
                    await press(KEY_LEFT_GUI, KEY_A)
                    await press(KEY_BACKSPACE)
                if text:
                    # Pasting keeps accents intact; key codes follow the phone's keyboard layout.
                    async with _borrowed_clipboard(rsd, text):
                        await press(KEY_LEFT_GUI, KEY_V)
                        await asyncio.sleep(PASTE_SETTLE)
                if submit:
                    await press(KEY_ENTER)
            return await _settled_screen(rsd)

        return await self._run(operation)

    async def press_button(self, name: str) -> None:
        if name not in BUTTONS:
            raise PhoneError(f"An iPhone has no {name} button. Tap the on-screen one instead.")

        async def operation(rsd: RemoteServiceDiscoveryService) -> None:
            async with IndigoHIDService(rsd) as hid:
                await hid.send_button(CONSUMER_PAGE, BUTTONS[name], HID_BUTTON_STATE_DOWN)
                await asyncio.sleep(0.05)
                await hid.send_button(CONSUMER_PAGE, BUTTONS[name], HID_BUTTON_STATE_UP)

        await self._run(operation)

    async def launch_app(self, app: str, restart: bool, options: dict[str, str], arguments: list[str]) -> Screen:
        async def operation(rsd: RemoteServiceDiscoveryService) -> Screen:
            # A running app never sees new options, so they need a fresh start.
            pid = await _launch(rsd, app, restart or bool(options or arguments), options, arguments)
            for _ in range(LAUNCH_READS):
                screen = await _settled_screen(rsd)
                if screen.pid in (pid, None):
                    return screen
            await _raise_if_exited(rsd, pid, app)
            raise PhoneError(
                f"{app} was started but is not in front. The iPhone may be locked, or something else is on top. "
                f"The screen now:\n{screen.describe()}"
            )

        return await self._run(operation)

    async def open_link(self, link: str, app: str | None) -> Screen:
        async def operation(rsd: RemoteServiceDiscoveryService) -> Screen:
            pid = await _launch(rsd, app or BROWSER, link=link)
            for _ in range(LAUNCH_READS):
                screen = await _settled_screen(rsd)
                # The link may hand over to another app, but a system screen means it did not open.
                if screen.app or screen.pid in (pid, None):
                    return screen
            await _raise_if_exited(rsd, pid, app or BROWSER)
            raise PhoneError(
                f"The link did not open. The device may be locked, or asking for confirmation. "
                f"The screen now:\n{screen.describe()}"
            )

        return await self._run(operation)

    async def list_apps(self) -> dict[str, str]:
        async def operation(rsd: RemoteServiceDiscoveryService) -> dict[str, str]:
            async with AppServiceService(rsd) as apps:
                found = await apps.list_apps(include_hidden_apps=False, include_internal_apps=False)
            return {app["bundleIdentifier"]: app.get("name", "") for app in found}

        return await self._run(operation)

    async def close(self) -> None:
        for task in self._running:
            task.cancel()
        await asyncio.gather(*self._running, return_exceptions=True)
        await self._disconnect()

    async def _run(self, operation: Callable[[RemoteServiceDiscoveryService], Awaitable[T]]) -> T:
        # A client that cancels a request must not interrupt the accessibility goodbye.
        task = asyncio.create_task(self._run_exclusively(operation))
        self._running.add(task)
        task.add_done_callback(self._running.discard)
        return await asyncio.shield(task)

    async def _run_exclusively(self, operation: Callable[[RemoteServiceDiscoveryService], Awaitable[T]]) -> T:
        async with self._lock:
            try:
                async with asyncio.timeout(OPERATION_TIMEOUT):
                    return await operation(await self._connect())
            except PhoneError:
                raise
            except Exception as error:
                await self._disconnect()
                detail = str(error) or type(error).__name__
                raise PhoneError(
                    f"The iPhone did not complete that: {detail}. "
                    "Check that it is connected by USB, unlocked and in Developer Mode."
                ) from error

    async def _connect(self) -> RemoteServiceDiscoveryService:
        if self._tunnel is None or self._tunnel.rsd is None:
            if IPhone._connected is not None:
                await IPhone._connected._disconnect()
            IPhone._connected = self
            tunnel = UserspaceRsdTunnel(serial=self._udid, autopair=False, remotepairing_fallback=False)
            await tunnel.aopen()
            self._tunnel = tunnel
        return self._tunnel.rsd

    async def _disconnect(self) -> None:
        tunnel, self._tunnel = self._tunnel, None
        if tunnel is not None:
            with contextlib.suppress(Exception):
                await tunnel.aclose()


async def _launch(
    rsd: RemoteServiceDiscoveryService,
    app: str,
    restart: bool = False,
    options: dict[str, str] | None = None,
    arguments: list[str] | None = None,
    link: str | None = None,
) -> int:
    # pymobiledevice3 has a call for this, but it cannot pass a link.
    request = {
        "applicationSpecifier": {"bundleIdentifier": {"_0": app}},
        "options": {
            "arguments": arguments or [],
            "environmentVariables": options or {},
            "standardIOUsesPseudoterminals": True,
            "startStopped": False,
            "terminateExisting": restart,
            "user": {"shortName": "mobile"},
            "platformSpecificOptions": plistlib.dumps({}),
        },
        "standardIOIdentifiers": {},
    }
    if link is not None:
        request["options"]["payloadURL"] = {"relative": link}
    async with AppServiceService(rsd) as apps:
        launched = await apps.invoke("com.apple.coredevice.feature.launchapplication", request)
    return launched["processToken"]["processIdentifier"]


async def _read_screen(rsd: RemoteServiceDiscoveryService) -> Screen:
    screen = await _fetch_screen(rsd)
    if screen.pid is not None:
        await _raise_if_exited(rsd, screen.pid, screen.app or "The app")
    return (await _panel(rsd)).align(screen)


async def _raise_if_exited(rsd: RemoteServiceDiscoveryService, pid: int, name: str) -> None:
    if await _has_exited(rsd, pid):
        report = await _crash_report(rsd, pid)
        raise PhoneError(f"{name} closed unexpectedly.\n{report or 'No crash report was found.'}")


async def _has_exited(rsd: RemoteServiceDiscoveryService, pid: int) -> bool:
    try:
        async with asyncio.timeout(PROCESS_CHECK_TIMEOUT), AppServiceService(rsd) as apps:
            running = {process["processIdentifier"] for process in await apps.list_processes()}
    except Exception:
        return False
    return bool(running) and pid not in running


async def _crash_report(rsd: RemoteServiceDiscoveryService, pid: int) -> str | None:
    with contextlib.suppress(Exception):
        async with asyncio.timeout(CRASH_REPORT_TIMEOUT), CrashReportsManager(rsd) as reports:
            while True:
                paths = [path for path in await reports.ls("/") if CRASH_FILE.search(path)]
                paths.sort(key=lambda path: CRASH_FILE.search(path)[1], reverse=True)
                for path in paths[:3]:
                    if crash := describe_crash(await reports.afc.get_file_contents(path), pid):
                        return crash
                await asyncio.sleep(0.5)
    return None


async def _fetch_screen(rsd: RemoteServiceDiscoveryService) -> Screen:
    provider = _RemoteAccessibility(rsd)
    await provider.connect()
    pushes: asyncio.Queue[tuple[str, list[Any]]] = asyncio.Queue()
    provider.dtx.ctx["control_dispatch_queue"] = pushes
    control = provider.dtx._ctrl_channel
    try:
        await control.invoke("clientNeedsAccessibility:", True, expects_reply=False)
        return await _latest_screen(pushes)
    finally:
        # Without an acknowledged goodbye the phone keeps rebuilding the tree and its UI stutters.
        with contextlib.suppress(Exception):
            async with asyncio.timeout(GOODBYE_TIMEOUT):
                await control.invoke("clientNeedsAccessibility:", False, expects_reply=True)
        await provider.close()


async def _latest_screen(pushes: "asyncio.Queue[tuple[str, list[Any]]]") -> Screen:
    loop = asyncio.get_running_loop()
    deadline = loop.time() + TREE_TIMEOUT
    latest: Screen | None = None
    while True:
        remaining = deadline - loop.time()
        wait = min(TREE_QUIET, remaining) if latest and latest.complete else remaining
        try:
            _, arguments = await asyncio.wait_for(pushes.get(), max(wait, 0))
        except TimeoutError:
            break
        if arguments and isinstance(arguments[0], bytes):
            latest = parse_screen(arguments[0]) or latest
    if latest is None:
        raise PhoneError("The iPhone sent no accessibility information. Take a screenshot instead.")
    return latest


async def _settled_screen(rsd: RemoteServiceDiscoveryService) -> Screen:
    await asyncio.sleep(SETTLE_AFTER_INPUT)
    return await _read_screen(rsd)


async def _screenshot(rsd: RemoteServiceDiscoveryService) -> bytes:
    async with ScreenCaptureService(rsd) as capture:
        png = (await capture.capture_screenshot())["image"]
    display = await _display(rsd)
    return scaled_jpeg(png, display["currentMode"]["preferredUIScale"])


async def _display(rsd: RemoteServiceDiscoveryService) -> dict[str, Any]:
    async with DeviceInfoService(rsd) as info:
        return select_display(await info.get_display_info())


async def _panel(rsd: RemoteServiceDiscoveryService) -> Panel:
    return Panel.from_display(await _display(rsd))


async def _drag(
    rsd: RemoteServiceDiscoveryService, panel: Panel, x1: float, y1: float, x2: float, y2: float, duration: float
) -> None:
    start, end = panel.touch(x1, y1), panel.touch(x2, y2)
    async with IndigoHIDService(rsd) as hid:
        await hid.drag(*start, *end, duration=duration, edge=panel.system_edge(y1))


async def _tap(rsd: RemoteServiceDiscoveryService, x: float, y: float, hold: float, times: int) -> None:
    point = (await _panel(rsd)).touch(x, y)
    async with IndigoHIDService(rsd) as hid:
        for tap in range(times):
            if tap:
                await asyncio.sleep(MULTI_TAP_GAP)
            await hid.tap(*point, hold=hold)


@contextlib.asynccontextmanager
async def _keyboard(rsd: RemoteServiceDiscoveryService) -> AsyncIterator[Callable[..., Awaitable[None]]]:
    async with touch_session(rsd) as hid:
        service = await hid.create_keyboard_service()

        async def press(*keys: int) -> None:
            await _press(hid, service, keys)

        yield press


async def _press(hid: UniversalHIDServiceService, service: int, keys: tuple[int, ...]) -> None:
    held: list[int] = []
    try:
        for key in keys:
            held.append(key)
            await hid.send_keyboard(service, held)
            await asyncio.sleep(0.05)
    finally:
        await hid.send_keyboard(service)
    await asyncio.sleep(0.1)


@contextlib.asynccontextmanager
async def _borrowed_clipboard(rsd: RemoteServiceDiscoveryService, text: str) -> AsyncIterator[None]:
    async with PasteboardService(rsd) as pasteboard:
        previous = await pasteboard.get_text()
        await pasteboard.set_text(text)
    try:
        yield
    finally:
        async with PasteboardService(rsd) as pasteboard:
            await pasteboard.set_text(previous or "")
