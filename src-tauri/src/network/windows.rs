//! Сетевые ресурсы на Windows: SMB через Win32 WNet и системную команду
//! `net view` для обнаружения компьютеров.
//!
//! Отдельное монтирование в букву диска не нужно: шара — это UNC-путь
//! `\\server\share`, который читается напрямую. WNet используется только
//! для явных учётных данных и перечисления шар.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use url::Url;
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_ASSIGNED, ERROR_MORE_DATA, ERROR_NOT_CONNECTED, HANDLE, NO_ERROR,
};
use windows_sys::Win32::NetworkManagement::WNet::{
    CONNECT_TEMPORARY, NETRESOURCEW, RESOURCE_GLOBALNET, RESOURCETYPE_ANY, RESOURCETYPE_DISK,
    RESOURCEUSAGE_CONTAINER, WNetAddConnection2W, WNetCancelConnection2W, WNetCloseEnum,
    WNetEnumResourceW, WNetOpenEnumW,
};

use super::backend::NetworkBackend;
use super::parse;
use super::process;
use super::types::{
    DiscoveredService, MountHandle, MountOptions, NetworkCredentials, NetworkShare,
};

const NET_VIEW_TIMEOUT: Duration = Duration::from_secs(15);

/// Сколько раз буфер перечисления может не хватать при ERROR_MORE_DATA;
/// после этого останавливаемся с тем, что собрали (деградация вместо
/// бесконечного цикла на одном и том же буфере).
const MAX_BUFFER_GROWS: u32 = 3;

/// Потолок буфера перечисления: провайдер, требующий слишком большого
/// размера, не должен получать неограниченную память.
const MAX_ENUM_BUFFER: usize = 64 * 1024 * 1024;

/// Выданные нами подключения: при отключении трогаем только их, чтобы не
/// рвать сессии, созданные пользователем вне fastview.
#[derive(Default)]
pub struct WindowsBackend {
    connections: Mutex<HashSet<String>>,
}

impl NetworkBackend for WindowsBackend {
    fn name(&self) -> &'static str {
        "windows"
    }

    fn schemes(&self) -> &[&str] {
        &["smb"]
    }

    fn mount(
        &self,
        url: &Url,
        creds: NetworkCredentials,
        _options: MountOptions,
    ) -> Result<MountHandle, String> {
        let host = url.host_str().ok_or_else(|| "URL без хоста".to_string())?;
        let share = share_name(url).ok_or_else(|| "выберите шару на сервере".to_string())?;
        let unc = format!(r"\\{host}\{share}");

        // Без явных учётных данных UNC-путь использует текущую сессию
        // Windows; WNet нужен только когда пользователь ввёл логин/пароль.
        if has_credentials(&creds) {
            win_connect(&unc, &creds)?;
            self.connections.lock().unwrap().insert(unc.clone());
        }

        Ok(MountHandle {
            id: hash(url.as_str()),
            url: url.to_string(),
            mount_point: PathBuf::from(unc),
            backend: "windows".into(),
        })
    }

    fn unmount(&self, handle: &MountHandle) -> Result<(), String> {
        let unc = handle.mount_point.to_string_lossy().into_owned();
        let ours = self.connections.lock().unwrap().remove(&unc);
        if ours {
            win_disconnect(&unc)?;
        }
        Ok(())
    }

    fn list_shares(
        &self,
        url: &Url,
        creds: &NetworkCredentials,
    ) -> Result<Vec<NetworkShare>, String> {
        let host = url.host_str().ok_or_else(|| "URL без хоста".to_string())?;

        // Для перечисления шар Windows должен быть аутентифицирован на
        // сервере; подключаем IPC$ теми же учётными данными, что ввёл
        // пользователь. Если не вышло — пробуем текущую сессию.
        let ipc = format!(r"\\{host}\IPC$");
        let mut ipc_connected = false;
        let mut connect_error = None;
        if has_credentials(creds) {
            match win_connect(&ipc, creds) {
                Ok(()) => ipc_connected = true,
                Err(error) => connect_error = Some(error),
            }
        }

        let result = enumerate_shares(host);
        if ipc_connected {
            let _ = win_disconnect(&ipc);
        }

        let shares = match result {
            Ok(shares) => shares,
            Err(error) => return Err(connect_error.unwrap_or(error)),
        };
        if shares.is_empty() {
            return Err("no shares found on the server".into());
        }

        Ok(shares
            .into_iter()
            .map(|name| NetworkShare {
                url: share_url(host, &name),
                name,
            })
            .collect())
    }

    fn discover(&self) -> Result<Vec<DiscoveredService>, String> {
        let mut cmd = Command::new(net_program());
        cmd.arg("view");
        let run = process::run(&mut cmd, NET_VIEW_TIMEOUT)?;

        // Код возврата `net view` не показателен (пустой список — тоже
        // ошибка), а вот уже напечатанные строки `\\HOST` полезны всегда.
        let hosts = parse::net_view_hosts(&String::from_utf8_lossy(&run.output.stdout));
        let mut services = Vec::new();
        for host in hosts {
            let Ok(url) = super::uri::normalize(&format!("smb://{host}/")) else {
                continue;
            };
            services.push(DiscoveredService {
                name: host,
                scheme: "smb".into(),
                url: url.to_string(),
            });
        }
        Ok(services)
    }
}

