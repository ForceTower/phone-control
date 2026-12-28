from dataclasses import dataclass, replace
from typing import Any

from pymobiledevice3.remote.core_device.hid_service import (
    DIGITIZER_EDGE_BOTTOM,
    DIGITIZER_EDGE_LEFT,
    DIGITIZER_EDGE_NONE,
    DIGITIZER_EDGE_RIGHT,
    DIGITIZER_EDGE_TOP,
)

from phone_control.screen import PhoneError, Screen

EDGE_DEPTH = 10
TOP_EDGES = {0: DIGITIZER_EDGE_TOP, 90: DIGITIZER_EDGE_LEFT, 180: DIGITIZER_EDGE_BOTTOM, 270: DIGITIZER_EDGE_RIGHT}


@dataclass(frozen=True)
class Panel:
    width: float
    height: float
    turn: int

    @classmethod
    def from_display(cls, display: dict[str, Any]) -> "Panel":
        # An iPad's panel is mounted sideways, and its native orientation says by how much.
        turn = (_degrees(display["currentOrientation"]) + _degrees(display["nativeOrientation"])) % 360
        mode = display["currentMode"]
        short, long = sorted(side / mode["preferredUIScale"] for side in mode["size"])
        width, height = (long, short) if turn in (90, 270) else (short, long)
        return cls(width, height, turn)

    def touch(self, x: float, y: float) -> tuple[float, float]:
        if not (0 <= x <= self.width and 0 <= y <= self.height):
            raise PhoneError(f"({x:.0f}, {y:.0f}) is outside the {self.width:.0f}x{self.height:.0f} screen.")
        across, down = x / self.width, y / self.height
        return {
            0: (across, down),
            90: (down, 1 - across),
            180: (1 - across, 1 - down),
            270: (1 - down, across),
        }[self.turn]

    def system_edge(self, y: float) -> int:
        # iOS ignores system swipes, such as going Home, unless the touch is marked as starting at an edge.
        if y <= EDGE_DEPTH:
            return TOP_EDGES[self.turn]
        if y >= self.height - EDGE_DEPTH:
            return TOP_EDGES[(self.turn + 180) % 360]
        return DIGITIZER_EDGE_NONE

    def align(self, screen: Screen) -> Screen:
        # The system's own screens report upright positions however the device is held.
        if screen.app:
            return screen
        elements = (replace(element, point=self._from_upright(*element.point)) for element in screen.elements)
        return replace(screen, elements=tuple(elements))

    def _from_upright(self, x: float, y: float) -> tuple[float, float]:
        return {
            0: (x, y),
            90: (self.width - y, x),
            180: (self.width - x, self.height - y),
            270: (y, self.height - x),
        }[self.turn]


def _degrees(orientation: str) -> int:
    return int(orientation.removeprefix("rot"))
