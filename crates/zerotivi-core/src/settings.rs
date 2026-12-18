//! `~/.config/zerotivi/settings.ini`: `key=value` lines. Unknown keys are kept when the file is written back.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// The built-in screen.
    Internal,
    /// The external SPI screen of the display kit, through `zerotivi-ext`.
    External,
    Hdmi,
}

impl Output {
    fn name(self) -> &'static str {
        match self {
            Output::Internal => "internal",
            Output::External => "external",
            Output::Hdmi => "hdmi",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "internal" => Output::Internal,
            "external" => Output::External,
            "hdmi" => Output::Hdmi,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// 0 to 100.
    pub volume: u8,
    /// Try the V4L2 hardware decoder (it can wait forever on some streams, so it is off).
    pub v4l2: bool,
    /// Letters that move up, down, left, right (a keyboard without arrow keys).
    pub arrows: [char; 4],
    pub output: Output,
    /// The user saw the picture on the external screen (it cannot be detected: the panel has no MISO line).
    pub ext_confirmed: bool,
    /// iptv-org country code.
    pub country: Option<String>,
    /// Interface language code (`fr`, `en`, `ja`, `zh`) chosen with `L`; none means follow the system.
    pub lang: Option<String>,
    extra: Vec<(String, String)>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: 70,
            v4l2: false,
            arrows: ['f', 'x', 'z', 'c'],
            output: Output::Internal,
            ext_confirmed: false,
            country: None,
            lang: None,
            extra: vec![],
        }
    }
}

fn flag(v: &str) -> Option<bool> {
    match v {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Four different letters or digits.
/// One of the four interface languages.
fn lang(v: &str) -> Option<String> {
    let v = v.trim().to_ascii_lowercase();
    ["fr", "en", "ja", "zh"].contains(&v.as_str()).then_some(v)
}

fn arrows(v: &str) -> Option<[char; 4]> {
    let c: Vec<char> = v.chars().collect();
    let a: [char; 4] = c.try_into().ok()?;
    let ok = a.iter().all(|c| c.is_ascii_alphanumeric()) && (0..4).all(|i| (i + 1..4).all(|j| a[i] != a[j]));
    ok.then_some(a)
}

fn country(v: &str) -> Option<String> {
    let v = v.trim().to_ascii_lowercase();
    (v.len() == 2 && v.bytes().all(|b| b.is_ascii_lowercase())).then_some(v)
}

impl Settings {
    /// Lenient: a bad value or a bad line keeps the default.
    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.lines() {
            let line = line.trim();
            let Some((k, v)) = line.split_once('=').filter(|_| !line.starts_with('#')) else { continue };
            let (k, v) = (k.trim(), v.trim());
            match k {
                "volume" => {
                    if let Ok(n) = v.parse::<u32>() {
                        s.volume = n.min(100) as u8;
                    }
                }
                "v4l2" => s.v4l2 = flag(v).unwrap_or(s.v4l2),
                "arrows" => s.arrows = arrows(v).unwrap_or(s.arrows),
                "output" => s.output = Output::parse(v).unwrap_or(s.output),
                "ext_confirmed" => s.ext_confirmed = flag(v).unwrap_or(s.ext_confirmed),
                "country" => s.country = country(v).or(s.country),
                "lang" => s.lang = lang(v).or(s.lang),
                _ => s.extra.push((k.to_string(), v.to_string())),
            }
        }
        s
    }

    pub fn to_text(&self) -> String {
        let mut out = format!(
            "volume={}\nv4l2={}\narrows={}\noutput={}\next_confirmed={}\n",
            self.volume,
            u8::from(self.v4l2),
            self.arrows.iter().collect::<String>(),
            self.output.name(),
            u8::from(self.ext_confirmed)
        );
        if let Some(c) = &self.country {
            out.push_str(&format!("country={c}\n"));
        }
        if let Some(l) = &self.lang {
            out.push_str(&format!("lang={l}\n"));
        }
        for (k, v) in &self.extra {
            out.push_str(&format!("{k}={v}\n"));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_is_read_written_and_checked() {
        assert_eq!(Settings::parse("lang=ja\n").lang.as_deref(), Some("ja"));
        assert_eq!(Settings::parse("lang= ZH \n").lang.as_deref(), Some("zh"));
        assert_eq!(Settings::parse("lang=de\n").lang, None, "only the four languages");
        let s = Settings { lang: Some("en".into()), ..Settings::default() };
        assert!(s.to_text().contains("lang=en\n"));
        assert_eq!(Settings::parse(&s.to_text()), s);
        assert!(!Settings::default().to_text().contains("lang="));
    }

    #[test]
    fn an_empty_file_gives_the_defaults() {
        let s = Settings::parse("");
        assert_eq!((s.volume, s.v4l2, s.output, s.ext_confirmed), (70, false, Output::Internal, false));
        assert_eq!(s.arrows, ['f', 'x', 'z', 'c']);
    }

    #[test]
    fn values_are_read() {
        let s = Settings::parse("volume=35\nv4l2=1\narrows=wsad\noutput=external\next_confirmed=1\ncountry=FR\n");
        assert_eq!((s.volume, s.v4l2, s.output, s.ext_confirmed), (35, true, Output::External, true));
        assert_eq!(s.arrows, ['w', 's', 'a', 'd']);
        assert_eq!(s.country.as_deref(), Some("fr"));
    }

    #[test]
    fn bad_values_keep_the_defaults() {
        let s = Settings::parse("volume=loud\nv4l2=maybe\narrows=aab\noutput=tv\ncountry=france\n# volume=5\nnonsense\n");
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn the_volume_is_capped() {
        assert_eq!(Settings::parse("volume=900").volume, 100);
    }

    #[test]
    fn writing_then_reading_changes_nothing_and_unknown_keys_survive() {
        let mut s = Settings::parse("volume=12\noutput=hdmi\nfuture_key=abc\n");
        s.country = Some("be".into());
        let back = Settings::parse(&s.to_text());
        assert_eq!(back, s);
        assert!(s.to_text().contains("future_key=abc"));
    }
}
