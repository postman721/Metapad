// SPDX-License-Identifier: GPL-2.0-only
//! User preferences and the read-only LWM palette contract.
//!
//! Migrate supported 4.x settings only when no valid iced preferences
//! exist. A missing live export falls back to the launcher or Night, while
//! malformed updates preserve the last valid colors during atomic changes.
//!
//! Only iced.json is written by this module. Palette identity in the
//! viewport depends on the span colors, so rebuild Colors on a valid update
//! even when the theme name stays the same.
use crate::files::read_bounded;
use iced::{Color, Theme, theme::Palette};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub theme: String,
    pub wrap: bool,
    pub numbers: bool,
    pub zoom: u16,
    pub limit: usize,
    pub font: String,
    pub recent: Vec<PathBuf>,
}
impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: "desktop".into(),
            wrap: true,
            numbers: true,
            zoom: 16,
            limit: 100,
            font: "Monospace".into(),
            recent: vec![],
        }
    }
}
pub fn home() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}
fn config() -> PathBuf {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".config"))
}
impl Prefs {
    pub fn load() -> Self {
        let dir = config().join("metapad");
        let mut p: Self = if let Some(p) = read_bounded(&dir.join("iced.json"), 65536)
            .ok()
            .and_then(|(v, _)| serde_json::from_slice(&v).ok())
        {
            p
        } else {
            let mut p = Self::default();
            if let Ok((bytes, _)) = read_bounded(&dir.join("metapad.conf"), 65536) {
                for line in String::from_utf8_lossy(&bytes).lines() {
                    if let Some((key, value)) = line.split_once('=') {
                        match key {
                            "theme" => p.theme = value.into(),
                            "word_wrap" => p.wrap = value != "false",
                            "undo_limit" => p.limit = value.parse().unwrap_or(100),
                            "recent_files" => {
                                p.recent = value
                                    .split(", ")
                                    .map(|s| PathBuf::from(s.trim_matches('"')))
                                    .filter(|s| s.is_absolute())
                                    .collect()
                            }
                            "editor_font" => {
                                let mut fields = value.split(',');
                                if let Some(name) = fields.next().filter(|s| !s.is_empty()) {
                                    p.font = name.into();
                                }
                                if let Some(n) = fields.next().and_then(|v| v.parse::<u16>().ok()) {
                                    p.zoom = n.saturating_mul(4) / 3;
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            p
        };
        if !matches!(p.font.as_str(), "Monospace" | "Sans" | "Serif") {
            p.font = "Monospace".into();
        }
        p.zoom = p.zoom.clamp(10, 48);
        p.limit = p.limit.min(1000);
        p.recent.truncate(10);
        p
    }
    pub fn save(&self) -> std::io::Result<()> {
        let dir = config().join("metapad");
        fs::create_dir_all(&dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
        tmp.write_all(&serde_json::to_vec_pretty(self)?)?;
        tmp.persist(dir.join("iced.json"))?;
        Ok(())
    }
    pub fn remember(&mut self, path: &Path) {
        if path.to_str().is_none() {
            return;
        }
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.into());
        self.recent.truncate(10);
    }
}
#[derive(Clone, Debug)]
pub struct Colors {
    pub id: String,
    pub name: String,
    pub bg: Color,
    pub panel: Color,
    pub base: Color,
    pub ink: Color,
    pub muted: Color,
    pub accent: Color,
    pub controls: Color,
    pub selection: Color,
    pub selected_text: Color,
    // Preserve the exact RGB triplet baked into text spans. Comparing
    // this small key avoids converting and comparing twelve floats.
    pub span_ink: [u32; 3],
    // Theme generation computes an extended palette. Build it only for
    // palettes that actually reach the UI and share it across frames.
    theme: std::sync::OnceLock<Theme>,
}
fn rgb(h: u32) -> Color {
    Color::from_rgb8((h >> 16) as u8, (h >> 8) as u8, h as u8)
}
impl Colors {
    fn fixed(id: &str, name: &str, v: [u32; 9]) -> Self {
        let [
            bg,
            panel,
            base,
            ink,
            muted,
            accent,
            controls,
            selection,
            selected_text,
        ] = v.map(rgb);
        Self {
            id: id.into(),
            name: name.into(),
            bg,
            panel,
            base,
            ink,
            muted,
            accent,
            controls,
            selection,
            selected_text,
            span_ink: [v[4], v[5], v[8]],
            theme: Default::default(),
        }
    }
    pub fn theme(&self) -> Theme {
        self.theme
            .get_or_init(|| {
                Theme::custom(
                    self.id.clone(),
                    Palette {
                        background: self.bg,
                        text: self.controls,
                        primary: self.accent,
                        success: rgb(0x43a67e),
                        danger: rgb(0xd94e56),
                    },
                )
            })
            .clone()
    }
}
pub(crate) fn palette_path() -> Option<PathBuf> {
    match env::var_os("LWM_APP_PALETTE_FILE") {
        Some(path) => Some(PathBuf::from(path)).filter(|p| p.is_absolute()),
        None => Some(config().join("lwm-wayland/app-palette.json")),
    }
}
/// Palette files contain data only. Reject duplicate keys before serde_json
/// can overwrite one of their values during conversion to a JSON object.
fn parse(bytes: &[u8], id: &str, legacy: bool) -> Option<Colors> {
    if bytes.len() > 4096 {
        return None;
    }
    struct Unique;
    impl<'de> serde::de::Visitor<'de> for Unique {
        type Value = serde_json::Value;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a flat LWM palette")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut fields = serde_json::Map::new();
            while let Some((key, value)) = map.next_entry::<String, serde_json::Value>()? {
                if fields.insert(key, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate palette field"));
                }
            }
            Ok(serde_json::Value::Object(fields))
        }
    }
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let json = serde::Deserializer::deserialize_map(&mut de, Unique).ok()?;
    de.end().ok()?;
    if json["version"].as_u64() != Some(1) {
        return None;
    }
    let color = |k: &str| -> Option<u32> {
        let v = json[k].as_str()?.strip_prefix('#')?;
        if v.len() != 6 || !v.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(v, 16).ok()
    };
    let name = if legacy {
        "Launcher"
    } else {
        if json["source"] != "lwm-wayland" || json.as_object()?.len() != 19 {
            return None;
        }
        for key in [
            "border",
            "accent_text",
            "button",
            "button_hover",
            "card2",
            "accent2",
            "warning",
            "danger",
        ] {
            color(key)?;
        }
        let s = json["name"].as_str()?;
        if s.is_empty() || s.chars().count() > 128 || s.chars().any(char::is_control) {
            return None;
        }
        s
    };
    Some(Colors::fixed(
        id,
        name,
        [
            color("bg")?,
            color("panel")?,
            color("base")?,
            color("text")?,
            color("muted")?,
            color("accent")?,
            color("text")?,
            color("selected")?,
            if legacy {
                color("accent_text")?
            } else {
                color("selected_text")?
            },
        ],
    ))
}
pub fn live(previous: Option<&Colors>) -> Colors {
    let mut follow = night();
    follow.id = "desktop".into();
    follow.name = "Follow LWM".into();
    let mut picked = None;
    if let Some(path) = palette_path().filter(|p| p.try_exists().unwrap_or(true)) {
        picked = read_bounded(&path, 4096)
            .ok()
            .and_then(|(b, _)| parse(&b, "desktop", false));
        if picked.is_none() {
            if let Some(old) = previous {
                return old.clone();
            }
        }
    }
    if picked.is_none() {
        picked = env::var("LWM_METAPAD_PALETTE")
            .ok()
            .and_then(|s| parse(s.as_bytes(), "desktop", true));
    }
    if let Some(mut colors) = picked {
        colors.name = format!("Follow LWM · {}", colors.name);
        return colors;
    }
    follow
}
fn night() -> Colors {
    Colors::fixed(
        "dark",
        "Night",
        [
            0x171a1f, 0x20252d, 0x12161c, 0xf4f0e7, 0xaeb7c5, 0xd7a95b, 0xf4f0e7, 0xd7a95b,
            0x101820,
        ],
    )
}
/// Index zero always represents the live choice. Other IDs are stable
/// across launches, even when two exports have the same display name.
pub fn themes() -> Vec<Colors> {
    let mut result = vec![
        live(None),
        Colors::fixed(
            "lwm-graphite",
            "LWM Graphite",
            [
                0x252b31, 0x343b42, 0xfbfaf5, 0x20262b, 0x5b6873, 0x3e9ed5, 0xf1f4f6, 0x5aa9d5,
                0x101419,
            ],
        ),
        Colors::fixed(
            "lwm-dark",
            "LWM Dark",
            [
                0x101419, 0x1b2128, 0x0d1218, 0xeef4f9, 0x9eafbf, 0x55bdf8, 0xeef4f9, 0x24678f,
                0xffffff,
            ],
        ),
        Colors::fixed(
            "lwm-blue",
            "LWM Blue",
            [
                0x061e35, 0x0b355a, 0x0a3155, 0xffffff, 0xb2cfe5, 0x81d1ff, 0xffffff, 0x258fcf,
                0x021424,
            ],
        ),
        Colors::fixed(
            "light",
            "Paper light",
            [
                0xf4f3ef, 0xeeece6, 0xffffff, 0x242b35, 0x5b6370, 0x315fa3, 0x242b35, 0x315fa3,
                0xffffff,
            ],
        ),
        night(),
    ];
    if let Some(dir) = palette_path().and_then(|p| p.parent().map(|p| p.join("themes"))) {
        if let Ok(files) = dir.read_dir() {
            for entry in files.flatten().take(256) {
                let path = entry.path();
                if path.extension().is_none_or(|e| e != "json") {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if !stem
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                {
                    continue;
                }
                if let Ok((b, _)) = read_bounded(&path, 4096) {
                    if let Some(c) = parse(&b, &format!("palette-{stem}"), false) {
                        result.push(c);
                    }
                }
            }
        }
        result[6..].sort_by(|a, b| a.id.cmp(&b.id));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generated_palette_is_shared_and_replaced_with_its_source() {
        use std::sync::Arc;
        let mut colors = night();
        let Theme::Custom(a) = colors.theme() else {
            panic!()
        };
        let Theme::Custom(b) = colors.theme() else {
            panic!()
        };
        assert!(Arc::ptr_eq(&a, &b));
        colors = Colors::fixed("dark", "Replacement", [0x336699; 9]);
        let Theme::Custom(c) = colors.theme() else {
            panic!()
        };
        assert!(!Arc::ptr_eq(&a, &c));
        assert_eq!(colors.theme().palette().primary, colors.accent);
        assert_eq!(colors.span_ink, [0x336699; 3]);
    }

    #[test]
    fn presets_and_validated_palette() {
        let themes = themes();
        let ids = themes
            .iter()
            .take(6)
            .map(|p| p.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            [
                "desktop",
                "lwm-graphite",
                "lwm-dark",
                "lwm-blue",
                "light",
                "dark"
            ]
        );
        let mut value = serde_json::json!({"version":1,"source":"lwm-wayland","name":"Ocean"});
        for key in [
            "bg",
            "panel",
            "base",
            "text",
            "muted",
            "accent",
            "border",
            "selected",
            "accent_text",
            "selected_text",
            "button",
            "button_hover",
            "card2",
            "accent2",
            "warning",
            "danger",
        ] {
            value[key] = "#123abc".into();
        }
        let bytes = serde_json::to_vec(&value).unwrap();
        assert_eq!(parse(&bytes, "desktop", false).unwrap().base, rgb(0x123abc));
        let duplicate = format!("{{\"version\":1,{}", &value.to_string()[1..]);
        assert!(parse(duplicate.as_bytes(), "desktop", false).is_none());
        value["button"] = "url(icons)".into();
        assert!(parse(&serde_json::to_vec(&value).unwrap(), "desktop", false).is_none());
    }
}