fn has_credentials(creds: &NetworkCredentials) -> bool {
    creds
        .username
        .as_deref()
        .is_some_and(|user| !user.is_empty())
        || creds
            .password
            .as_deref()
            .is_some_and(|password| !password.is_empty())
}

fn share_name(url: &Url) -> Option<String> {
    let segment = url
        .path()
        .trim_start_matches('/')
        .split('/')
        .next()
        .filter(|segment| !segment.is_empty())?;
    Some(percent_decode_str(segment).decode_utf8_lossy().into_owned())
}

fn share_url(host: &str, name: &str) -> String {
    let encoded = utf8_percent_encode(name, NON_ALPHANUMERIC);
    format!("smb://{host}/{encoded}")
}

fn hash(value: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// `net.exe` из System32 надёжнее, чем надежда на PATH GUI-приложения.
fn net_program() -> String {
    if let Some(root) = std::env::var_os("SystemRoot") {
        let path = Path::new(&root).join("System32").join("net.exe");
        if path.is_file() {
            return path.to_string_lossy().into_owned();
        }
    }
    "net".into()
}

fn wide(value: &str) -> Vec<u16> {
    OsStr::new(value)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn win_connect(remote: &str, creds: &NetworkCredentials) -> Result<(), String> {
    let remote_w = wide(remote);
    let user = match (
        creds.domain.as_deref().filter(|domain| !domain.is_empty()),
        creds.username.as_deref().filter(|user| !user.is_empty()),
    ) {
        (Some(domain), Some(user)) => Some(format!("{domain}\\{user}")),
        (_, Some(user)) => Some(user.to_string()),
        _ => None,
    };
    let user_w = user.as_deref().map(wide);
    let password = creds.password.as_deref().unwrap_or("");
    let password_w = wide(password);

    let resource = NETRESOURCEW {
        // IPC$ не является дисковой шарой: для аутентификации сервера
        // используем тип ANY.
        dwType: if remote.to_ascii_uppercase().ends_with("\\IPC$") {
            RESOURCETYPE_ANY
        } else {
            RESOURCETYPE_DISK
        },
        lpRemoteName: remote_w.as_ptr() as *mut u16,
        ..Default::default()
    };

    let result = unsafe {
        WNetAddConnection2W(
            &resource,
            if password.is_empty() {
                std::ptr::null()
            } else {
                password_w.as_ptr()
            },
            user_w
                .as_ref()
                .map_or(std::ptr::null(), |value| value.as_ptr()),
            CONNECT_TEMPORARY,
        )
    };

    if result == NO_ERROR || result == ERROR_ALREADY_ASSIGNED {
        Ok(())
    } else {
        Err(format!("не удалось подключиться к {remote} (код {result})"))
    }
}

fn win_disconnect(remote: &str) -> Result<(), String> {
    let remote_w = wide(remote);
    let result = unsafe { WNetCancelConnection2W(remote_w.as_ptr(), 0, 1) };
    if result == NO_ERROR || result == ERROR_NOT_CONNECTED {
        Ok(())
    } else {
        Err(format!("не удалось отключить {remote} (код {result})"))
    }
}

/// Перечисляет дисковые шары сервера через WNet.
///
/// `WNetOpenEnumW` с ресурсом `\\server` отдаёт именно его шары; имена и
/// комментарии приходят уже раскодированными, без локализованного текста.
fn enumerate_shares(host: &str) -> Result<Vec<String>, String> {
    let remote = format!(r"\\{host}");
    let remote_w = wide(&remote);
    let resource = NETRESOURCEW {
        dwScope: RESOURCE_GLOBALNET,
        // Для открытия контейнера сервера тип — ANY; сами шары ниже
        // запрашиваются как RESOURCETYPE_DISK.
        dwType: RESOURCETYPE_ANY,
        dwUsage: RESOURCEUSAGE_CONTAINER,
        lpRemoteName: remote_w.as_ptr() as *mut u16,
        ..Default::default()
    };

    let mut handle: HANDLE = std::ptr::null_mut();
    let result = unsafe {
        WNetOpenEnumW(
            RESOURCE_GLOBALNET,
            RESOURCETYPE_DISK,
            RESOURCEUSAGE_CONTAINER,
            &resource,
            &mut handle,
        )
    };
    if result != NO_ERROR {
        return Err(format!("не удалось перечислить шары {host} (код {result})"));
    }

    let mut names: Vec<String> = Vec::new();
    // Выравнивание под указатели: WNetEnumResourceW возвращает структуры
    // NETRESOURCEW прямо в этот буфер.
    let mut buffer = vec![0u64; 2048];
    // Сколько раз буфер ещё может не хватить: см. MAX_BUFFER_GROWS.
    let mut grows = 0;

    loop {
        let mut count: u32 = u32::MAX;
        let mut size: u32 = (buffer.len() * std::mem::size_of::<u64>()) as u32;
        let result =
            unsafe { WNetEnumResourceW(handle, &mut count, buffer.as_mut_ptr().cast(), &mut size) };
        if result != NO_ERROR && result != ERROR_MORE_DATA {
            unsafe { WNetCloseEnum(handle) };
            return Err(format!("не удалось прочитать шары {host} (код {result})"));
        }
        if count == 0 {
            break;
        }

        let entries = unsafe {
            std::slice::from_raw_parts(buffer.as_ptr().cast::<NETRESOURCEW>(), count as usize)
        };
        for entry in entries {
            let Some(path) = (unsafe { wide_string(entry.lpRemoteName) }) else {
                continue;
            };
            let share = path.rsplit('\\').next().unwrap_or("").trim();
            if share.is_empty()
                || share.ends_with('$')
                || share.eq_ignore_ascii_case("IPC$")
                || names
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(share))
            {
                continue;
            }
            names.push(share.to_string());
        }

        if result == NO_ERROR {
            break;
        }

        // ERROR_MORE_DATA: буфера не хватило на все записи, и повтор цикла
        // на том же буфере крутился бы вечно. Увеличиваем буфер по
        // возвращённому размеру (с запасом и потолком) и продолжаем
        // перечисление — оно курсоровое, позиции не теряются.
        if grows >= MAX_BUFFER_GROWS {
            break; // Деградация: список шар может быть неполным.
        }
        grows += 1;
        let required = (size as usize).min(MAX_ENUM_BUFFER);
        let next = (required * 2)
            .max(buffer.len() * std::mem::size_of::<u64>() * 2)
            .min(MAX_ENUM_BUFFER);
        buffer = vec![0u64; next.div_ceil(std::mem::size_of::<u64>())];
    }

    unsafe { WNetCloseEnum(handle) };
    Ok(names)
}

unsafe fn wide_string(ptr: *const u16) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let mut len = 0usize;
    while unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    Some(String::from_utf16_lossy(unsafe {
        std::slice::from_raw_parts(ptr, len)
    }))
}
