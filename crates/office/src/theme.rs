//! The fonts a theme names (`a:fontScheme`), which documents and presentations refer to as the
//! major and minor font.

use crate::xml::Node;

#[derive(Default)]
pub(crate) struct ThemeFonts {
    /// The Latin, East Asian and complex-script faces; "" when the theme names none.
    major: [String; 3],
    minor: [String; 3],
}

impl ThemeFonts {
    pub fn read(theme: &Node) -> ThemeFonts {
        let faces = |which: &str| {
            ["a:latin", "a:ea", "a:cs"].map(|script| {
                theme
                    .path(&["a:themeElements", "a:fontScheme", which, script])
                    .and_then(|n| n.attr("typeface"))
                    .unwrap_or("")
                    .to_owned()
            })
        };
        ThemeFonts {
            major: faces("a:majorFont"),
            minor: faces("a:minorFont"),
        }
    }

    fn face(&self, major: bool, script: usize) -> Option<&str> {
        let faces = if major { &self.major } else { &self.minor };
        Some(faces[script].as_str()).filter(|f| !f.is_empty())
    }

    /// The face of a WordprocessingML theme name such as `minorHAnsi`.
    pub fn word(&self, name: &str) -> Option<&str> {
        let (major, rest) = match name.strip_prefix("major") {
            Some(rest) => (true, rest),
            None => (false, name.strip_prefix("minor")?),
        };
        let script = match rest {
            "Ascii" | "HAnsi" => 0,
            "EastAsia" => 1,
            "Bidi" => 2,
            _ => return None,
        };
        self.face(major, script)
    }

    /// The face of a DrawingML reference such as `+mn-lt`.
    pub fn drawing(&self, name: &str) -> Option<&str> {
        let major = name.starts_with("+mj-");
        let script = match name.get(4..)? {
            "lt" => 0,
            "ea" => 1,
            "cs" => 2,
            _ => return None,
        };
        self.face(major, script)
    }
}
