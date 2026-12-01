use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use url::Url;

use super::backend::NetworkBackend;
use super::types::{MountHandle, MountOptions, NetworkCredentials, NetworkShare};
use super::uri::{gvfs_base, possible_mount_points};

/// Монтирование не должно висеть вечно: если gvfs просит пароль
/// интерактивно (D-Bus-диалог), gio может заблокироваться навсегда.
const MOUNT_TIMEOUT: Duration = Duration::from_secs(30);
/// Браузинг шары сервера тоже ограничен по времени.
const BROWSE_TIMEOUT: Duration = Duration::from_secs(20);
/// Точка монтирования появляется в FUSE не мгновенно после `gio mount`.
const MOUNT_POINT_TIMEOUT: Duration = Duration::from_secs(15);

pub struct GvfsBackend;

impl NetworkBackend for GvfsBackend {
    fn name(&self) -> &'static str {
        "gvfs"
    }

    fn schemes(&self) -> &[&str] {
        &[
            "smb", "sftp", "ssh", "ftp", "ftps", "webdav", "dav", "davs", "nfs", "afp",
        ]
    }

    fn mount(
        &self,
        url: &Url,
        creds: NetworkCredentials,
        options: MountOptions,
    ) -> Result<MountHandle, String> {
        if !gio_available() {
            return Err("GVfs is not available: install gvfs and gio".into());
        }

        // Собираем URL с username, но без пароля (пароль пойдёт в stdin).
        let mount_url = build_mount_url(url, &creds);

        let mut cmd = Command::new("gio");
        cmd.arg("mount");
        if options.read_only {
            cmd.arg("--read-only");
        }
        cmd.arg(&mount_url);

        let output = run_gio_command(
            &mut cmd,
            creds.password.as_deref().filter(|p| !p.is_empty()),
            MOUNT_TIMEOUT,
        )?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("gio mount failed: {}", stderr.trim()));
        }

        let mount_point = find_mount_point(url, &creds, MOUNT_POINT_TIMEOUT)?;

        Ok(MountHandle {
            id: mount_id(url),
            url: url.to_string(),
            mount_point,
            backend: self.name().to_string(),
        })
    }

    fn unmount(&self, handle: &MountHandle) -> Result<(), String> {
        let output = Command::new("gio")
            .args(["mount", "-u", handle.mount_point.to_string_lossy().as_ref()])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("gio unmount failed: {e}"))?;

        if !output.status.success() {
            // Пробуем размонтировать по URL, если по пути не получилось.
            let output2 = Command::new("gio")
                .args(["mount", "-u", handle.url.as_str()])
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("gio unmount failed: {e}"))?;
            if !output2.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(format!("gio unmount failed: {stderr}"));
            }
        }
        Ok(())
    }

    fn list_shares(&self, url: &Url) -> Result<Vec<NetworkShare>, String> {
        if !gio_available() {
            return Err("GVfs is not available: install gvfs and gio".into());
        }

        // Браузинг: монтируем корень сервера (smb://server/), затем читаем
        // его каталог — каждая запись там это шара.
        let server = super::uri::server_url(url)?;
        let mut mount_error: Option<String> = None;
        let mut mount_cmd = Command::new("gio");
        mount_cmd.arg("mount").arg(server.as_str());
        if let Ok(output) = run_gio_command(&mut mount_cmd, None, MOUNT_TIMEOUT)
            && !output.status.success()
        {
            mount_error = Some(String::from_utf8_lossy(&output.stderr).trim().into());
        }

        // Список шар: полный URI на каждую (-u) вместе со скрытыми (-h).
        let mut list_cmd = Command::new("gio");
        list_cmd.args(["list", "-h", "-u"]).arg(server.as_str());
        let output = match run_gio_command(&mut list_cmd, None, BROWSE_TIMEOUT) {
            Ok(output) if output.status.success() => output,
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                return Err(mount_error.unwrap_or_else(|| {
                    if stderr.is_empty() {
                        "gio list failed".into()
                    } else {
                        format!("gio list failed: {stderr}")
                    }
                }));
            }
            Err(error) => {
                return Err(mount_error.unwrap_or(error));
            }
        };

        let text = String::from_utf8_lossy(&output.stdout);
        let shares = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|share_url| NetworkShare {
                name: share_display_name(share_url),
                url: share_url.to_string(),
            })
            .collect::<Vec<_>>();

        // gio list на незакрытом/несуществующем может вернуть пустоту —
        // это ошибка для пользователя, а не пустой список.
        if shares.is_empty() {
            return Err("no shares found on the server".into());
        }
        Ok(shares)
    }
}

