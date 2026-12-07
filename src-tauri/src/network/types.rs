use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

/// Учётные данные для подключения к сетевому ресурсу.
/// Пароль хранится только в памяти на время одной сессии и затирается
/// при удалении структуры.
///
/// `Serialize` намеренно не выводится: сериализация учётных данных (лог,
/// ответ команды, дамп состояния) утечёт паролем в UI/журнал.
#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkCredentials {
    pub username: Option<String>,
    pub domain: Option<String>,
    pub password: Option<String>,
}

/// Ручной Debug: пароль заменяется на `Redacted` — случайный `{:?}`
/// (лог, сообщение паники) не должен утащить секрет.
impl std::fmt::Debug for NetworkCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetworkCredentials")
            .field("username", &self.username)
            .field("domain", &self.domain)
            .field("password", &self.password.as_ref().map(|_| "Redacted"))
            .finish()
    }
}

impl Drop for NetworkCredentials {
    fn drop(&mut self) {
        if let Some(password) = self.password.as_mut() {
            password.zeroize();
        }
        self.password = None;
    }
}

/// Опции монтирования.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MountOptions {
    pub read_only: bool,
    /// Отключить SMB signing / разрешить нешифрованный WebDAV.
    pub insecure: bool,
}

/// Описание подключённого сетевого ресурса.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MountHandle {
    pub id: String,
    pub url: String,
    pub mount_point: PathBuf,
    pub backend: String,
}

/// Шара или ресурс, доступный на сервере.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkShare {
    pub name: String,
    pub url: String,
}

/// Сохраняемый избранный сервер (без пароля).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkFavorite {
    pub id: String,
    pub display_name: String,
    pub url: String,
    pub username: Option<String>,
    pub domain: Option<String>,
    pub options: MountOptions,
}

/// Найденный сетевой узел.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredService {
    pub name: String,
    pub scheme: String,
    pub url: String,
}
