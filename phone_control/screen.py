from dataclasses import dataclass

from mcp.server.mcpserver.exceptions import ToolError


SCROLL_STROKES = {
    "down": (0.5, 0.7, 0.5, 0.3),
    "up": (0.5, 0.3, 0.5, 0.7),
    "right": (0.8, 0.5, 0.2, 0.5),
    "left": (0.2, 0.5, 0.8, 0.5),
}


class PhoneError(ToolError):
    pass


@dataclass(frozen=True)
class Element:
    kind: str
    label: str
    identifier: str
    value: str
    point: tuple[float, float]
    enabled: bool = True
    selected: bool = False

    def describe(self) -> str:
        parts = [f"[{self.kind}]", f'"{self.label}"']
        if self.value:
            parts.append(f'value="{self.value}"')
        if self.identifier:
            parts.append(f"id={self.identifier}")
        if self.selected:
            parts.append("selected")
        if not self.enabled:
            parts.append("disabled")
        parts.append(f"at ({self.point[0]:.0f}, {self.point[1]:.0f})")
        return " ".join(parts)


@dataclass(frozen=True)
class Screen:
    app: str
    elements: tuple[Element, ...]
    complete: bool = True
    pid: int | None = None

    def describe(self) -> str:
        lines = [f"App: {self.app or 'none, this is a system screen such as the Home Screen'}"]
        if not self.complete:
            lines.append("The screen was still changing, so identifiers may be missing.")
        if not self.elements:
            lines.append("No accessible elements. Take a screenshot to see what is on screen.")
        lines.extend(element.describe() for element in self.elements if element.kind != "key")
        if any(element.kind == "key" for element in self.elements):
            lines.append("The keyboard is open. Use type_text, or tap a key by its label.")
        return "\n".join(lines)

    def find(self, target: str) -> list[Element]:
        keys = [element for element in self.elements if element.kind == "key"]
        content = [element for element in self.elements if element.kind != "key"]
        wanted = target.casefold()
        rules = (
            lambda e: e.identifier.casefold() == wanted,
            lambda e: e.label.casefold() == wanted,
            lambda e: e.label.casefold().split(", ")[0] == wanted,
            lambda e: wanted in e.label.casefold() or wanted in e.value.casefold(),
        )
        for matches in rules:
            if found := [element for element in content if matches(element)]:
                return found
        return [key for key in keys if wanted in (key.identifier.casefold(), key.label.casefold())]

    def pick(self, target: str) -> Element:
        matches = self.find(target)
        if not matches:
            raise PhoneError(f'Nothing on screen matches "{target}".\n{self.describe()}')
        if len(matches) > 1:
            options = "\n".join(match.describe() for match in matches)
            raise PhoneError(f'"{target}" matches several elements. Use an id or tap_point:\n{options}')
        if not matches[0].enabled:
            raise PhoneError(f"That element is disabled: {matches[0].describe()}")
        return matches[0]
