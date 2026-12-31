use std::{collections::HashMap, io::Cursor};

use plist::{Dictionary, Value};

use crate::screen::{Element, KEY, Screen};

const APPLICATION_RESPONSE: i64 = 4;
const ATTRIBUTES_RESPONSE: i64 = 5;

const LABEL: i64 = 33;
const IDENTIFIER: i64 = 25;
const VALUE: i64 = 53;
const FRAME: i64 = 21;
const TAP_POINT: i64 = 112;
const TRAITS: i64 = 77;
const TOKEN: i64 = 60;

const SELECTED: u64 = 1 << 3;
const NOT_ENABLED: u64 = 1 << 8;
const KINDS: [(u64, &str); 8] = [
    (1 << 5, KEY),
    (1 << 53, "switch"),
    (1 << 10, "search field"),
    (1 << 16, "header"),
    (1 << 1, "link"),
    (1 << 0, "button"),
    (1 << 2, "image"),
    (1 << 6, "text"),
];

type Attributes<'a> = HashMap<i64, &'a Value>;

pub fn parse_push(message: &[u8]) -> Option<Screen> {
    // The screen is an archive stored as data inside another archive.
    let envelope = Archive::read(message)?;
    parse_screen(envelope.data(envelope.root()?)?)
}

fn parse_screen(payload: &[u8]) -> Option<Screen> {
    let archive = Archive::read(payload)?;
    let response = archive.root()?.as_dictionary()?;
    let result = archive.entries(response.get("resultData")?)?;
    let dump = result.iter().find(|(key, _)| key.as_string() == Some("treeDump"))?.1;

    let mut pid = None;
    let mut nodes = Vec::new();
    for node in archive.items(dump) {
        let Some(node) = node.as_dictionary() else { continue };
        let Some(data) = node.get("resultData") else { continue };
        match node.get("associatedRequestType").and_then(|kind| archive.integer(kind)) {
            Some(ATTRIBUTES_RESPONSE) => nodes.push(archive.attributes(data)),
            Some(APPLICATION_RESPONSE) if pid.is_none() => {
                let application = archive.resolve(data).as_dictionary();
                pid = application.and_then(|app| archive.integer(app.get("pid")?)).map(|pid| pid as u32);
            }
            _ => {}
        }
    }

    let complete = nodes.iter().any(|node| node.contains_key(&TAP_POINT));
    let mut nodes = nodes.into_iter();
    let app = nodes.next().map(|app| archive.text(&app, LABEL)).unwrap_or_default().trim().to_owned();
    let elements = nodes
        // Widgets on the Home Screen give positions relative to themselves, so taps on them would miss.
        .filter(|node| !app.is_empty() || archive.owner(node).is_none_or(|owner| Some(owner) == pid))
        .filter_map(|node| archive.element(&node))
        .collect();
    Some(Screen { app, elements, complete, pid, ..Screen::default() })
}

struct Archive {
    objects: Vec<Value>,
    root: usize,
}

impl Archive {
    fn read(bytes: &[u8]) -> Option<Self> {
        let mut archive = Value::from_reader(Cursor::new(bytes)).ok()?.into_dictionary()?;
        let root = archive.get("$top")?.as_dictionary()?.get("root")?.as_uid()?.get() as usize;
        let objects = archive.remove("$objects")?.into_array()?;
        Some(Self { objects, root })
    }

    fn root(&self) -> Option<&Value> {
        self.objects.get(self.root)
    }

    fn resolve<'a>(&'a self, value: &'a Value) -> &'a Value {
        value.as_uid().and_then(|uid| self.objects.get(uid.get() as usize)).unwrap_or(value)
    }

    fn items<'a>(&'a self, value: &'a Value) -> impl Iterator<Item = &'a Value> {
        let items = self.resolve(value).as_dictionary().and_then(|array| array.get("NS.objects")?.as_array());
        items.into_iter().flatten().map(|item| self.resolve(item))
    }