fn gio_available() -> bool {
    Command::new("gio")
        .arg("version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Человекочитаемое имя шары из её URI: последний сегмент пути.
fn share_display_name(share_url: &str) -> String {
    let segment = share_url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("");
    if segment.is_empty() {
        return share_url.to_string();
    }
    let decoded = percent_decode(segment);
    if decoded.is_empty() {
        share_url.to_string()
    } else {
        decoded
    }
}

/// Простой percent-декодер без внешних зависимостей: `%XX` → байт.
fn percent_decode(value: &str) -> String {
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
    String::from_utf8(out).unwrap_or_else(|_| value.to_string())
}

/// Встраивает username/domain в URL без пароля.
/// GVfs ожидает незакодированный разделитель `;` между доменом и пользователем,
/// поэтому собираем строку вручную, а не через `url::Url::set_username`.
fn build_mount_url(url: &Url, creds: &NetworkCredentials) -> String {
    let scheme = url.scheme();
    let host = url.host_str().unwrap_or("unknown");
    let user = creds.username.as_deref().filter(|u| !u.is_empty());
    let domain = creds.domain.as_deref().filter(|d| !d.is_empty());
    let path = url.path();

    let auth = match (domain, user) {
        (Some(domain), Some(user)) => format!("{domain};{user}@"),
        (None, Some(user)) => format!("{user}@"),
        _ => String::new(),
    };

    format!("{scheme}://{auth}{host}{path}")
}

/// Запускает gio-команду с таймаутом; пароль подаётся в stdin при запросе.
/// (У gio CLI нет опции для пароля: если gvfs откроет интерактивный D-Bus
/// диалог, stdin-подход может не сработать — тогда сработает таймаут.)
fn run_gio_command(
    cmd: &mut Command,
    password: Option<&str>,
    timeout: Duration,
) -> Result<std::process::Output, String> {
    let mut child = cmd
        .stdin(if password.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("gio failed: {e}"))?;

    if let Some(password) = password {
        // GVfs обычно запрашивает пароль через stderr/stdout.
        // Простая эвристика: пишем пароль сразу после небольшой задержки.
        // Более надёжная реализация требует pty или D-Bus.
        std::thread::sleep(Duration::from_millis(300));
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(password.as_bytes());
            let _ = stdin.write_all(b"\n");
        }
    }

    let started = std::time::Instant::now();
    loop {
        match child.try_wait().map_err(|e| format!("gio failed: {e}"))? {
            Some(_) => {
                return child
                    .wait_with_output()
                    .map_err(|e| format!("gio failed: {e}"));
            }
            None if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "gio did not finish in {} seconds (interactive password prompt?)",
                    timeout.as_secs()
                ));
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Ищет точку монтирования по предсказуемым путям GVfs. Имя каталога
/// строится из GMountSpec с учётом учётных данных (user/domain попадают
/// в имя) — см. `uri::gvfs_mount_name` и исходники GVfs. Если gvfs смонтировал
/// с другими учётными данными (кейринг, интерактивный ввод) — ищем каталог
/// gvfs, содержащий host.
fn find_mount_point(
    url: &Url,
    creds: &NetworkCredentials,
    timeout: Duration,
) -> Result<PathBuf, String> {
    let user = creds.username.as_deref().filter(|u| !u.is_empty());
    let domain = creds.domain.as_deref().filter(|d| !d.is_empty());
    let host = url.host_str().unwrap_or("unknown");

    let started = std::time::Instant::now();
    loop {
        // Точное предсказание по mount spec.
        if let Some(point) = possible_mount_points(url, domain, user)
            .into_iter()
            .find(|p| p.exists())
        {
            return Ok(point);
        }
        // Резерв: gvfs мог смонтировать с другими учётными данными —
        // ищем каталог gvfs, содержащий host.
        if let Some(point) = find_mount_point_by_host(host) {
            return Ok(point);
        }
        if started.elapsed() >= timeout {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err("mount point not found".into())
}

/// Резервный поиск по каталогу gvfs: имя каталога содержит host.
fn find_mount_point_by_host(host: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(gvfs_base()).ok()?;
    entries.flatten().map(|entry| entry.path()).find(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.contains(host))
    })
}

fn mount_id(url: &Url) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    url.as_str().hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mount_url_includes_username() {
        let url = Url::parse("smb://server/share").unwrap();
        let creds = NetworkCredentials {
            username: Some("user".into()),
            domain: Some("WORKGROUP".into()),
            password: None,
        };
        let built = build_mount_url(&url, &creds);
        assert_eq!(built, "smb://WORKGROUP;user@server/share");
    }

    #[test]
    fn gio_available_does_not_panic() {
        // На macOS/Windows без GVfs вернёт false; на Linux с GVfs — true.
        let _ = gio_available();
    }
}
