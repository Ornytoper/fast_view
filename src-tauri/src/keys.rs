//! Загрузка ключей шифрования (HCPK, RPG Maker MV).
//!
//! Ключевой материал не хранится в репозитории: он берётся из окружения
//! (`FASTVIEW_HCPK_KEY`, `FASTVIEW_RPGMVP_KEY`) или из `keys.json` рядом
//! с настройками. Если ключа нет, формат просит его в поле «Пароль».

use fastview_core::keys;

/// Читает ключи и регистрирует их в `fastview-core`. Вызывается один раз
/// при старте приложения, до любых запросов превью.
pub fn load() {
    let hcpk = env_key("FASTVIEW_HCPK_KEY").or_else(|| config_key("hcpk"));
    let rpgmvp = env_key("FASTVIEW_RPGMVP_KEY").or_else(|| config_key("rpgmvp"));
    keys::set_hcpk(hcpk);
    keys::set_rpgmvp(rpgmvp);
}

fn env_key<const N: usize>(name: &str) -> Option<[u8; N]> {
    let value = std::env::var(name).ok()?;
    parse_hex(&value)
}

fn config_key<const N: usize>(field: &str) -> Option<[u8; N]> {
    let path = crate::settings::config_dir()
        .join("fastview")
        .join("keys.json");
    let text = std::fs::read_to_string(path).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    parse_hex(json.get(field)?.as_str()?)
}

fn parse_hex<const N: usize>(value: &str) -> Option<[u8; N]> {
    let value = value.trim();
    if value.len() != N * 2 {
        return None;
    }
    let mut key = [0u8; N];
    for (index, chunk) in value.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let text = std::str::from_utf8(chunk).ok()?;
        key[index] = u8::from_str_radix(text, 16).ok()?;
    }
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_keys() {
        assert_eq!(parse_hex::<4>("00112233"), Some([0x00, 0x11, 0x22, 0x33]));
        assert_eq!(parse_hex::<4>("0011 2233"), None, "пробелы не допускаются");
        assert_eq!(parse_hex::<4>("0011"), None, "короткий ключ отброшен");
        assert_eq!(
            parse_hex::<2>("0011zz22"),
            None,
            "не-hex-символ отбрасывает ключ"
        );
    }
}
