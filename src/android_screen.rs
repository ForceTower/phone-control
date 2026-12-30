use roxmltree::{Document, Node};

use crate::screen::{Element, Screen};

const KINDS: [(&str, &str); 9] = [
    ("Switch", "switch"),
    ("ToggleButton", "switch"),
    ("CheckBox", "checkbox"),
    ("RadioButton", "radio button"),
    ("EditText", "text field"),
    ("AutoCompleteTextView", "text field"),
    ("SeekBar", "slider"),
    ("ImageButton", "button"),
    ("Button", "button"),
];

pub fn parse_dump(output: &str, scale: f64) -> Option<Screen> {
    const END: &str = "</hierarchy>";
    let xml = output.get(output.find("<hierarchy")?..output.rfind(END)? + END.len())?;
    let document = Document::parse(xml).ok()?;

    let nodes: Vec<_> = document.descendants().filter(|node| bounds(node).is_some()).collect();
    let controls: Vec<_> = nodes.iter().copied().filter(is_control).collect();
    let elements = nodes
        .iter()
        .filter(|node| is_control(node) || (!own_label(node).is_empty() && !is_inside_control(node)))
        .filter_map(|node| {
            let center = center(node)?;
            (!is_covered(node, center, &controls)).then(|| element(node, (center.0 / scale, center.1 / scale)))
        })
        .collect();
    let app = nodes.first().map(|node| attribute(node, "package").to_owned()).unwrap_or_default();
    Some(Screen { app, elements, complete: true, ..Screen::default() })
}

fn element(node: &Node, point: (f64, f64)) -> Element {
    let kind = kind(node);
    let mut label = own_label(node);
    let mut value = String::new();
    if kind == "text field" {
        let (text, hint) = (attribute(node, "text"), attribute(node, "hint"));
        label = [attribute(node, "content-desc"), hint].into_iter().find(|text| !text.is_empty()).unwrap_or("").into();
        // An empty field reports its hint as its text.
        if !text.is_empty() && text != hint {
            value = if is(node, "password") { "(hidden)".into() } else { text.into() };
        }
    } else {
        if is_control(node) {
            label = labels(node).join(", ");
        }
        if is(node, "checkable") {
            value = if is(node, "checked") { "on" } else { "off" }.into();
        }
    }
    Element {
        kind,
        label,
        identifier: attribute(node, "resource-id").into(),
        value,
        point,
        enabled: is(node, "enabled"),
        selected: is(node, "selected"),
    }
}

fn attribute<'a>(node: &Node<'a, '_>, name: &str) -> &'a str {
    node.attribute(name).unwrap_or_default()
}

fn is(node: &Node, flag: &str) -> bool {
    node.attribute(flag) == Some("true")
}

fn bounds(node: &Node) -> Option<[f64; 4]> {
    let numbers: Vec<f64> =
        node.attribute("bounds")?.split(['[', ']', ',']).filter_map(|number| number.parse().ok()).collect();
    let [left, top, right, bottom] = numbers[..] else { return None };
    (right > left && bottom > top).then_some([left, top, right, bottom])
}

fn center(node: &Node) -> Option<(f64, f64)> {
    bounds(node).map(|[left, top, right, bottom]| ((left + right) / 2.0, (top + bottom) / 2.0))
}

fn is_tappable(node: &Node) -> bool {
    ["clickable", "long-clickable", "checkable"].into_iter().any(|flag| is(node, flag))
}

fn is_control(node: &Node) -> bool {
    // A selected tab is often focusable but no longer clickable.
    is_tappable(node) || (is(node, "focusable") && !is(node, "scrollable") && !labels(node).is_empty())
}

fn own_label(node: &Node) -> String {
    let text = [attribute(node, "content-desc"), attribute(node, "text")].into_iter().find(|text| !text.is_empty());
    text.unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ")
}

fn labels(node: &Node) -> Vec<String> {
    let label = own_label(node);
    if !label.is_empty() {
        return vec![label];
    }
    let passive = |child: &Node| child.is_element() && !is_tappable(child) && !is(child, "focusable");
    node.children().filter(passive).flat_map(|child| labels(&child)).collect()
}

fn is_inside_control(node: &Node) -> bool {
    node.ancestors().skip(1).any(|ancestor| ancestor.is_element() && is_control(&ancestor))
}

fn is_covered(node: &Node, (x, y): (f64, f64), controls: &[Node]) -> bool {
    controls.iter().any(|other| {
        // Later nodes are drawn on top, and a node's own descendants do not cover it.
        other > node
            && !other.ancestors().any(|ancestor| ancestor == *node)
            && bounds(other)
                .is_some_and(|[left, top, right, bottom]| (left..right).contains(&x) && (top..bottom).contains(&y))
    })
}

