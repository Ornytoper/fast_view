//! Ключи шифрования для форматов с закрытым содержимым (HCPK, RPG Maker MV).
//!
//! Ключевой материал не хранится в репозитории. Он загружается при старте
//! приложения:
//! 1) из переменных окружения `FASTVIEW_HCPK_KEY` / `FASTVIEW_RPGMVP_KEY`
//!    (hex: 64 символа для HCPK, 32 для RPG Maker);
//! 2) из конфигурационного файла `keys.json` рядом с настройками:
//!    `{ "hcpk": "<64 hex>", "rpgmvp": "<32 hex>" }`.
//!
//! Если ключа нет, соответствующий формат просит его у пользователя
//! (поле «Пароль» в диалоге распаковки) или показывает ошибку.

use std::sync::Mutex;

#[derive(Default)]
struct KeyStore {
    hcpk: Option<[u8; 32]>,
    rpgmvp: Option<[u8; 16]>,
}

static STORE: Mutex<KeyStore> = Mutex::new(KeyStore {
    hcpk: None,
    rpgmvp: None,
});

/// Регистрирует ключ HCPK (32 байта).
pub fn set_hcpk(key: Option<[u8; 32]>) {
    STORE.lock().unwrap().hcpk = key;
}

/// Регистрирует ключ RPG Maker MV (16 байт).
pub fn set_rpgmvp(key: Option<[u8; 16]>) {
    STORE.lock().unwrap().rpgmvp = key;
}

/// Ключ HCPK, если он задан конфигурацией.
pub fn hcpk() -> Option<[u8; 32]> {
    STORE.lock().unwrap().hcpk
}

/// Ключ RPG Maker MV, если он задан конфигурацией.
pub fn rpgmvp() -> Option<[u8; 16]> {
    STORE.lock().unwrap().rpgmvp
}
