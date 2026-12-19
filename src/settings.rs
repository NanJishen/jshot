use std::{fs, io, path::Path};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

impl Theme {
    pub fn load(path: &Path) -> io::Result<Self> {
        let table = read_table(path)?;
        Ok(match table.get("theme").and_then(toml::Value::as_str) {
            Some("light") => Self::Light,
            _ => Self::Dark,
        })
    }

    pub fn save(self, path: &Path) -> io::Result<()> {
        let mut table = read_table(path)?;
        table.insert(
            "theme".into(),
            toml::Value::String(match self {
                Self::Dark => "dark".into(),
                Self::Light => "light".into(),
            }),
        );
        save_table(path, &table)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SaveToLocal(pub bool);

impl SaveToLocal {
    pub fn load(path: &Path) -> io::Result<Self> {
        Ok(Self(
            read_table(path)?
                .get("save_to_local")
                .and_then(toml::Value::as_bool)
                .unwrap_or(false),
        ))
    }

    pub fn save(self, path: &Path) -> io::Result<()> {
        let mut table = read_table(path)?;
        table.insert("save_to_local".into(), toml::Value::Boolean(self.0));
        save_table(path, &table)
    }
}

/// Whether copied and saved screenshots get rounded (transparent) corners.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoundedCorners(pub bool);

impl RoundedCorners {
    pub fn load(path: &Path) -> io::Result<Self> {
        Ok(Self(
            read_table(path)?
                .get("rounded_corners")
                .and_then(toml::Value::as_bool)
                .unwrap_or(false),
        ))
    }

    pub fn save(self, path: &Path) -> io::Result<()> {
        let mut table = read_table(path)?;
        table.insert("rounded_corners".into(), toml::Value::Boolean(self.0));
        save_table(path, &table)
    }
}

/// Which engine reads text from a screenshot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OcrEngine {
    /// The recognizer built into Windows: nothing to download.
    #[default]
    System,
    /// PP-OCRv6 models run through a downloaded ONNX Runtime: more accurate.
    Precise,
}

impl OcrEngine {
    pub fn load(path: &Path) -> io::Result<Self> {
        Ok(
            match read_table(path)?
                .get("ocr_engine")
                .and_then(toml::Value::as_str)
            {
                Some("precise") => Self::Precise,
                _ => Self::System,
            },
        )
    }

    pub fn save(self, path: &Path) -> io::Result<()> {
        let mut table = read_table(path)?;
        table.insert(
            "ocr_engine".into(),
            toml::Value::String(
                match self {
                    Self::System => "system",
                    Self::Precise => "precise",
                }
                .into(),
            ),
        );
        save_table(path, &table)
    }
}

/// Which language in-place translation writes. `Auto` turns foreign text into Chinese and
/// Chinese text into English.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TranslateTarget {
    #[default]
    Auto,
    Chinese,
    English,
    Japanese,
    Korean,
}

impl TranslateTarget {
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::Chinese,
        Self::English,
        Self::Japanese,
        Self::Korean,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Chinese => "zh",
            Self::English => "en",
            Self::Japanese => "ja",
            Self::Korean => "ko",
        }
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let table = read_table(path)?;
        let value = table.get("translate_target").and_then(toml::Value::as_str);
        Ok(Self::ALL
            .into_iter()
            .find(|target| Some(target.key()) == value)
            .unwrap_or_default())
    }

    pub fn save(self, path: &Path) -> io::Result<()> {
        let mut table = read_table(path)?;
        table.insert(
            "translate_target".into(),
            toml::Value::String(self.key().into()),
        );
        save_table(path, &table)
    }
}

pub(crate) fn save_table(path: &Path, table: &toml::Table) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // Replace only after a complete write, preserving the previous settings on failure.
    let temporary = path.with_extension("toml.tmp");
    let result =
        fs::write(&temporary, table.to_string()).and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

