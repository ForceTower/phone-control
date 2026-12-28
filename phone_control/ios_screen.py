import plistlib
import re
from typing import Any

from phone_control.screen import Element, Screen

APPLICATION_RESPONSE = 4
ATTRIBUTES_RESPONSE = 5

LABEL = "33"
IDENTIFIER = "25"
VALUE = "53"
FRAME = "21"
TAP_POINT = "112"
TRAITS = "77"
TOKEN = "60"

NOT_ENABLED = 1 << 8
SELECTED = 1 << 3
KINDS = (
    (1 << 5, "key"),
    (1 << 53, "switch"),
    (1 << 10, "search field"),
    (1 << 16, "header"),
    (1 << 1, "link"),
    (1 << 0, "button"),
    (1 << 2, "image"),
    (1 << 6, "text"),
)


def parse_screen(payload: bytes) -> Screen | None:
    archive = _Archive(payload)
    response = archive.root()
    result = archive.mapping(response.get("resultData"))
    if "treeDump" not in result:
        return None

    nodes = []
    pid = None
    for reference in archive.items(result["treeDump"]):
        node = archive.resolve(reference)
        kind = archive.resolve(node.get("associatedRequestType"))
        if kind == ATTRIBUTES_RESPONSE:
            nodes.append(archive.mapping(node["resultData"]))
        elif kind == APPLICATION_RESPONSE and pid is None:
            application = archive.resolve(node.get("resultData")) or {}
            pid = archive.resolve(application.get("pid"))

    complete = any(TAP_POINT in node for node in nodes)
    app, *rest = nodes or [{}]
    name = archive.text(app.get(LABEL)).strip()
    if not name:
        # Widgets on the Home Screen give positions relative to themselves, so taps on them would miss.
        rest = [node for node in rest if _owner(archive, node) in (pid, None)]
    return Screen(
        app=name,
        elements=tuple(element for node in rest if (element := _element(archive, node))),
        complete=complete,
        pid=pid,
    )


def _owner(archive: "_Archive", node: dict[str, Any]) -> int | None:
    token = archive.mapping(node.get(TOKEN))
    data = archive.data(token.get("ElementData"))
    return int.from_bytes(data[:4], "little") if data else None


def _element(archive: "_Archive", node: dict[str, Any]) -> Element | None:
    frame = archive.numbers(node.get(FRAME))
    if len(frame) != 4 or frame[2] <= 0 or frame[3] <= 0:
        return None
    x, y, width, height = frame
    point = archive.numbers(node.get(TAP_POINT)) or (x + width / 2, y + height / 2)
    # iOS reports (-1, -1) for elements covered by something else.
    if min(point) < 0:
        return None
    traits = archive.resolve(node.get(TRAITS)) or 0
    return Element(
        kind=next((name for bit, name in KINDS if traits & bit), "element"),
        label=archive.text(node.get(LABEL)),
        identifier=archive.text(node.get(IDENTIFIER)),
        value=archive.text(node.get(VALUE)),
        point=(point[0], point[1]),
        enabled=not traits & NOT_ENABLED,
        selected=bool(traits & SELECTED),
    )


class _Archive:
    def __init__(self, payload: bytes):
        archive = plistlib.loads(payload)
        self._objects = archive["$objects"]
        self._root = archive["$top"]["root"]

    def root(self) -> dict[str, Any]:
        return self.resolve(self._root)

    def resolve(self, value: Any) -> Any:
        if isinstance(value, plistlib.UID):
            value = self._objects[value.data]
        return None if value == "$null" else value

    def items(self, value: Any) -> list[Any]:
        value = self.resolve(value)
        return value.get("NS.objects", []) if isinstance(value, dict) else []

    def mapping(self, value: Any) -> dict[str, Any]:
        value = self.resolve(value)
        if not isinstance(value, dict) or "NS.keys" not in value:
            return {}
        keys = (str(self.resolve(key)) for key in value["NS.keys"])
        return dict(zip(keys, value["NS.objects"], strict=True))

    def text(self, value: Any) -> str:
        value = self.resolve(value)
        while isinstance(value, dict):
            value = self.resolve(value.get("NSString", value.get("NS.string")))
        return "" if value is None else str(value)

    def data(self, value: Any) -> bytes:
        value = self.resolve(value)
        if isinstance(value, dict):
            value = self.resolve(value.get("NS.data"))
        return value or b""

    def numbers(self, value: Any) -> tuple[float, ...]:
        value = self.resolve(value)
        if not isinstance(value, dict):
            return ()
        text = self.resolve(value.get("NS.rectval", value.get("NS.pointval")))
        return tuple(float(number) for number in re.findall(r"-?[\d.]+(?:e-?\d+)?", text or ""))
