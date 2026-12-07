// Пути нужны только для GVfs-хелперов, которые есть на Linux.
#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};

use url::Url;

pub const SUPPORTED_SCHEMES: &[&str] = &[
    "smb", "sftp", "ssh", "ftp", "ftps", "webdav", "dav", "davs", "nfs", "afp",
];

/// Проверяет, что схема поддерживается.
pub fn is_supported(url: &str) -> bool {
    Url::parse(url)
        .ok()
        .map(|u| SUPPORTED_SCHEMES.contains(&u.scheme()))
        .unwrap_or(false)
}

/// Нормализует URL: убирает опасные пути, проверяет схему.
pub fn normalize(url: &str) -> Result<Url, String> {
    // Url::parse нормализует `..`, поэтому проверяем исходную строку до
    // парсинга — включая percent-encoded `%2e%2e`.
    if url.contains("..") || url.contains('\\') {
        return Err("URL contains unsafe path components".into());
    }
    if percent_decode(url).contains("..") {
        return Err("URL contains unsafe path components".into());
    }
    let parsed = Url::parse(url).map_err(|e| format!("invalid URL: {e}"))?;
    if !SUPPORTED_SCHEMES.contains(&parsed.scheme()) {
        return Err(format!("unsupported scheme: {}", parsed.scheme()));
    }
    if parsed.host().is_none() {
        return Err("URL must contain a host".into());
    }
    Ok(parsed)
}

/// Человекочитаемое имя ресурса для UI.
pub fn display_name(url: &Url) -> String {
    let host = url.host_str().unwrap_or("unknown");
    let share = url
        .path()
        .trim_start_matches('/')
        .split('/')
        .next()
        .filter(|s| !s.is_empty());
    match share {
        Some(s) => format!("{} on {}", s, host),
        None => host.to_string(),
    }
}

/// URL сервера для list_shares: убирает путь к шаре.
pub fn server_url(url: &Url) -> Result<Url, String> {
    let mut base = url.clone();
    base.set_path("/");
    base.set_query(None);
    Ok(base)
}

