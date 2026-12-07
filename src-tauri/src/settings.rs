use std::{
    fs,
    path::{Path, PathBuf},
};

use aes_gcm::aead::Aead;
use aes_gcm::aead::generic_array::GenericArray;
use aes_gcm::{Aes256Gcm, KeyInit};
use serde::{Deserialize, Serialize};

use crate::network::types::NetworkFavorite;

const SORT_KEYS: &[&str] = &["name", "size", "modified"];
const LOCALES: &[&str] = &["", "ru", "en"];
pub const MIN_ICON_SIZE: u32 = 16;
pub const MAX_ICON_SIZE: u32 = 96;
/// Избранных серверов не больше, чем уместится в диалоге.
pub const MAX_NETWORK_FAVORITES: usize = 20;
/// Разрешённых папок распаковки — немного: это подсказки, а не реестр.
const MAX_ALLOWED_EXTRACT_DIRS: usize = 50;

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
    /// Папки, разрешённые нативным диалогом для распаковки. Список принадлежит
    /// бэкенду: webview не может его задать (`skip_deserializing` — иначе он
    /// подсунул бы список через `set_settings`, и он зашифровался бы в блоб),
    /// а на диск попадает только зашифрованный блоб (`save_with` вырезает
    /// открытый ключ). Сериализуется в ответе `get_settings`, чтобы UI мог
    /// подставить разрешённую папку распаковки.
    #[serde(default, skip_deserializing)]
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
        Self::load_with(path, &Self::keys_path())
    }

    fn load_with(path: &Path, keys_path: &Path) -> Option<Self> {
        let text = fs::read_to_string(path).ok()?;
        let value: serde_json::Value = serde_json::from_str(&text).ok()?;

        // Разрешённые через диалог папки лежат зашифрованными; битый блоб
        // (или чужой файл) просто не даёт списка.
        let dirs = value
            .get("allowedExtractDirsEnc")
            .and_then(serde_json::Value::as_str)
            .and_then(|blob| decrypt_dirs(blob, keys_path))
            .unwrap_or_default();

        let mut settings: Settings = serde_json::from_value(value).ok()?;
        settings.allowed_extract_dirs = dirs;
        Some(settings.normalized())
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        self.save_with(path, &Self::keys_path())
    }

    /// Добавляет папку, разрешённую нативным диалогом, в зашифрованный блоб.
    /// Вызывается из `allow_dialog_dir`: этот жест — единственный способ
    /// открыть путь вне текущих корней (ADR 0002, §3).
    pub fn add_extract_dir(&mut self, dir: &str) {
        if !self
            .allowed_extract_dirs
            .iter()
            .any(|existing| existing == dir)
        {
            self.allowed_extract_dirs.push(dir.to_string());
        }
        self.allowed_extract_dirs.truncate(MAX_ALLOWED_EXTRACT_DIRS);
    }

    fn save_with(&self, path: &Path, keys_path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }

        let mut value = serde_json::to_value(self).map_err(|e| e.to_string())?;
        // Открытый список на диск не пишем: только зашифрованный блоб.
        value
            .as_object_mut()
            .map(|object| object.remove("allowedExtractDirs"));
        if !self.allowed_extract_dirs.is_empty() {
            if let Some(blob) = encrypt_dirs(&self.allowed_extract_dirs, keys_path) {
                value["allowedExtractDirsEnc"] = serde_json::Value::String(blob);
            }
        } else if let Some(blob) = existing_blob(path) {
            // `set_settings` приходит с пустым списком (поле не
            // десериализуется): не затираем сохранённый блоб — он принадлежит
            // бэкенду, а не вебвью.
            value["allowedExtractDirsEnc"] = serde_json::Value::String(blob);
        }

        let json = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
        write_atomic(path, &json)
    }

    /// Файл ключей (`keys.json`): пользовательские ключи форматов плюс
    /// автогенерируемый `settingsKey` для блоба разрешённых папок.
    fn keys_path() -> PathBuf {
        config_dir().join("fastview").join("keys.json")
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
        if self.allowed_extract_dirs.len() > MAX_ALLOWED_EXTRACT_DIRS {
            self.allowed_extract_dirs.truncate(MAX_ALLOWED_EXTRACT_DIRS);
        }
        self.network_favorites.retain(|favorite| {
            crate::network::is_supported(&favorite.url) && !favorite.display_name.is_empty()
        });
        for favorite in &mut self.network_favorites {
            favorite.url = strip_url_password(&favorite.url);
        }
        self
    }

    pub fn path() -> PathBuf {
        config_dir().join("fastview").join("settings.json")
    }
}

