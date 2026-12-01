use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::network::types::NetworkFavorite;

const SORT_KEYS: &[&str] = &["name", "size", "modified"];
const LOCALES: &[&str] = &["", "ru", "en"];
pub const MIN_ICON_SIZE: u32 = 16;
pub const MAX_ICON_SIZE: u32 = 96;
/// Избранных серверов не больше, чем уместится в диалоге.
pub const MAX_NETWORK_FAVORITES: usize = 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub sort_key: String,
    pub sort_desc: bool,
    pub show_hidden: bool,
    pub locale: String,
    pub icon_size: u32,
    pub last_extract_dir: String,
    pub hover_autoplay: bool,
    /// Последняя открытая папка: приложение стартует с неё.
    pub last_dir: String,
    /// Избранные сетевые серверы (без пароля). Пароли не сохраняются
    /// принципиально; имя пользователя и домен хранятся в открытом виде —
    /// это метаданные, а не секрет.
    pub network_favorites: Vec<NetworkFavorite>,
    /// Папки, выбранные пользователем в нативном диалоге для распаковки:
    /// сохраняются и разрешаются при следующем запуске.
    #[serde(default)]
    pub allowed_extract_dirs: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            sort_key: "name".into(),
            sort_desc: false,
            show_hidden: false,
            locale: String::new(),
            icon_size: 20,
            last_extract_dir: String::new(),
            hover_autoplay: true,
            last_dir: String::new(),
            network_favorites: Vec::new(),
            allowed_extract_dirs: Vec::new(),
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        Self::load_from(&Self::path()).unwrap_or_default()
    }

    pub fn load_from(path: &Path) -> Option<Self> {
        let text = fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok().map(Self::normalized)
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }

        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let temporary = path.with_extension(format!("json.tmp-{}", std::process::id()));
        fs::write(&temporary, json).map_err(|e| e.to_string())?;
        fs::rename(&temporary, path).map_err(|e| e.to_string())
    }

    pub fn normalized(mut self) -> Self {
        if !SORT_KEYS.contains(&self.sort_key.as_str()) {
            self.sort_key = "name".into();
        }
        if !LOCALES.contains(&self.locale.as_str()) {
            self.locale.clear();
        }
        self.icon_size = self.icon_size.clamp(MIN_ICON_SIZE, MAX_ICON_SIZE);
        if self.network_favorites.len() > MAX_NETWORK_FAVORITES {
            self.network_favorites.truncate(MAX_NETWORK_FAVORITES);
        }
        self.network_favorites.retain(|favorite| {
            crate::network::is_supported(&favorite.url) && !favorite.display_name.is_empty()
        });
        self
    }

    pub fn path() -> PathBuf {
        config_dir().join("fastview").join("settings.json")
    }
}

fn config_dir() -> PathBuf {
    // На Linux XDG-переменные остаются приоритетом; на macOS/Windows
    // используются платформенные каталоги (~/Library/Application Support,
    // %APPDATA%).
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(dir);
    }
    dirs::config_dir().unwrap_or_else(std::env::temp_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_keeps_values() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("fastview/settings.json");

        let settings = Settings {
            sort_key: "size".into(),
            sort_desc: true,
            show_hidden: true,
            locale: "en".into(),
            icon_size: 48,
            last_extract_dir: "/tmp/out".into(),
            hover_autoplay: false,
            last_dir: "/tmp/in".into(),
            network_favorites: Vec::new(),
            allowed_extract_dirs: Vec::new(),
        };
        settings.save_to(&path).unwrap();

        assert_eq!(Settings::load_from(&path), Some(settings));
    }

    #[test]
    fn broken_file_falls_back_to_default() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(Settings::load_from(&path), None);
    }

    #[test]
    fn invalid_values_are_normalized() {
        let settings = Settings {
            sort_key: "nonsense".into(),
            sort_desc: false,
            show_hidden: false,
            locale: "de".into(),
            icon_size: 500,
            last_extract_dir: String::new(),
            hover_autoplay: true,
            last_dir: String::new(),
            network_favorites: Vec::new(),
            allowed_extract_dirs: Vec::new(),
        }
        .normalized();

        assert_eq!(settings.sort_key, "name");
        assert_eq!(settings.locale, "");
        assert_eq!(settings.icon_size, MAX_ICON_SIZE);
        assert!(settings.last_extract_dir.is_empty());
    }

    #[test]
    fn missing_fields_use_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        std::fs::write(&path, r#"{"sortKey":"modified"}"#).unwrap();

        let loaded = Settings::load_from(&path).unwrap();
        assert_eq!(loaded.sort_key, "modified");
        assert_eq!(loaded.locale, "");
        assert!(!loaded.show_hidden);
        assert_eq!(
            loaded.icon_size, 20,
            "старый конфиг получает размер по умолчанию"
        );
    }
}