fn kind(node: &Node) -> &'static str {
    let class = attribute(node, "class").rsplit('.').next().unwrap_or_default();
    match KINDS.iter().find(|(suffix, _)| class.ends_with(suffix)) {
        Some((_, kind)) => kind,
        None if is(node, "checkable") => "switch",
        None if is_control(node) => "button",
        None if class.ends_with("ImageView") => "image",
        None => "text",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIELD: &str = "class='android.widget.EditText' clickable='true'";

    fn node(bounds: &str, attributes: &str, children: &str) -> String {
        let enabled = if attributes.contains("enabled=") { "" } else { "enabled='true'" };
        format!("<node package='com.example' bounds='{bounds}' {enabled} {attributes}>{children}</node>")
    }

    fn read(nodes: &[String]) -> Vec<Element> {
        read_scaled(nodes, 1.0).elements
    }

    fn read_scaled(nodes: &[String], scale: f64) -> Screen {
        let nodes = nodes.concat();
        let dump =
            format!("<?xml version='1.0'?><hierarchy rotation='0'>{nodes}</hierarchy>UI hierchary dumped to: /dev/tty");
        parse_dump(&dump, scale).unwrap()
    }

    fn summary(elements: &[Element]) -> Vec<(&str, &str, &str)> {
        elements.iter().map(|e| (e.kind, e.label.as_str(), e.value.as_str())).collect()
    }

    #[test]
    fn a_control_takes_the_text_inside_it() {
        let texts = node("[0,0][50,20]", "text='Wi-Fi'", "") + &node("[0,20][50,40]", "text='On'", "");
        let screen = read_scaled(&[node("[0,0][100,40]", "clickable='true'", &texts)], 1.0);
        assert_eq!(screen.app, "com.example");
        assert_eq!(summary(&screen.elements), [("button", "Wi-Fi, On", "")]);
    }

    #[test]
    fn a_control_inside_a_control_stays_separate() {
        let toggle = "content-desc='Enable' class='android.widget.Switch' checkable='true' checked='true'";
        let inside = node("[0,0][40,40]", "text='Wi-Fi'", "") + &node("[80,0][100,40]", toggle, "");
        let row = node("[0,0][100,40]", "clickable='true'", &inside);
        assert_eq!(summary(&read(&[row])), [("button", "Wi-Fi", ""), ("switch", "Enable", "on")]);
    }

    #[test]
    fn positions_are_scaled_to_points() {
        let screen = read_scaled(&[node("[300,600][600,900]", "text='Hi'", "")], 3.0);
        assert_eq!(screen.elements[0].point, (150.0, 250.0));
    }

    #[test]
    fn a_selected_tab_is_a_control_even_when_not_clickable() {
        let text = node("[0,0][50,20]", "text='Home'", "");
        let elements = read(&[node("[0,0][50,50]", "focusable='true' selected='true'", &text)]);
        assert_eq!(summary(&elements), [("button", "Home", "")]);
        assert!(elements[0].selected);
    }

    #[test]
    fn a_scrolling_container_does_not_swallow_its_content() {
        let text = node("[0,0][100,20]", "text='Title'", "");
        let page = node("[0,0][100,100]", "focusable='true' scrollable='true'", &text);
        assert_eq!(summary(&read(&[page])), [("text", "Title", "")]);
    }

    #[test]
    fn text_fields_use_the_hint_and_hide_passwords() {
        let fields = [
            node("[0,0][100,40]", &format!("text='Ana' hint='Name' {FIELD}"), ""),
            node("[0,50][100,90]", &format!("text='abc' hint='Password' password='true' {FIELD}"), ""),
            node("[0,100][100,140]", &format!("text='City' hint='City' {FIELD}"), ""),
            node("[0,150][100,190]", "text='abc' class='android.widget.AutoCompleteTextView' clickable='true'", ""),
        ];
        assert_eq!(
            summary(&read(&fields)),
            [
                ("text field", "Name", "Ana"),
                ("text field", "Password", "(hidden)"),
                ("text field", "City", ""),
                ("text field", "", "abc"),
            ]
        );
    }

    #[test]
    fn elements_under_a_later_control_are_skipped() {
        let row = node("[0,0][100,100]", "text='Behind' clickable='true'", "");
        let sheet = node("[0,40][100,100]", "text='In front' clickable='true'", "");
        assert_eq!(summary(&read(&[row, sheet])), [("button", "In front", "")]);
    }

    #[test]
    fn hidden_nodes_are_skipped_and_disabled_ones_marked() {
        let hidden = node("[10,10][10,50]", "text='Hidden'", "");
        let elements = read(&[hidden, node("[0,0][10,10]", "text='Send' clickable='true' enabled='false'", "")]);
        assert_eq!(elements.len(), 1);
        assert!(!elements[0].enabled);
    }

    #[test]
    fn an_error_is_not_a_screen() {
        assert!(parse_dump("ERROR: could not get idle state.", 1.0).is_none());
    }
}
