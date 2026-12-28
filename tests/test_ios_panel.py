import pytest
from pymobiledevice3.remote.core_device.hid_service import (
    DIGITIZER_EDGE_BOTTOM,
    DIGITIZER_EDGE_LEFT,
    DIGITIZER_EDGE_NONE,
    DIGITIZER_EDGE_RIGHT,
    DIGITIZER_EDGE_TOP,
)

from phone_control.ios_panel import Panel
from phone_control.screen import Element, PhoneError, Screen


def panel(current, native, size, scale):
    return Panel.from_display({
        "currentOrientation": current,
        "nativeOrientation": native,
        "currentMode": {"size": size, "preferredUIScale": scale},
    })


def iphone(current):
    return panel(current, "rot0", [1290, 2796], 3)


def ipad(current):
    return panel(current, "rot270", [2420, 1668], 2)


@pytest.mark.parametrize(
    ("held", "turn", "size"),
    [
        (iphone("rot0"), 0, (430, 932)),
        (iphone("rot90"), 90, (932, 430)),
        (iphone("rot270"), 270, (932, 430)),
        (ipad("rot90"), 0, (834, 1210)),
        (ipad("rot180"), 90, (1210, 834)),
        (ipad("rot270"), 180, (834, 1210)),
        (ipad("rot0"), 270, (1210, 834)),
    ],
)
def test_knows_how_the_device_is_held(held, turn, size):
    assert (held.turn, (held.width, held.height)) == (turn, size)


@pytest.mark.parametrize("current", ["rot0", "rot90", "rot180", "rot270"])
def test_system_screens_and_touches_agree_in_every_orientation(current):
    held = ipad(current)
    icon = Element("button", "Settings", "", "", (716, 523))
    (turned,) = held.align(Screen("", (icon,))).elements

    assert held.touch(*turned.point) == pytest.approx((716 / 834, 523 / 1210))


def test_a_sideways_home_screen_matches_the_screenshot():
    icon = Element("button", "Settings", "", "", (716, 523))

    assert ipad("rot0").align(Screen("", (icon,))).elements[0].point == (523, 118)


def test_apps_already_match_the_screenshot():
    screen = Screen("Settings", (Element("button", "Wi-Fi", "", "", (174, 372)),))

    assert ipad("rot0").align(screen) == screen


def test_touches_outside_the_screen_are_refused():
    with pytest.raises(PhoneError, match="outside"):
        ipad("rot0").touch(300, 900)


@pytest.mark.parametrize(
    ("current", "top", "bottom"),
    [
        ("rot90", DIGITIZER_EDGE_TOP, DIGITIZER_EDGE_BOTTOM),
        ("rot180", DIGITIZER_EDGE_LEFT, DIGITIZER_EDGE_RIGHT),
        ("rot270", DIGITIZER_EDGE_BOTTOM, DIGITIZER_EDGE_TOP),
        ("rot0", DIGITIZER_EDGE_RIGHT, DIGITIZER_EDGE_LEFT),
    ],
)
def test_system_edges_turn_with_the_device(current, top, bottom):
    held = ipad(current)

    assert [held.system_edge(y) for y in (1, held.height / 2, held.height - 1)] == [top, DIGITIZER_EDGE_NONE, bottom]
