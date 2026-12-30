use idevice::core_device::DigitizerEdge;
use plist::Dictionary;

use crate::{
    error::{Error, Result},
    screen::Screen,
};

const EDGE_DEPTH: f64 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panel {
    pub width: f64,
    pub height: f64,
    pub scale: f64,
    turn: u16,
}

impl Panel {
    pub fn from_display(display: &Dictionary) -> Option<Self> {
        let degrees = |key: &str| display.get(key)?.as_string()?.strip_prefix("rot")?.parse::<u16>().ok();
        // An iPad's panel is mounted sideways, and its native orientation says by how much.
        let turn = (degrees("currentOrientation")? + degrees("nativeOrientation")?) % 360;
        let mode = display.get("currentMode")?.as_dictionary()?;
        let scale = number(mode.get("preferredUIScale")?)?;
        let [first, second] = mode.get("size")?.as_array()?.as_slice() else { return None };
        let (first, second) = (number(first)? / scale, number(second)? / scale);
        let (short, long) = (first.min(second), first.max(second));
        let (width, height) = if turn % 180 == 90 { (long, short) } else { (short, long) };
        Some(Self { width, height, scale, turn })
    }

    pub fn touch(&self, (x, y): (f64, f64)) -> Result<(f64, f64)> {
        if !(0.0..=self.width).contains(&x) || !(0.0..=self.height).contains(&y) {
            return Err(Error::Phone(format!(
                "({x:.0}, {y:.0}) is outside the {:.0}x{:.0} screen.",
                self.width, self.height
            )));
        }
        let (across, down) = (x / self.width, y / self.height);
        Ok(match self.turn {
            90 => (down, 1.0 - across),
            180 => (1.0 - across, 1.0 - down),
            270 => (1.0 - down, across),
            _ => (across, down),
        })
    }

    // iOS ignores system swipes, such as going Home, unless the touch is marked as starting at an edge.
    pub fn system_edge(&self, y: f64) -> DigitizerEdge {
        let turn = match y {
            y if y <= EDGE_DEPTH => self.turn,
            y if y >= self.height - EDGE_DEPTH => (self.turn + 180) % 360,
            _ => return DigitizerEdge::None,
        };
        match turn {
            90 => DigitizerEdge::Left,
            180 => DigitizerEdge::Bottom,
            270 => DigitizerEdge::Right,
            _ => DigitizerEdge::Top,
        }
    }

    // The system's own screens report upright positions however the device is held.
    pub fn align(&self, mut screen: Screen) -> Screen {
        if screen.app.is_empty() {
            for element in &mut screen.elements {
                let (x, y) = element.point;
                element.point = match self.turn {
                    90 => (self.width - y, x),
                    180 => (self.width - x, self.height - y),
                    270 => (y, self.height - x),
                    _ => (x, y),
                };
            }
        }
        screen
    }
}

fn number(value: &plist::Value) -> Option<f64> {
    value.as_real().or_else(|| value.as_signed_integer().map(|number| number as f64))
}

#[cfg(test)]
mod tests {
    use plist::Value;

    use super::*;
    use crate::screen::Element;

    fn panel(current: &str, native: &str, size: [f64; 2], scale: i64) -> Panel {
        let mode: Dictionary = [
            ("size".to_owned(), Value::Array(size.map(Value::Real).to_vec())),
            ("preferredUIScale".to_owned(), scale.into()),
        ]
        .into_iter()
        .collect();
        let display: Dictionary = [
            ("currentOrientation".to_owned(), current.into()),
            ("nativeOrientation".to_owned(), native.into()),
            ("currentMode".to_owned(), Value::Dictionary(mode)),
        ]
        .into_iter()
        .collect();
        Panel::from_display(&display).unwrap()
    }

    fn iphone(current: &str) -> Panel {
        panel(current, "rot0", [1290.0, 2796.0], 3)
    }

    fn ipad(current: &str) -> Panel {
        panel(current, "rot270", [2420.0, 1668.0], 2)
    }

    fn screen(app: &str) -> Screen {
        let icon = Element {
            kind: "button",
            label: "Settings".into(),
            identifier: String::new(),
            value: String::new(),
            point: (716.0, 523.0),
            enabled: true,
            selected: false,
        };
        Screen { app: app.into(), elements: vec![icon], complete: true, ..Screen::default() }
    }

    #[test]
    fn knows_how_the_device_is_held() {
        for (panel, turn, width, height) in [
            (iphone("rot0"), 0, 430.0, 932.0),
            (iphone("rot90"), 90, 932.0, 430.0),
            (iphone("rot270"), 270, 932.0, 430.0),
            (ipad("rot90"), 0, 834.0, 1210.0),
            (ipad("rot180"), 90, 1210.0, 834.0),
            (ipad("rot270"), 180, 834.0, 1210.0),
            (ipad("rot0"), 270, 1210.0, 834.0),
        ] {
            assert_eq!((panel.turn, panel.width, panel.height), (turn, width, height));
        }
    }

    #[test]
    fn system_screens_and_touches_agree_in_every_orientation() {
        for current in ["rot0", "rot90", "rot180", "rot270"] {
            let panel = ipad(current);
            let (x, y) = panel.touch(panel.align(screen("")).elements[0].point).unwrap();
            assert!((x - 716.0 / 834.0).abs() < 1e-9 && (y - 523.0 / 1210.0).abs() < 1e-9, "{current}");
        }
    }

    #[test]
    fn a_sideways_home_screen_matches_the_screenshot() {
        assert_eq!(ipad("rot0").align(screen("")).elements[0].point, (523.0, 118.0));
        assert_eq!(ipad("rot0").align(screen("Settings")), screen("Settings"));
    }

    #[test]
    fn touches_outside_the_screen_are_refused() {
        assert!(ipad("rot0").touch((300.0, 900.0)).unwrap_err().to_string().contains("outside"));
    }

    #[test]
    fn system_edges_turn_with_the_device() {
        for (current, top, bottom) in [
            ("rot90", DigitizerEdge::Top, DigitizerEdge::Bottom),
            ("rot180", DigitizerEdge::Left, DigitizerEdge::Right),
            ("rot270", DigitizerEdge::Bottom, DigitizerEdge::Top),
            ("rot0", DigitizerEdge::Right, DigitizerEdge::Left),
        ] {
            let panel = ipad(current);
            let edges = [1.0, panel.height / 2.0, panel.height - 1.0].map(|y| panel.system_edge(y).raw());
            assert_eq!(edges, [top.raw(), DigitizerEdge::None.raw(), bottom.raw()], "{current}");
        }
    }
}