/// Экранирование значения в стиле `g_mount_spec_to_string` (GVfs):
/// неэкранированными остаются unreserved-байты и `$&'()*+`.
fn gvfs_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 8);
    for byte in value.bytes() {
        let ch = byte as char;
        if ch.is_ascii_alphanumeric()
            || matches!(
                ch,
                '-' | '.' | '_' | '~' | '$' | '&' | '\'' | '(' | ')' | '*' | '+'
            )
        {
            out.push(ch);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Percent-кодирует компонент URL (userinfo: логин/домен/пароль): кодируется
/// всё, кроме unreserved-байтов RFC 3986 (`A-Za-z0-9-._~`), включая `%` →
/// `%25`. Сырые `@ / ; : # ?` из введённых пользователем значений иначе
/// перестроили бы authority — подключение к чужому хосту с кредами
/// пользователя (фишинг). Не-ASCII байты кодируются побайтно, что для
/// UTF-8 эквивалентно кодированию символа.
pub fn percent_encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let ch = byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.' | '_' | '~') {
            out.push(ch);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Заменяет userinfo вида `//user:pass@host` на `//***@host`: системные
/// утилиты могут эхо-нуть URL с учётными данными в stderr, а тот уходит в
/// UI. Userinfo — всё между `//` и первым `@`, если до следующего `/`
/// (начала пути); разделители `//` и `@` сохраняем.
pub fn redact_url_userinfo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find("//") {
        out.push_str(&rest[..pos + 2]);
        rest = &rest[pos + 2..];
        let limit = rest.find('/').unwrap_or(rest.len());
        if let Some(at) = rest[..limit].find('@') {
            out.push_str("***");
            rest = &rest[at..];
        }
        // Иначе это не учётные данные — продолжаем поиск со следующего `//`.
    }
    out.push_str(rest);
    out
}

/// Декодирует percent-кодирование пути URL (url::path() возвращает
/// закодированные значения, а в mount spec GVfs попадают декодированные).
fn percent_decode(value: &str) -> String {
    let bytes = percent_decode_bytes(value);
    String::from_utf8(bytes).unwrap_or_else(|_| value.to_string())
}

/// Простой percent-декодер без внешних зависимостей: `%XX` → байт.
fn percent_decode_bytes(value: &str) -> Vec<u8> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let Some(hex) = bytes.get(index + 1..index + 3)
            && let Ok(text) = std::str::from_utf8(hex)
            && let Ok(byte) = u8::from_str_radix(text, 16)
        {
            out.push(byte);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    out
}

/// Имя шары/тома из пути URL (первый сегмент, декодированный).
fn first_path_segment(url: &Url) -> String {
    let segment = url
        .path()
        .trim_start_matches('/')
        .split('/')
        .next()
        .unwrap_or("");
    percent_decode(segment)
}

/// Имя FUSE-каталога GVfs для URL.
///
/// GVfs строит путь как `type:key=value,...`, где ключи GMountSpec
/// **отсортированы по алфавиту** (см. `g_mount_spec_to_string`), а значения
/// percent-экранированы. Форматы ключей — из исходников бэкендов:
/// - smb: тип `smb-share`, ключи `server`, `share`, опционально `domain`, `port`, `user`;
/// - sftp/ftp: тип совпадает со схемой, ключи `host`, опционально `port`, `user`;
/// - dav/davs: тип `dav`, ключи `host`, `ssl`, опционально `port`, `user`;
/// - nfs: тип `nfs`, ключ `host` (export идёт в mount prefix, в имени его нет);
/// - afp: тип `afp`, ключи `host`, опционально `user`, `volume`.
pub fn gvfs_mount_name(url: &Url, domain: Option<&str>, user: Option<&str>) -> String {
    let host = url.host_str().unwrap_or("unknown");
    // user/domain из аргументов приоритетнее; иначе берём из URL (user@host).
    let user = user
        .filter(|u| !u.is_empty())
        .map(String::from)
        .or_else(|| {
            let encoded = url.username();
            (!encoded.is_empty())
                .then(|| percent_decode(encoded))
                .filter(|decoded| !decoded.is_empty())
        });
    let domain = domain.filter(|d| !d.is_empty());
    let port = url.port();

    let mut items: Vec<(String, String)> = Vec::new();

    match url.scheme() {
        "smb" => {
            items.push(("share".into(), first_path_segment(url)));
            items.push(("server".into(), host.into()));
            if let Some(domain) = domain {
                items.push(("domain".into(), domain.into()));
            }
            if let Some(user) = user {
                items.push(("user".into(), user));
            }
            if let Some(port) = port {
                items.push(("port".into(), port.to_string()));
            }
            build_mount_name("smb-share", items)
        }
        "sftp" | "ssh" | "ftp" | "ftps" => {
            let scheme = if url.scheme() == "ssh" {
                "sftp"
            } else {
                url.scheme()
            };
            items.push(("host".into(), host.into()));
            if let Some(user) = user {
                items.push(("user".into(), user));
            }
            if let Some(port) = port {
                items.push(("port".into(), port.to_string()));
            }
            build_mount_name(scheme, items)
        }
        "webdav" | "dav" | "davs" => {
            let ssl = if url.scheme() == "davs" || url.scheme() == "webdavs" {
                "true"
            } else {
                "false"
            };
            items.push(("host".into(), host.into()));
            items.push(("ssl".into(), ssl.into()));
            if let Some(user) = user {
                items.push(("user".into(), user));
            }
            if let Some(port) = port {
                items.push(("port".into(), port.to_string()));
            }
            build_mount_name("dav", items)
        }
        "nfs" => {
            // NFS: export живёт в mount prefix, в имени только host.
            items.push(("host".into(), host.into()));
            if let Some(port) = port {
                items.push(("port".into(), port.to_string()));
            }
            build_mount_name("nfs", items)
        }
        "afp" => {
            let volume = first_path_segment(url);
            items.push(("host".into(), host.into()));
            if !volume.is_empty() {
                items.push(("volume".into(), volume));
            }
            if let Some(user) = user {
                items.push(("user".into(), user));
            }
            build_mount_name("afp", items)
        }
        other => {
            items.push(("host".into(), host.into()));
            build_mount_name(other, items)
        }
    }
}

fn build_mount_name(type_name: &str, mut items: Vec<(String, String)>) -> String {
    items.sort_by(|a, b| a.0.cmp(&b.0));
    let pairs = items
        .iter()
        .map(|(key, value)| format!("{key}={}", gvfs_escape(value)))
        .collect::<Vec<_>>()
        .join(",");
    format!("{type_name}:{pairs}")
}

/// Базовый каталог GVfs для текущего пользователя (только Linux).
#[cfg(target_os = "linux")]
pub fn gvfs_base() -> PathBuf {
    let uid = unsafe { libc::getuid() };
    PathBuf::from(format!("/run/user/{uid}/gvfs"))
}

/// Возможные пути монтирования для URL (учётные данные влияют на имя:
/// user/domain попадают в mount spec).
#[cfg(target_os = "linux")]
pub fn possible_mount_points(url: &Url, domain: Option<&str>, user: Option<&str>) -> Vec<PathBuf> {
    let base = gvfs_base();
    vec![
        base.join(gvfs_mount_name(url, domain, user)),
        Path::new(&format!(
            "{}/.gvfs",
            std::env::var("HOME").unwrap_or_default()
        ))
        .join(gvfs_mount_name(url, domain, user)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_smb_url() {
        let url = normalize("smb://server/share").unwrap();
        assert_eq!(url.scheme(), "smb");
        assert_eq!(url.host_str(), Some("server"));
    }

    #[test]
    fn rejects_unsupported_scheme() {
        assert!(normalize("http://server/share").is_err());
    }

    #[test]
    fn rejects_traversal_in_url() {
        assert!(normalize("smb://server/share/../other").is_err());
    }

    #[test]
    fn display_name_uses_share_and_host() {
        let url = Url::parse("smb://server/share").unwrap();
        assert_eq!(display_name(&url), "share on server");
    }

    #[test]
    fn gvfs_mount_name_for_smb() {
        // Ключи отсортированы: server, share, user (как в g_mount_spec_to_string).
        let url = Url::parse("smb://user@server/share").unwrap();
        assert_eq!(
            gvfs_mount_name(&url, None, Some("user")),
            "smb-share:server=server,share=share,user=user"
        );
    }

    #[test]
    fn gvfs_mount_name_smb_with_domain_and_port() {
        let url = Url::parse("smb://server:1445/share").unwrap();
        assert_eq!(
            gvfs_mount_name(&url, Some("WORKGROUP"), None),
            // domain < port < server < share по алфавиту.
            "smb-share:domain=WORKGROUP,port=1445,server=server,share=share"
        );
    }

    #[test]
    fn gvfs_mount_name_escapes_values() {
        let url = Url::parse("smb://server/my share").unwrap();
        assert_eq!(
            gvfs_mount_name(&url, None, None),
            "smb-share:server=server,share=my%20share"
        );
    }

    #[test]
    fn gvfs_mount_name_davs_has_ssl() {
        let url = Url::parse("davs://host/remote.php").unwrap();
        assert_eq!(gvfs_mount_name(&url, None, None), "dav:host=host,ssl=true");
    }

    #[test]
    fn gvfs_mount_name_nfs_has_no_share() {
        // В NFS-бэкенде только host; export живёт в mount prefix.
        let url = Url::parse("nfs://server/export/data").unwrap();
        assert_eq!(gvfs_mount_name(&url, None, None), "nfs:host=server");
    }

    #[test]
    fn gvfs_mount_name_sftp() {
        let url = Url::parse("sftp://user@host:2222/home/user").unwrap();
        assert_eq!(
            gvfs_mount_name(&url, None, None),
            "sftp:host=host,port=2222,user=user"
        );
    }

    #[test]
    fn server_url_strips_share_path() {
        let url = Url::parse("smb://server/share/folder").unwrap();
        let server = server_url(&url).unwrap();
        assert_eq!(server.as_str(), "smb://server/");
    }

    #[test]
    fn percent_encode_component_keeps_unreserved_only() {
        // unreserved RFC 3986 проходит как есть.
        assert_eq!(
            percent_encode_component("plain-user.name_~tag9"),
            "plain-user.name_~tag9"
        );
        // Символы, ломающие authority, кодируются.
        assert_eq!(
            percent_encode_component("a@b/c:d;e#f?g"),
            "a%40b%2Fc%3Ad%3Be%23f%3Fg"
        );
        // `%` сам становится `%25`, иначе двойное декодирование сломало бы URL.
        assert_eq!(percent_encode_component("50%"), "50%25");
        assert_eq!(percent_encode_component("user name"), "user%20name");
        // Не-ASCII кодируется побайтно (UTF-8): «пароль» → %D0%BF...
        assert_eq!(
            percent_encode_component("пароль"),
            "%D0%BF%D0%B0%D1%80%D0%BE%D0%BB%D1%8C"
        );
        assert_eq!(percent_encode_component(""), "");
    }

    #[test]
    fn redact_url_userinfo_replaces_credentials() {
        assert_eq!(
            redact_url_userinfo("mount failed: //user:secret@host/share"),
            "mount failed: //***@host/share"
        );
        // Userinfo без пароля тоже убираем.
        assert_eq!(redact_url_userinfo("smb://user@host/"), "smb://***@host/");
        // URL без userinfo не трогаем.
        assert_eq!(
            redact_url_userinfo("path //host/share/file"),
            "path //host/share/file"
        );
        // Несколько URL в одном stderr — каждый чистится.
        assert_eq!(
            redact_url_userinfo("first //a:p@h1/x\nsecond //b:p@h2"),
            "first //***@h1/x\nsecond //***@h2"
        );
        // `@` после `/` — уже не userinfo.
        assert_eq!(redact_url_userinfo("//host/sh@re"), "//host/sh@re");
    }
}