    fn entries<'a>(&'a self, value: &'a Value) -> Option<Vec<(&'a Value, &'a Value)>> {
        let dictionary = self.resolve(value).as_dictionary()?;
        let keys = dictionary.get("NS.keys")?.as_array()?;
        let values = dictionary.get("NS.objects")?.as_array()?;
        Some(keys.iter().map(|key| self.resolve(key)).zip(values).collect())
    }

    fn attributes<'a>(&'a self, value: &'a Value) -> Attributes<'a> {
        let entries = self.entries(value).unwrap_or_default();
        entries.into_iter().filter_map(|(key, value)| Some((integer(key)?, value))).collect()
    }

    fn integer(&self, value: &Value) -> Option<i64> {
        integer(self.resolve(value))
    }

    fn data<'a>(&'a self, value: &'a Value) -> Option<&'a [u8]> {
        let value = self.resolve(value);
        match value.as_dictionary() {
            Some(object) => self.resolve(object.get("NS.data")?).as_data(),
            None => value.as_data(),
        }
    }

    fn text(&self, node: &Attributes, attribute: i64) -> String {
        let mut value = node.get(&attribute).map(|value| self.resolve(value));
        while let Some(object) = value.and_then(Value::as_dictionary) {
            value = object.get("NSString").or_else(|| object.get("NS.string")).map(|text| self.resolve(text));
        }
        match value {
            Some(Value::String(text)) if text != "$null" => text.clone(),
            Some(Value::Integer(number)) => number.to_string(),
            Some(Value::Real(number)) => number.to_string(),
            Some(Value::Boolean(flag)) => flag.to_string(),
            _ => String::new(),
        }
    }

    fn numbers(&self, node: &Attributes, attribute: i64) -> Vec<f64> {
        let geometry = |value: &Dictionary| -> Option<String> {
            let text = value.get("NS.rectval").or_else(|| value.get("NS.pointval"))?;
            Some(self.resolve(text).as_string()?.to_owned())
        };
        let object = node.get(&attribute).and_then(|value| self.resolve(value).as_dictionary());
        object
            .and_then(geometry)
            .unwrap_or_default()
            .split(['{', '}', ',', ' '])
            .filter_map(|number| number.parse().ok())
            .collect()
    }

    fn owner(&self, node: &Attributes) -> Option<u32> {
        let token = self.entries(node.get(&TOKEN)?)?;
        let (_, data) = token.into_iter().find(|(key, _)| key.as_string() == Some("ElementData"))?;
        Some(u32::from_le_bytes(self.data(data)?.get(..4)?.try_into().ok()?))
    }

    fn element(&self, node: &Attributes) -> Option<Element> {
        let [x, y, width, height] = self.numbers(node, FRAME)[..] else { return None };
        if width <= 0.0 || height <= 0.0 {
            return None;
        }
        let point = match self.numbers(node, TAP_POINT)[..] {
            [x, y] => (x, y),
            _ => (x + width / 2.0, y + height / 2.0),
        };
        // iOS reports (-1, -1) for elements covered by something else.
        if point.0 < 0.0 || point.1 < 0.0 {
            return None;
        }
        let traits = node.get(&TRAITS).and_then(|value| self.integer(value)).unwrap_or(0) as u64;
        Some(Element {
            kind: KINDS.iter().find(|(bit, _)| traits & bit != 0).map_or("element", |(_, kind)| kind),
            label: self.text(node, LABEL),
            identifier: self.text(node, IDENTIFIER),
            value: self.text(node, VALUE),
            point,
            enabled: traits & NOT_ENABLED == 0,
            selected: traits & SELECTED != 0,
        })
    }
}

fn integer(value: &Value) -> Option<i64> {
    value.as_signed_integer().or_else(|| value.as_unsigned_integer().map(|number| number as i64))
}

#[cfg(test)]
mod tests {
    use plist::Uid;

    use super::*;

    const BUTTON: u64 = 1 << 33 | 1;
    const SWITCH: u64 = 1 << 53 | BUTTON;
    const DISABLED: u64 = 1 << 8 | BUTTON;

    #[derive(Clone, Default)]
    struct Node {
        label: Option<&'static str>,
        id: Option<&'static str>,
        value: Option<&'static str>,
        frame: Option<&'static str>,
        point: Option<&'static str>,
        traits: u64,
        owner: Option<u32>,
    }

    struct Archiver(Vec<Value>);

    impl Archiver {
        fn add(&mut self, value: impl Into<Value>) -> Value {
            self.0.push(value.into());
            Value::Uid(Uid::new(self.0.len() as u64 - 1))
        }

        fn object(&mut self, fields: Vec<(&str, Value)>) -> Value {
            let fields: Dictionary = fields.into_iter().map(|(key, value)| (key.to_owned(), value)).collect();
            self.add(Value::Dictionary(fields))
        }

        fn mapping(&mut self, entries: Vec<(Value, Value)>) -> Value {
            let (keys, values): (Vec<_>, Vec<_>) = entries.into_iter().unzip();
            let keys = keys.into_iter().map(|key| self.add(key)).collect::<Vec<_>>();
            self.object(vec![("NS.keys", Value::Array(keys)), ("NS.objects", Value::Array(values))])
        }

        fn write(self, root: Value) -> Vec<u8> {
            let top: Dictionary = [("root".to_owned(), root)].into_iter().collect();
            let archive: Dictionary =
                [("$objects".to_owned(), Value::Array(self.0)), ("$top".to_owned(), Value::Dictionary(top))]
                    .into_iter()
                    .collect();
            let mut bytes = Vec::new();
            Value::Dictionary(archive).to_writer_binary(&mut bytes).unwrap();
            bytes
        }
    }