pub(crate) fn config_dir() -> PathBuf {
    // На Linux XDG-переменные остаются приоритетом; на macOS/Windows
    // используются платформенные каталоги (~/Library/Application Support,
    // %APPDATA%).
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(dir);
    }
    dirs::config_dir().unwrap_or_else(std::env::temp_dir)
}

/// Пароль в избранном не хранится принципиально, но пользователь мог
/// ввести его прямо в URL (`smb://user:pass@host/share`) — срезаем.
/// Имя пользователя не секрет и остаётся.
fn strip_url_password(url: &str) -> String {
    let Ok(mut parsed) = url::Url::parse(url) else {
        return url.to_string();
    };
    if parsed.password().is_some() {
        let _ = parsed.set_password(None);
    }
    parsed.into()
}

/// Существующий блоб из файла настроек (если он есть и разбирается).
fn existing_blob(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value
        .get("allowedExtractDirsEnc")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

/// Атомарная запись: временный файл со случайным именем и O_EXCL, затем
/// rename. Предсказуемое имя (pid) можно заранее занять симлинком.
fn write_atomic(path: &Path, json: &str) -> Result<(), String> {
    use std::io::Write;
    let mut random = [0u8; 8];
    getrandom::getrandom(&mut random).map_err(|e| e.to_string())?;
    let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let temporary = path.with_extension(format!("json.tmp-{}-{suffix}", std::process::id()));
    if let Err(error) = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .and_then(|mut file| file.write_all(json.as_bytes()))
    {
        let _ = fs::remove_file(&temporary);
        return Err(error.to_string());
    }
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error.to_string());
    }
    Ok(())
}

/// Ключ блоба настроек: генерируется один раз и хранится в `keys.json`.
///
/// Это защита приватности (пути не лежат в settings.json открытым текстом),
/// а не граница против webview: тот и так может читать файлы пользователя
/// через файловый менеджер (см. ADR 0002, §1).
fn settings_key(keys_path: &Path) -> Option<[u8; 32]> {
    let existing: Option<serde_json::Value> = fs::read_to_string(keys_path)
        .ok()
        .map(|text| serde_json::from_str(&text))
        .transpose()
        .ok()
        .flatten();

    if let Some(hex) = existing
        .as_ref()
        .and_then(|json| json.get("settingsKey"))
        .and_then(serde_json::Value::as_str)
    {
        return from_hex(hex).and_then(|bytes| bytes.try_into().ok());
    }

    // Файл есть, но не разбирается: в нём могут быть ключи пользователя —
    // не перезаписываем и ничего не шифруем.
    if existing.is_none() && fs::exists(keys_path).unwrap_or(false) {
        return None;
    }

    let mut key = [0u8; 32];
    getrandom::getrandom(&mut key).ok()?;
    let mut json = existing.unwrap_or_else(|| serde_json::json!({}));
    json["settingsKey"] = serde_json::Value::String(to_hex(&key));
    if let Some(parent) = keys_path.parent() {
        fs::create_dir_all(parent).ok()?;
    }
    // Права ужесточаем ДО записи: файл мог уже существовать с более широким
    // режимом (создан старой версией приложения). Создание — тоже 0600.
    #[cfg(unix)]
    tighten_keys(keys_path);
    let pretty = serde_json::to_string_pretty(&json).ok()?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    use std::io::Write;
    options
        .open(keys_path)
        .and_then(|mut file| file.write_all(pretty.as_bytes()))
        .ok()?;
    // Сбой установки прав не отменяет ключ: он уже записан и пригоден,
    // а повторная попытка ужесточить произойдёт при следующем вызове.
    #[cfg(unix)]
    tighten_keys(keys_path);
    Some(key)
}

