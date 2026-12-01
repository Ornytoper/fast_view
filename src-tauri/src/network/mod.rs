// Сетевой слой: общие типы, парсеры вывода системных утилит и менеджер
// платформенных бэкендов (GVfs, macOS SMB, Windows WNet).
#![allow(dead_code)]

pub mod backend;
#[cfg(target_os = "linux")]
pub mod gvfs;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod manager;
pub mod parse;
pub mod process;
pub mod types;
pub mod uri;
#[cfg(target_os = "windows")]
pub mod windows;

pub use manager::NetworkManager;
pub use types::*;
pub use uri::is_supported;
