import asyncio
import os
import signal
from typing import Annotated, Literal

from mcp.server.mcpserver import Image, MCPServer
from mcp_types import ToolAnnotations
from pydantic import Field

from phone_control.devices import Phones
from phone_control.devices import list_devices as find_devices

INSTRUCTIONS = """Drives real iPhones, iPads and Android phones connected to this computer.
Start with read_screen: it is text, and gives each element's label, id and position.
Prefer tap with an id or label. Use screenshot and tap_point only for things read_screen does not list.
Positions are in points from the top left, and match pixels in the screenshot.
Actions return the screen as it looks afterwards, so there is no need to read it again.
Only visible elements are listed; scroll to reach more.
With several phones connected, pass device on every call; list_devices gives the ids.
This is someone's real phone: ask before sending, buying, deleting or changing settings they did not mention."""

READ_ONLY = ToolAnnotations(read_only_hint=True)

server = MCPServer("phone-control", instructions=INSTRUCTIONS, log_level="WARNING")
phones = Phones()

DeviceId = Annotated[str | None, Field(description="Id from list_devices; only needed with several phones")]
Hold = Annotated[float, Field(ge=0.05, le=5, description="Seconds to hold; about 1 is a long press")]
Times = Annotated[int, Field(ge=1, le=3, description="How many quick taps; 2 is a double tap")]


@server.tool(annotations=READ_ONLY)
async def list_devices() -> str:
    """List the connected phones and their ids."""
    return "\n".join(device.describe() for device in await find_devices()) or "No phones are connected."


@server.tool(annotations=READ_ONLY)
async def read_screen(device: DeviceId = None) -> str:
    """List the visible elements with their labels, ids, values and positions."""
    return (await (await phones.get(device)).read_screen()).describe()


@server.tool(annotations=READ_ONLY)
async def screenshot(device: DeviceId = None) -> Image:
    """Take a picture of the screen."""
    return Image(data=await (await phones.get(device)).screenshot(), format="jpeg")


@server.tool()
async def tap(target: str, hold: Hold = 0.05, times: Times = 1, device: DeviceId = None) -> str:
    """Tap the element with this id or label."""
    return (await (await phones.get(device)).tap(target, hold, times)).describe()


@server.tool()
async def tap_point(x: float, y: float, hold: Hold = 0.05, times: Times = 1, device: DeviceId = None) -> str:
    """Tap a position on the screen."""
    return (await (await phones.get(device)).tap_point(x, y, hold, times)).describe()


@server.tool()
async def scroll(direction: Literal["up", "down", "left", "right"], device: DeviceId = None) -> str:
    """Scroll to reveal content in this direction."""
    return (await (await phones.get(device)).scroll(direction)).describe()


@server.tool()
async def drag(
    from_x: float,
    from_y: float,
    to_x: float,
    to_y: float,
    duration: Annotated[float, Field(ge=0.1, le=5)] = 0.4,
    device: DeviceId = None,
) -> str:
    """Drag from one position to another, for sliders, sheets and custom gestures.

    Start at the very top or bottom of the screen for system swipes, such as going Home or opening notifications."""
    return (await (await phones.get(device)).drag(from_x, from_y, to_x, to_y, duration)).describe()


@server.tool()
async def type_text(text: str, replace: bool = False, submit: bool = False, device: DeviceId = None) -> str:
    """Type into the focused field; tap the field first. replace clears it before, submit presses Return after."""
    return (await (await phones.get(device)).type_text(text, replace, submit)).describe()


@server.tool()
async def press_button(
    name: Literal["home", "back", "lock", "volume_up", "volume_down"], device: DeviceId = None
) -> str:
    """Press a hardware or system button. back is Android only."""
    await (await phones.get(device)).press_button(name)
    return f"Pressed {name}."


@server.tool()
async def launch_app(app: str, restart: bool = False, device: DeviceId = None) -> str:
    """Open an app by its iOS bundle id or Android package name. restart closes it first."""
    return (await (await phones.get(device)).launch_app(app, restart)).describe()


@server.tool(annotations=READ_ONLY)
async def list_apps(device: DeviceId = None) -> str:
    """List installed apps with the ids launch_app expects."""
    apps = await (await phones.get(device)).list_apps()
    return "\n".join(sorted(f"{name}: {app}" if name else app for app, name in apps.items()))


async def _stop() -> None:
    await phones.close()
    # The stdio transport blocks in a thread waiting for input, which would keep the process alive.
    os._exit(0)


async def _serve() -> None:
    loop = asyncio.get_running_loop()
    stopping: list[asyncio.Task[None]] = []
    for signum in (signal.SIGINT, signal.SIGTERM):
        loop.add_signal_handler(signum, lambda: stopping.append(loop.create_task(_stop())))
    try:
        await server.run_stdio_async()
    finally:
        await phones.close()


def main() -> None:
    asyncio.run(_serve())
