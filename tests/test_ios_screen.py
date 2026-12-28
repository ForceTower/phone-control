import plistlib

import pytest

from phone_control.ios_screen import parse_screen

BUTTON = 1 << 33 | 1
SWITCH = 1 << 53 | BUTTON
DISABLED = 1 << 8 | BUTTON


class Archiver:
    def __init__(self):
        self.objects = ["$null"]

    def add(self, value):
        if value is None:
            return plistlib.UID(0)
        self.objects.append(value)
        return plistlib.UID(len(self.objects) - 1)

    def array(self, items):
        return self.add({"NS.objects": items})

    def mapping(self, values):
        keys = [self.add(key) for key in values]
        return self.add({"NS.keys": keys, "NS.objects": list(values.values())})

    def dump(self, root):
        return plistlib.dumps({"$objects": self.objects, "$top": {"root": root}}, fmt=plistlib.FMT_BINARY)


def push(*nodes):
    archive = Archiver()
    entries = [archive.add({"associatedRequestType": 4, "resultData": archive.add({"pid": 1})})]
    for node in nodes:
        values = {}
        if "label" in node:
            string = archive.add({"NS.string": node["label"]})
            values[33] = archive.add({"NSString": string})
        if "id" in node:
            values[25] = archive.add(node["id"])
        if "value" in node:
            values[53] = archive.add(node["value"])
        if "frame" in node:
            values[21] = archive.add({"NS.special": 3, "NS.rectval": archive.add(node["frame"])})
        if "point" in node:
            values[112] = archive.add({"NS.special": 1, "NS.pointval": archive.add(node["point"])})
        if "owner" in node:
            data = archive.add({"NS.data": node["owner"].to_bytes(4, "little") + bytes(16)})
            values[60] = archive.mapping({"ElementData": data})
        values[77] = archive.add(node.get("traits", 0))
        entries.append(archive.add({"associatedRequestType": 5, "resultData": archive.mapping(values)}))
    result = archive.mapping({"treeDump": archive.array(entries), "treeDumpType": archive.add(1)})
    return archive.dump(archive.add({"associatedRequestType": 11, "resultData": result}))


APP = {"label": "Settings", "frame": "{{0, 0}, {430, 932}}", "point": "{215, 466}"}
WIFI = {
    "label": "Wi-Fi, HomeNetwork",
    "id": "settings.wifi",
    "frame": "{{20, 353}, {390, 52}}",
    "point": "{215, 379}",
    "traits": BUTTON,
}
AIRPLANE = {
    "label": "Airplane Mode",
    "id": "settings.airplane",
    "value": "0",
    "frame": "{{20, 301}, {390, 52}}",
    "point": "{360.5, 327}",
    "traits": SWITCH,
}
HOTSPOT = {"label": "Personal Hotspot", "frame": "{{20, 509}, {390, 52}}", "point": "{215, 535}", "traits": DISABLED}


def test_reads_the_app_and_its_elements():
    screen = parse_screen(push(APP, WIFI, AIRPLANE))

    assert screen.app == "Settings"
    assert screen.pid == 1
    assert screen.complete
    assert [element.identifier for element in screen.elements] == ["settings.wifi", "settings.airplane"]
    assert screen.elements[0].point == (215, 379)


def test_switch_is_tapped_on_its_control_not_its_row():
    (switch,) = parse_screen(push(APP, AIRPLANE)).elements

    assert (switch.kind, switch.value, switch.point) == ("switch", "0", (360.5, 327))


def test_first_push_without_tap_points_is_incomplete_and_uses_the_frame_centre():
    screen = parse_screen(push({"label": "App"}, {"label": "Go", "frame": "{{10, 20}, {30, 40}}"}))

    assert not screen.complete
    assert screen.elements[0].point == (25, 40)


def test_fractional_frames():
    (element,) = parse_screen(push(APP, {"frame": "{{185, 70.666666666666657}, {59.5, 2.5e1}}"})).elements

    assert element.point == (214.75, pytest.approx(83.1667, abs=1e-3))


def test_elements_without_a_visible_frame_are_skipped():
    assert parse_screen(push(APP, {"label": "x"}, {"label": "y", "frame": "{{0, 0}, {0, 0}}"})).elements == ()


def test_widget_contents_are_skipped_on_the_home_screen_only():
    icon = {"label": "Photos", "frame": "{{0, 0}, {60, 60}}", "point": "{30, 30}", "owner": 1}
    widget = {"label": "Play", "frame": "{{0, 0}, {60, 60}}", "point": "{30, 30}", "owner": 2}

    home = parse_screen(push({**APP, "label": " "}, icon, widget))
    assert home.app == ""
    assert [e.label for e in home.elements] == ["Photos"]
    assert [e.label for e in parse_screen(push(APP, icon, widget)).elements] == ["Photos", "Play"]


def test_covered_elements_are_skipped():
    covered = {**WIFI, "point": "{-1, -1}"}

    assert parse_screen(push(APP, covered)).elements == ()


def test_keyboard_keys_are_summarised_and_only_match_exactly():
    def key(label):
        return {"label": label, "frame": "{{5, 636}, {42, 56}}", "point": "{25, 664}", "traits": 1 << 5}

    screen = parse_screen(push(APP, WIFI, key("W"), key("Wi-Fi")))

    assert '"W"' not in screen.describe()
    assert "keyboard is open" in screen.describe()
    assert [e.kind for e in screen.find("w")] == ["button"]
    assert [e.label for e in parse_screen(push(APP, key("W"))).find("w")] == ["W"]
    assert parse_screen(push(APP, key("space"))).find("spa") == []


def test_notifications_are_not_screens():
    archive = Archiver()

    assert parse_screen(archive.dump(archive.add({"notification": 7, "resultData": plistlib.UID(0)}))) is None


@pytest.mark.parametrize("target", ["settings.wifi", "Wi-Fi, HomeNetwork", "wi-fi", "homenet"])
def test_finds_by_id_label_title_or_part(target):
    (found,) = parse_screen(push(APP, WIFI, AIRPLANE)).find(target)

    assert found.identifier == "settings.wifi"


def test_an_exact_label_beats_a_partial_one():
    general = {"label": "General", "frame": "{{0, 0}, {10, 10}}"}
    longer = {"label": "General Settings", "frame": "{{0, 20}, {10, 10}}"}

    assert [e.label for e in parse_screen(push(APP, longer, general)).find("General")] == ["General"]


def test_disabled_elements_are_marked():
    (element,) = parse_screen(push(APP, HOTSPOT)).elements

    assert not element.enabled
    assert "disabled" in element.describe()
