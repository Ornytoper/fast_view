// Некоторые типы/функции сетевого слоя зарезервированы для следующих фаз
// (discovery, favorites, list_shares, дополнительные backend'ы).
#![allow(dead_code)]

pub mod backend;
pub mod gvfs;
pub mod manager;
pub mod types;
pub mod uri;

pub use manager::NetworkManager;
pub use types::*;
pub use uri::is_supported;