#[cfg(unix)]
fn tighten_keys(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

/// Шифрует список папок AES-256-GCM: nonce || ciphertext, hex-строкой.
fn encrypt_dirs(dirs: &[String], keys_path: &Path) -> Option<String> {
    let key = settings_key(keys_path)?;
    let cipher = Aes256Gcm::new(GenericArray::from_slice(&key));
    let mut nonce = [0u8; 12];
    getrandom::getrandom(&mut nonce).ok()?;
    let plain = serde_json::to_string(dirs).ok()?;
    let ciphertext = cipher
        .encrypt(GenericArray::from_slice(&nonce), plain.as_bytes())
        .ok()?;
    Some(to_hex(&nonce) + &to_hex(&ciphertext))
}

fn decrypt_dirs(blob: &str, keys_path: &Path) -> Option<Vec<String>> {
    let bytes = from_hex(blob)?;
    if bytes.len() < 12 + 16 {
        return None; // nonce + тег
    }
    let key = settings_key(keys_path)?;
    let cipher = Aes256Gcm::new(GenericArray::from_slice(&key));
    let plain = cipher
        .decrypt(GenericArray::from_slice(&bytes[..12]), &bytes[12..])
        .ok()?;
    serde_json::from_str(std::str::from_utf8(&plain).ok()?).ok()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn from_hex(value: &str) -> Option<Vec<u8>> {
    let value = value.trim();
    if !value.len().is_multiple_of(2) {
        return None;
    }
    (0..value.len() / 2)
        .map(|index| u8::from_str_radix(&value[index * 2..index * 2 + 2], 16).ok())
        .collect()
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
            allowed_extract_dirs: vec!["/tmp/dest".into()],
        };
        let keys = tmp.path().join("fastview/keys.json");
        settings.save_with(&path, &keys).unwrap();

        // В файле настроек путей в открытом виде нет — только зашифрованный
        // блоб; после чтения список восстанавливается.
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("/tmp/dest"), "{text}");
        assert!(text.contains("allowedExtractDirsEnc"));

        assert_eq!(Settings::load_with(&path, &keys), Some(settings));
    }

    #[test]
    fn settings_key_is_generated_once() {
        let tmp = tempfile::tempdir().unwrap();
        let keys = tmp.path().join("fastview/keys.json");

        let first = settings_key(&keys).unwrap();
        let second = settings_key(&keys).unwrap();
        assert_eq!(first, second, "ключ стабилен между запусками");

        // Чужой/битый keys.json не перезаписывается: шифрование отключается.
        let foreign = tmp.path().join("foreign.json");
        fs::write(&foreign, "not json").unwrap();
        assert_eq!(settings_key(&foreign), None);
        assert_eq!(fs::read_to_string(&foreign).unwrap(), "not json");
    }

    #[test]
    fn webview_cannot_forge_allowed_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        // JSON вебвью (set_settings) с подделанным списком папок.
        fs::write(
            &path,
            r#"{"allowedExtractDirs":["/etc","/root"],"sortKey":"name"}"#,
        )
        .unwrap();
        let keys = tmp.path().join("fastview/keys.json");

        let loaded = Settings::load_with(&path, &keys).unwrap();
        assert!(
            loaded.allowed_extract_dirs.is_empty(),
            "поле не десериализуется из JSON"
        );

        // И через save подделка не попадает в блоб.
        loaded.save_with(&path, &keys).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("allowedExtractDirsEnc"), "{text}");
    }

    #[test]
    fn favorite_url_password_is_stripped() {
        let settings = Settings {
            network_favorites: vec![NetworkFavorite {
                id: "x".into(),
                display_name: "share on host".into(),
                url: "smb://user:s3cret@host/share".into(),
                username: Some("user".into()),
                domain: None,
                options: Default::default(),
            }],
            ..Settings::default()
        }
        .normalized();

        assert_eq!(settings.network_favorites[0].url, "smb://user@host/share");
    }

    #[test]
    fn broken_blob_yields_no_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        fs::write(&path, r#"{"allowedExtractDirsEnc":"zznotahexblob"}"#).unwrap();
        let keys = tmp.path().join("fastview/keys.json");

        let loaded = Settings::load_with(&path, &keys).unwrap();
        assert!(loaded.allowed_extract_dirs.is_empty());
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

    #[test]
    fn empty_list_does_not_erase_blob() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        let keys = tmp.path().join("fastview/keys.json");

        let mut settings = Settings::default();
        settings.add_extract_dir("/tmp/dest");
        settings.save_with(&path, &keys).unwrap();
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains("allowedExtractDirsEnc")
        );

        // `set_settings` приходит с пустым списком: блоб должен остаться.
        Settings::default().save_with(&path, &keys).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("allowedExtractDirsEnc"), "{text}");
        assert_eq!(
            Settings::load_with(&path, &keys)
                .unwrap()
                .allowed_extract_dirs,
            vec!["/tmp/dest".to_string()]
        );
    }

    #[test]
    fn plaintext_dirs_never_reach_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        let keys = tmp.path().join("fastview/keys.json");

        let mut settings = Settings::default();
        settings.add_extract_dir("/tmp/secret-place");
        settings.save_with(&path, &keys).unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("/tmp/secret-place"), "{text}");
        assert!(!text.contains("allowedExtractDirs\""), "{text}");
        // Но в ответе `get_settings` список есть: UI подставляет папку.
        let json = serde_json::to_string(&settings).unwrap();
        assert!(json.contains("/tmp/secret-place"), "{json}");
    }
}
