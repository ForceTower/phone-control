use std::fmt;

use crate::error::{Error, Result};

pub const KEY: &str = "key";
pub const ASLEEP: &str = "The device is asleep, with its screen off. Wake it with press_button lock.";

#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub kind: &'static str,
    pub label: String,
    pub identifier: String,
    pub value: String,
    pub point: (f64, f64),
    pub enabled: bool,
    pub selected: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Screen {
    pub app: String,
    pub elements: Vec<Element>,
    pub complete: bool,
    pub pid: Option<u32>,
    pub is_locked: bool,
    // Set instead of the rest when an action worked but the read after it did not.
    pub unread: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    pub fn stroke_fractions(self) -> ((f64, f64), (f64, f64)) {
        match self {
            Self::Down => ((0.5, 0.7), (0.5, 0.3)),
            Self::Up => ((0.5, 0.3), (0.5, 0.7)),
            Self::Right => ((0.8, 0.5), (0.2, 0.5)),
            Self::Left => ((0.2, 0.5), (0.8, 0.5)),
        }
    }
}

impl fmt::Display for Element {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "[{}] \"{}\"", self.kind, self.label)?;
        if !self.value.is_empty() {
            write!(formatter, " value=\"{}\"", self.value)?;
        }
        if !self.identifier.is_empty() {
            write!(formatter, " id={}", self.identifier)?;
        }
        if self.selected {
            formatter.write_str(" selected")?;
        }
        if !self.enabled {
            formatter.write_str(" disabled")?;
        }
        write!(formatter, " at ({:.0}, {:.0})", self.point.0, self.point.1)
    }
}

impl fmt::Display for Screen {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(problem) = &self.unread {
            return write!(formatter, "The action was done, so do not repeat it. {problem}");
        }
        if self.app.is_empty() {
            formatter.write_str("App: none, this is a system screen such as the Home Screen")?;
        } else {
            write!(formatter, "App: {}", self.app)?;
        }
        if self.is_locked {
            formatter.write_str("\nThe device is locked. Ask the user to unlock it.")?;
        }
        if !self.complete {
            formatter.write_str("\nThe screen was still changing, so parts may be missing or out of date.")?;
        }
        if self.elements.is_empty() {
            formatter.write_str("\nNo accessible elements. Take a screenshot to see what is on screen.")?;
        }
        for element in self.elements.iter().filter(|element| element.kind != KEY) {
            write!(formatter, "\n{element}")?;
        }
        if self.elements.iter().any(|element| element.kind == KEY) {
            formatter.write_str("\nThe keyboard is open. Use type_text, or tap a key by its label.")?;
        }
        Ok(())
    }
}

impl Screen {
    pub fn unread(error: &Error) -> Self {
        Self { unread: Some(error.to_string()), ..Self::default() }
    }

    pub fn find(&self, target: &str) -> Vec<&Element> {
        let wanted = target.to_lowercase();
        let label = |element: &Element| element.label.to_lowercase();
        let rules: [&dyn Fn(&Element) -> bool; 4] = [
            &|element| element.identifier.to_lowercase() == wanted,
            &|element| label(element) == wanted,
            &|element| label(element).split(", ").next() == Some(&wanted),
            &|element| label(element).contains(&wanted) || element.value.to_lowercase().contains(&wanted),
        ];
        for matches in rules {
            let found: Vec<_> = self.elements.iter().filter(|e| e.kind != KEY && matches(e)).collect();
            if !found.is_empty() {
                return found;
            }
        }
        self.elements
            .iter()
            .filter(|e| e.kind == KEY && (e.identifier.to_lowercase() == wanted || label(e) == wanted))
            .collect()
    }

    pub fn pick(&self, target: &str) -> Result<&Element> {
        match self.find(target)[..] {
            [] => Err(Error::Phone(format!("Nothing on screen matches \"{target}\".\n{self}"))),
            [element] if !element.enabled => Err(Error::Phone(format!("That element is disabled: {element}"))),
            [element] => Ok(element),
            ref several => {
                let options: Vec<_> = several.iter().map(ToString::to_string).collect();
                Err(Error::Phone(format!(
                    "\"{target}\" matches several elements. Use an id or tap_point:\n{}",
                    options.join("\n")
                )))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(kind: &'static str, label: &str, identifier: &str) -> Element {
        Element {
            kind,
            label: label.into(),
            identifier: identifier.into(),
            value: String::new(),
            point: (1.0, 2.0),
            enabled: true,
            selected: false,
        }
    }

    fn screen(elements: Vec<Element>) -> Screen {
        Screen { app: "Settings".into(), elements, complete: true, ..Screen::default() }
    }

    #[test]
    fn tells_a_failed_read_from_a_failed_action() {
        let failure = || Error::Unreadable("It was busy.".into());
        let after = Screen::unread(&failure()).to_string();
        assert!(after.starts_with("The action was done") && after.contains("It was busy."));
        assert!(failure().before_action().to_string().starts_with("Nothing was done yet."));
    }

    #[test]
    fn says_when_the_device_is_locked() {
        let mut screen = screen(Vec::new());
        assert!(!screen.to_string().contains("locked"));
        screen.is_locked = true;
        assert!(screen.to_string().contains("locked"));
    }

    #[test]
    fn finds_by_id_label_title_or_part() {
        let screen = screen(vec![
            element("button", "Wi-Fi, HomeNetwork", "settings.wifi"),
            element("switch", "Airplane Mode", "settings.airplane"),
        ]);
        for target in ["settings.wifi", "Wi-Fi, HomeNetwork", "wi-fi", "homenet"] {
            assert_eq!(screen.pick(target).unwrap().identifier, "settings.wifi", "{target}");
        }
    }

    #[test]
    fn an_exact_label_beats_a_partial_one() {
        let screen = screen(vec![element("button", "General Settings", ""), element("button", "General", "")]);
        assert_eq!(screen.pick("General").unwrap().label, "General");
    }

    #[test]
    fn keyboard_keys_are_summarised_and_only_match_exactly() {
        let keyboard = screen(vec![element("button", "Wi-Fi", ""), element(KEY, "W", ""), element(KEY, "space", "")]);
        let text = keyboard.to_string();
        assert!(!text.contains("\"W\"") && text.contains("keyboard is open"));
        assert_eq!(keyboard.find("w")[0].kind, "button");
        assert!(keyboard.find("spa").is_empty());
        assert_eq!(screen(vec![element(KEY, "W", "")]).find("w").len(), 1);
    }

    #[test]
    fn explains_why_nothing_can_be_picked() {
        let mut disabled = element("button", "Send", "");
        disabled.enabled = false;
        let screen = screen(vec![disabled, element("text", "Twice", ""), element("text", "Twice", "")]);
        assert!(screen.pick("Send").unwrap_err().to_string().contains("disabled"));
        assert!(screen.pick("Twice").unwrap_err().to_string().contains("several"));
        assert!(screen.pick("Missing").unwrap_err().to_string().contains("Nothing on screen"));
    }
}
