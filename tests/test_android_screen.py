from xml.sax.saxutils import quoteattr

from phone_control.android_screen import parse_screen


def node(bounds, *children, text="", desc="", id="", type="android.view.View", hint="", **flags):
    attributes = {
        "text": text,
        "content-desc": desc,
        "resource-id": id,
        "class": type,
        "hint": hint,
        "package": "com.example",
        "enabled": "true",
        "bounds": bounds,
        **{name.replace("_", "-"): value for name, value in flags.items()},
    }
    rendered = " ".join(f"{name}={quoteattr(value)}" for name, value in attributes.items())
    return f"<node {rendered}>{''.join(children)}</node>"


def read(*nodes, scale=1):
    dump = f"<?xml version='1.0'?><hierarchy rotation=\"0\">{''.join(nodes)}</hierarchy>UI hierchary dumped to: /dev/tty"
    return parse_screen(dump, scale)


def test_a_control_takes_the_text_inside_it():
    screen = read(node("[0,0][100,40]", node("[0,0][50,20]", text="Wi-Fi"), node("[0,20][50,40]", text="On"), clickable="true"))

    assert screen.app == "com.example"
    assert [(e.kind, e.label) for e in screen.elements] == [("button", "Wi-Fi, On")]


def test_a_control_inside_a_control_stays_separate():
    toggle = node("[80,0][100,40]", desc="Enable", type="android.widget.Switch", checkable="true", checked="true")
    row = node("[0,0][100,40]", node("[0,0][50,40]", text="Wi-Fi"), toggle, clickable="true")

    assert [(e.kind, e.label, e.value) for e in read(row).elements] == [("button", "Wi-Fi", ""), ("switch", "Enable", "on")]


def test_positions_are_scaled_to_points():
    (element,) = read(node("[300,600][600,900]", text="Hi"), scale=3).elements

    assert element.point == (150, 250)


def test_a_selected_tab_is_a_control_even_when_not_clickable():
    tab = node("[0,0][50,50]", node("[0,0][50,20]", text="Home"), id="tab.home", focusable="true", selected="true")
    (element,) = read(tab).elements

    assert (element.kind, element.label, element.selected) == ("button", "Home", True)


def test_a_scrolling_container_does_not_swallow_its_content():
    page = node("[0,0][100,100]", node("[0,0][100,20]", text="Title"), focusable="true", scrollable="true")

    assert [(e.kind, e.label) for e in read(page).elements] == [("text", "Title")]


def test_text_fields_use_the_hint_and_hide_passwords():
    name = node("[0,0][100,40]", text="Ana", hint="Name", type="android.widget.EditText", clickable="true")
    secret = node("[0,50][100,90]", text="abc", hint="Password", type="android.widget.EditText", clickable="true", password="true")

    assert [(e.label, e.value) for e in read(name, secret).elements] == [("Name", "Ana"), ("Password", "(hidden)")]


def test_an_empty_text_field_has_no_value():
    (field,) = read(node("[0,0][100,40]", text="Name", hint="Name", type="android.widget.EditText", clickable="true")).elements

    assert (field.label, field.value) == ("Name", "")


def test_elements_under_a_later_control_are_skipped():
    row = node("[0,0][100,100]", text="Behind", clickable="true")
    sheet = node("[0,40][100,100]", text="In front", clickable="true")

    assert [e.label for e in read(row, sheet).elements] == ["In front"]


def test_empty_bounds_are_skipped():
    assert read(node("[10,10][10,50]", text="Hidden")).elements == ()


def test_disabled_controls_are_marked():
    (element,) = read(node("[0,0][10,10]", text="Send", clickable="true", enabled="false")).elements

    assert not element.enabled