    fn push(nodes: &[Node]) -> Vec<u8> {
        let mut archive = Archiver(vec!["$null".into()]);
        let application = archive.object(vec![("pid", 1.into())]);
        let mut entries = vec![archive.object(vec![("associatedRequestType", 4.into()), ("resultData", application)])];
        for node in nodes {
            let mut values: Vec<(Value, Value)> = Vec::new();
            if let Some(label) = node.label {
                let string = archive.object(vec![("NS.string", label.into())]);
                values.push((LABEL.into(), archive.object(vec![("NSString", string)])));
            }
            for (attribute, text) in [(IDENTIFIER, node.id), (VALUE, node.value)] {
                if let Some(text) = text {
                    values.push((attribute.into(), archive.add(text)));
                }
            }
            for (attribute, field, text) in [(FRAME, "NS.rectval", node.frame), (TAP_POINT, "NS.pointval", node.point)]
            {
                if let Some(text) = text {
                    let text = archive.add(text);
                    values.push((attribute.into(), archive.object(vec![(field, text)])));
                }
            }
            if let Some(owner) = node.owner {
                let mut token = owner.to_le_bytes().to_vec();
                token.extend([0; 16]);
                let data = archive.object(vec![("NS.data", Value::Data(token))]);
                values.push((TOKEN.into(), archive.mapping(vec![("ElementData".into(), data)])));
            }
            values.push((TRAITS.into(), archive.add(node.traits)));
            let attributes = archive.mapping(values);
            entries.push(archive.object(vec![("associatedRequestType", 5.into()), ("resultData", attributes)]));
        }
        let dump = archive.object(vec![("NS.objects", Value::Array(entries))]);
        let result = archive.mapping(vec![("treeDump".into(), dump)]);
        let root = archive.object(vec![("associatedRequestType", 11.into()), ("resultData", result)]);
        archive.write(root)
    }

    fn read(nodes: &[Node]) -> Screen {
        parse_screen(&push(nodes)).unwrap()
    }

    fn app() -> Node {
        Node {
            label: Some("Settings"),
            frame: Some("{{0, 0}, {430, 932}}"),
            point: Some("{215, 466}"),
            ..Node::default()
        }
    }

    fn wifi() -> Node {
        Node {
            label: Some("Wi-Fi, HomeNetwork"),
            id: Some("settings.wifi"),
            frame: Some("{{20, 353}, {390, 52}}"),
            point: Some("{215, 379}"),
            traits: BUTTON,
            ..Node::default()
        }
    }

    #[test]
    fn reads_the_app_and_its_elements() {
        let screen = read(&[app(), wifi()]);
        assert_eq!((screen.app.as_str(), screen.pid, screen.complete), ("Settings", Some(1), true));
        let [element] = &screen.elements[..] else { panic!("{screen:?}") };
        assert_eq!((element.kind, element.identifier.as_str()), ("button", "settings.wifi"));
        assert_eq!((element.label.as_str(), element.point), ("Wi-Fi, HomeNetwork", (215.0, 379.0)));
    }

    #[test]
    fn unwraps_the_envelope() {
        let mut envelope = Archiver(vec!["$null".into()]);
        let root = envelope.object(vec![("NS.data", Value::Data(push(&[app(), wifi()])))]);
        assert_eq!(parse_push(&envelope.write(root)).unwrap().elements.len(), 1);
    }

    #[test]
    fn a_switch_is_tapped_on_its_control_not_its_row() {
        let airplane = Node { value: Some("0"), point: Some("{360.5, 327}"), traits: SWITCH, ..wifi() };
        let switch = &read(&[app(), airplane]).elements[0];
        assert_eq!((switch.kind, switch.value.as_str(), switch.point), ("switch", "0", (360.5, 327.0)));
    }

    #[test]
    fn the_first_push_has_no_tap_points_and_is_incomplete() {
        let screen = read(&[
            Node { label: Some("App"), ..Node::default() },
            Node { frame: Some("{{10, 20.5}, {30, 4e1}}"), ..Node::default() },
        ]);
        assert!(!screen.complete);
        assert_eq!(screen.elements[0].point, (25.0, 40.5));
    }

    #[test]
    fn hidden_and_covered_elements_are_skipped() {
        let covered = Node { point: Some("{-1, -1}"), ..wifi() };
        let empty = Node { frame: Some("{{0, 0}, {0, 0}}"), ..wifi() };
        let frameless = Node { frame: None, ..wifi() };
        assert!(read(&[app(), covered, empty, frameless]).elements.is_empty());
    }

    #[test]
    fn widget_contents_are_skipped_on_the_home_screen_only() {
        let icon = Node { label: Some("Photos"), owner: Some(1), ..wifi() };
        let widget = Node { label: Some("Play"), owner: Some(2), ..wifi() };
        let home = read(&[Node { label: Some(" "), ..app() }, icon.clone(), widget.clone()]);
        assert_eq!((home.app.as_str(), home.elements.len()), ("", 1));
        assert_eq!(home.elements[0].label, "Photos");
        assert_eq!(read(&[app(), icon, widget]).elements.len(), 2);
    }

    #[test]
    fn disabled_elements_are_marked() {
        assert!(!read(&[app(), Node { traits: DISABLED, ..wifi() }]).elements[0].enabled);
    }

    #[test]
    fn notifications_are_not_screens() {
        let mut archive = Archiver(vec!["$null".into()]);
        let nothing = Value::Uid(Uid::new(0));
        let root = archive.object(vec![("notification", 7.into()), ("resultData", nothing)]);
        assert!(parse_screen(&archive.write(root)).is_none());
    }
}
