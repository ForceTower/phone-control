import re
import xml.etree.ElementTree as ET
from collections.abc import Iterator

from phone_control.screen import Element, Screen

KINDS = (
    ("Switch", "switch"),
    ("ToggleButton", "switch"),
    ("CheckBox", "checkbox"),
    ("RadioButton", "radio button"),
    ("EditText", "text field"),
    ("SeekBar", "slider"),
    ("ImageButton", "button"),
    ("Button", "button"),
)

Bounds = tuple[int, int, int, int]


def parse_screen(xml: str, scale: float) -> Screen:
    end = xml.rindex("</hierarchy>") + len("</hierarchy>")
    root = ET.fromstring(xml[xml.index("<hierarchy") : end])
    nodes = list(_visible(root))
    parents = {child: parent for parent in root.iter() for child in parent}
    order = {node: index for index, node in enumerate(root.iter())}
    controls = [node for node in nodes if _is_control(node)]
    elements = []
    for node in nodes:
        control = _is_control(node)
        if not control and (not _own_label(node) or _owner(node, parents) is not None):
            continue
        x1, y1, x2, y2 = _bounds(node)
        center = ((x1 + x2) / 2, (y1 + y2) / 2)
        if _is_covered(node, center, controls, parents, order):
            continue
        elements.append(_element(node, control, (center[0] / scale, center[1] / scale)))
    package = nodes[0].get("package", "") if nodes else ""
    return Screen(app=package, elements=tuple(elements))


def _element(node: ET.Element, control: bool, point: tuple[float, float]) -> Element:
    kind = _kind(node, control)
    label = _own_label(node) if not control else ", ".join(_labels(node))
    value = ""
    if kind == "text field":
        label = node.get("content-desc") or node.get("hint") or ""
        # An empty field reports its hint as its text.
        typed = node.get("text", "") if node.get("text") != node.get("hint") else ""
        value = "(hidden)" if typed and node.get("password") == "true" else typed
    elif node.get("checkable") == "true":
        value = "on" if node.get("checked") == "true" else "off"
    return Element(
        kind=kind,
        label=label,
        identifier=node.get("resource-id", ""),
        value=value,
        point=point,
        enabled=node.get("enabled") == "true",
        selected=node.get("selected") == "true",
    )


def _visible(root: ET.Element) -> Iterator[ET.Element]:
    for node in root.iter("node"):
        x1, y1, x2, y2 = _bounds(node)
        if x2 > x1 and y2 > y1:
            yield node


def _bounds(node: ET.Element) -> Bounds:
    x1, y1, x2, y2 = (int(number) for number in re.findall(r"-?\d+", node.get("bounds", "[0,0][0,0]")))
    return x1, y1, x2, y2


def _is_control(node: ET.Element) -> bool:
    if any(node.get(flag) == "true" for flag in ("clickable", "long-clickable", "checkable")):
        return True
    # A selected tab is often focusable but no longer clickable.
    return node.get("focusable") == "true" and node.get("scrollable") != "true" and bool(list(_labels(node)))


def _own_label(node: ET.Element) -> str:
    return " ".join((node.get("content-desc") or node.get("text") or "").split())


def _labels(node: ET.Element) -> Iterator[str]:
    if label := _own_label(node):
        yield label
        return
    for child in node:
        if not _is_interactive(child):
            yield from _labels(child)


def _is_interactive(node: ET.Element) -> bool:
    return any(node.get(flag) == "true" for flag in ("clickable", "long-clickable", "checkable", "focusable"))


def _owner(node: ET.Element, parents: dict[ET.Element, ET.Element]) -> ET.Element | None:
    parent = parents.get(node)
    while parent is not None and parent.tag == "node":
        if _is_control(parent):
            return parent
        parent = parents.get(parent)
    return None


def _is_covered(
    node: ET.Element,
    center: tuple[float, float],
    controls: list[ET.Element],
    parents: dict[ET.Element, ET.Element],
    order: dict[ET.Element, int],
) -> bool:
    ancestors = set()
    current = node
    while (current := parents.get(current)) is not None:
        ancestors.add(current)
    descendants = set(node.iter())
    for other in controls:
        if order[other] <= order[node] or other in ancestors or other in descendants:
            continue
        x1, y1, x2, y2 = _bounds(other)
        if x1 <= center[0] < x2 and y1 <= center[1] < y2:
            return True
    return False


def _kind(node: ET.Element, control: bool) -> str:
    name = node.get("class", "").rsplit(".", 1)[-1]
    for suffix, kind in KINDS:
        if name.endswith(suffix):
            return kind
    if node.get("checkable") == "true":
        return "switch"
    if control:
        return "button"
    return "image" if name.endswith("ImageView") else "text"