pub(crate) fn read_table(path: &Path) -> io::Result<toml::Table> {
    match fs::read_to_string(path) {
        Ok(text) => text
            .parse()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
pub fn path() -> io::Result<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|path| path.join("JShot").join("settings.toml"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is unavailable"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ocr_engine_defaults_to_system_and_keeps_other_settings() {
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(".tmp")
            .join(format!("ocr-engine-{}", std::process::id()));
        let path = directory.join("settings.toml");
        let _ = fs::remove_dir_all(&directory);
        assert_eq!(OcrEngine::load(&path).unwrap(), OcrEngine::System);
        Theme::Light.save(&path).unwrap();
        OcrEngine::Precise.save(&path).unwrap();
        assert_eq!(OcrEngine::load(&path).unwrap(), OcrEngine::Precise);
        assert_eq!(Theme::load(&path).unwrap(), Theme::Light);
        OcrEngine::System.save(&path).unwrap();
        assert_eq!(OcrEngine::load(&path).unwrap(), OcrEngine::System);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn translate_target_defaults_to_auto_and_keeps_other_settings() {
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(".tmp")
            .join(format!("translate-target-{}", std::process::id()));
        let path = directory.join("settings.toml");
        let _ = fs::remove_dir_all(&directory);
        assert_eq!(TranslateTarget::load(&path).unwrap(), TranslateTarget::Auto);
        Theme::Light.save(&path).unwrap();
        for target in TranslateTarget::ALL {
            target.save(&path).unwrap();
            assert_eq!(TranslateTarget::load(&path).unwrap(), target);
        }
        assert_eq!(Theme::load(&path).unwrap(), Theme::Light);
        fs::write(&path, "translate_target = 'klingon'").unwrap();
        assert_eq!(TranslateTarget::load(&path).unwrap(), TranslateTarget::Auto);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn local_saving_defaults_and_preserves_other_preferences() {
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(".tmp")
            .join(format!("local-save-settings-{}", std::process::id()));
        let path = directory.join("settings.toml");
        assert_eq!(SaveToLocal::load(&path).unwrap(), SaveToLocal(false));
        assert!(!directory.exists());
        SaveToLocal(true).save(&path).unwrap();
        Theme::Light.save(&path).unwrap();
        assert_eq!(SaveToLocal::load(&path).unwrap(), SaveToLocal(true));
        SaveToLocal(false).save(&path).unwrap();
        assert_eq!(Theme::load(&path).unwrap(), Theme::Light);
        assert_eq!(SaveToLocal::load(&path).unwrap(), SaveToLocal(false));
        for text in ["save_to_local = 'true'", "save_to_local = 1"] {
            fs::write(&path, text).unwrap();
            assert_eq!(SaveToLocal::load(&path).unwrap(), SaveToLocal(false));
        }
        fs::write(&path, "save_to_local = true\nother = 42\n").unwrap();
        let temporary = path.with_extension("toml.tmp");
        fs::create_dir(&temporary).unwrap();
        assert!(SaveToLocal(false).save(&path).is_err());
        assert_eq!(SaveToLocal::load(&path).unwrap(), SaveToLocal(true));
        fs::remove_dir(&temporary).unwrap();
        SaveToLocal(false).save(&path).unwrap();
        assert_eq!(read_table(&path).unwrap()["other"].as_integer(), Some(42));
        fs::write(&path, "save_to_local = [").unwrap();
        assert!(SaveToLocal(true).save(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "save_to_local = [");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn defaults_round_trips_and_failed_saves_preserve_settings() {
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(".tmp")
            .join(format!("theme-settings-{}", std::process::id()));
        let path = directory.join("settings.toml");
        assert!(!path.exists());
        assert_eq!(Theme::load(&path).unwrap(), Theme::Dark);
        assert!(!directory.exists());
        Theme::Light.save(&path).unwrap();
        assert_eq!(Theme::load(&path).unwrap(), Theme::Light);
        Theme::Dark.save(&path).unwrap();
        assert_eq!(Theme::load(&path).unwrap(), Theme::Dark);

        for text in ["", "theme = 'unknown'", "theme = 42"] {
            fs::write(&path, text).unwrap();
            assert_eq!(Theme::load(&path).unwrap(), Theme::Dark);
        }
        fs::write(&path, "other = true\ntheme = 'light'\n").unwrap();
        Theme::Dark.save(&path).unwrap();
        assert_eq!(read_table(&path).unwrap()["other"].as_bool(), Some(true));

        let original = fs::read_to_string(&path).unwrap();
        let temporary = path.with_extension("toml.tmp");
        fs::create_dir(&temporary).unwrap();
        assert!(Theme::Light.save(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        fs::remove_dir(&temporary).unwrap();

        fs::write(&path, "theme = [").unwrap();
        assert!(Theme::load(&path).is_err());
        assert!(Theme::Light.save(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "theme = [");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn rounded_corners_default_off_and_persist() {
        let dir = std::env::temp_dir().join(format!("jshot-rounded-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.toml");
        assert_eq!(RoundedCorners::load(&path).unwrap(), RoundedCorners(false));
        RoundedCorners(true).save(&path).unwrap();
        assert_eq!(RoundedCorners::load(&path).unwrap(), RoundedCorners(true));
        // Other settings stay put.
        Theme::Light.save(&path).unwrap();
        assert_eq!(RoundedCorners::load(&path).unwrap(), RoundedCorners(true));
        let _ = fs::remove_dir_all(&dir);
    }
}
