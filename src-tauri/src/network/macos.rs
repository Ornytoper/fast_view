//! Сетевые ресурсы на macOS: SMB через встроенные `dns-sd`, `smbutil`
//! и `mount_smbfs`. Поддерживается только SMB (остальные схемы на macOS
//! требуют NetFS/FFI, их пока нет).

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use url::Url;

use super::backend::NetworkBackend;
use super::parse;
use super::process;
use super::types::{
    DiscoveredService, MountHandle, MountOptions, NetworkCredentials, NetworkShare,
};
use super::uri::{percent_encode_component, redact_url_userinfo};

const BROWSE_TIMEOUT: Duration = Duration::from_secs(3);
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(2);
const VIEW_TIMEOUT: Duration = Duration::from_secs(20);
const MOUNT_TIMEOUT: Duration = Duration::from_secs(30);
const UNMOUNT_TIMEOUT: Duration = Duration::from_secs(10);

/// Экземпляров в списке сети больше не показываем и не резолвим.
const MAX_DISCOVERED: usize = 16;

pub struct MacosBackend;

impl NetworkBackend for MacosBackend {
    fn name(&self) -> &'static str {
        "macos"
    }

    fn schemes(&self) -> &[&str] {
        &["smb", "nfs", "webdav", "davs"]
    }

    fn mount(
        &self,
        url: &Url,
        creds: NetworkCredentials,
        options: MountOptions,
    ) -> Result<MountHandle, String> {
        // Шара, уже подключённая Finder-ом (или нами), второй раз не
        // монтируется: переиспользуем её точку — иначе плодим SMB-сессии.
        if url.scheme() == "smb"
            && let Some(point) = find_existing_smb_mount(url)
        {
            return Ok(MountHandle {
                id: hash(url.as_str()),
                url: url.to_string(),
                mount_point: point,
                backend: "macos".into(),
            });
        }

        let plan = match url.scheme() {
            "smb" => smb_mount_plan(url, &creds, options.read_only)?,
            "nfs" => nfs_mount_plan(url, options.read_only)?,
            "webdav" | "davs" => webdav_mount_plan(url, &creds, options.read_only)?,
            "afp" => {
                return Err("AFP убран из современных версий macOS — используйте SMB".into());
            }
            other => return Err(format!("нет обработчика схемы {other}")),
        };

        match plan {
            // Наша шара уже смонтирована — просто открываем её.
            MountPlan::AlreadyMounted { dir } => Ok(handle(url, dir)),
            MountPlan::Command { mut cmd, dir } => {
                fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let dir_string = dir.to_string_lossy().into_owned();
                cmd.arg(&dir_string);

                let run = run_tool_cmd(&mut cmd, MOUNT_TIMEOUT)?;
                if run.timed_out || !run.output.status.success() {
                    let _ = fs::remove_dir(&dir);
                    let stderr = String::from_utf8_lossy(&run.output.stderr)
                        .trim()
                        .to_string();
                    return Err(if stderr.is_empty() {
                        "монтирование завершилось с ошибкой".into()
                    } else {
                        // Утилита могла эхо-нуть URL монтирования с паролем.
                        redact_stderr(&stderr, &creds)
                    });
                }
                Ok(handle(url, dir))
            }
        }
    }

    fn unmount(&self, handle: &MountHandle) -> Result<(), String> {
        // Чужое монтирование (Finder) не отключаем — только своё.
        let ours = handle.mount_point.starts_with(mounts_dir());
        if !ours {
            return Ok(());
        }
        let point = handle.mount_point.to_string_lossy().into_owned();
        let run = run_tool(&UMOUNT, &[&point], UNMOUNT_TIMEOUT)?;
        if run.timed_out || !run.output.status.success() {
            // Иногда umount отказывается, а diskutil справляется.
            let fallback = run_tool(&DISKUTIL, &["unmount", &point], UNMOUNT_TIMEOUT)?;
            if fallback.timed_out || !fallback.output.status.success() {
                let stderr = String::from_utf8_lossy(&run.output.stderr)
                    .trim()
                    .to_string();
                return Err(if stderr.is_empty() {
                    format!("не удалось отключить {}", handle.mount_point.display())
                } else {
                    format!("umount: {stderr}")
                });
            }
        }

        // Каталог-точка монтирования больше не нужен; если он не пуст —
        // значит, размонтирование не произошло, и удалять его нельзя.
        let _ = fs::remove_dir(&handle.mount_point);
        Ok(())
    }

    fn list_shares(
        &self,
        url: &Url,
        creds: &NetworkCredentials,
    ) -> Result<Vec<NetworkShare>, String> {
        let host = url.host_str().ok_or_else(|| "URL без хоста".to_string())?;
        let target = view_url(host, creds);

        let mut args: Vec<&str> = vec!["view"];
        if creds.password.as_deref().unwrap_or("").is_empty() {
            // Без пароля не даём smbutil открыть интерактивное приглашение:
            // stdin закрыт, и оно лишь съест таймаут.
            args.push("-N");
        }
        args.push(&target);

        let run = run_tool(&SMBUTIL, &args, VIEW_TIMEOUT)?;
        if run.timed_out {
            return Err("smbutil не ответил за 20 секунд".into());
        }
        if !run.output.status.success() {
            let stderr = String::from_utf8_lossy(&run.output.stderr)
                .trim()
                .to_string();
            return Err(if stderr.is_empty() {
                "smbutil view failed".into()
            } else {
                // smbutil мог эхо-нуть целевой URL с учётными данными.
                format!("smbutil: {}", redact_stderr(&stderr, creds))
            });
        }

        let shares = parse::smbutil_shares(&String::from_utf8_lossy(&run.output.stdout));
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
        let run = run_tool(&DNS_SD, &["-B", "_smb._tcp", "local."], BROWSE_TIMEOUT)?;
        let instances = parse::dns_sd_instances(&String::from_utf8_lossy(&run.output.stdout));
        if instances.is_empty() {
            return Ok(Vec::new());
        }

        // Резолвим SRV-записи параллельно: последовательные вызовы dns-sd
        // по 2 секунды каждый сделали бы диалог слишком медленным.
        let mut services: Vec<DiscoveredService> = std::thread::scope(|scope| {
            let handles: Vec<_> = instances
                .iter()
                .take(MAX_DISCOVERED)
                .map(|instance| scope.spawn(move || resolve_instance(instance)))
                .collect();
            handles
                .into_iter()
                .filter_map(|handle| handle.join().ok().flatten())
                .collect()
        });
        services.sort_by_key(|service| service.name.to_lowercase());
        services.dedup_by(|a, b| a.url.eq_ignore_ascii_case(&b.url));
        Ok(services)
    }
}

fn resolve_instance(instance: &str) -> Option<DiscoveredService> {
    let run = run_tool(
        &DNS_SD,
        &["-L", instance, "_smb._tcp", "local."],
        RESOLVE_TIMEOUT,
    )
    .ok()?;
    let (host, port) = parse::dns_sd_reached_host(&String::from_utf8_lossy(&run.output.stdout))
        .unwrap_or_else(|| (host_from_instance(instance), None));

    let url = match port {
        Some(port) if port != 445 => format!("smb://{host}:{port}/"),
        _ => format!("smb://{host}/"),
    };
    // normalize отбрасывает имена с пробелами и невалидные хосты.
    let url = super::uri::normalize(&url).ok()?;

    Some(DiscoveredService {
        name: instance.to_string(),
        scheme: "smb".into(),
        url: url.to_string(),
    })
}

fn host_from_instance(instance: &str) -> String {
    let name = instance.trim().trim_end_matches('.');
    if name.to_ascii_lowercase().ends_with(".local") {
        name.to_string()
    } else {
        format!("{name}.local")
    }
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

/// `//[domain;][user[:password]@]server` — формат smbutil/mount_smbfs.
/// Без пользователя — гостевой вход `GUEST:@`, как его делает Finder:
/// mount_smbfs без имени пробует логин пользователя macOS и падает
/// на гостевых шарах.
///
/// Компоненты (домен/логин/пароль) percent-кодируются: сырые `@ / : ;`
/// иначе перестроили бы authority, и подключение ушло бы на чужой хост
/// с кредами пользователя. Разделители `;`, `:` и `@` остаются
/// структурными. mount_smbfs/smbutil парсят URL и декодируют
/// percent-encoding (пароль в URL — известный компромисс, ADR §7).
fn auth_prefix(creds: &NetworkCredentials) -> String {
    let Some(user) = creds.username.as_deref().filter(|user| !user.is_empty()) else {
        return "GUEST:@".into();
    };
    let mut prefix = String::new();
    if let Some(domain) = creds.domain.as_deref().filter(|domain| !domain.is_empty()) {
        prefix.push_str(&percent_encode_component(domain));
        prefix.push(';');
    }
    prefix.push_str(&percent_encode_component(user));
    if let Some(password) = creds
        .password
        .as_deref()
        .filter(|password| !password.is_empty())
    {
        prefix.push(':');
        prefix.push_str(&percent_encode_component(password));
    }
    prefix.push('@');
    prefix
}

fn view_url(host: &str, creds: &NetworkCredentials) -> String {
    format!("//{}{host}", auth_prefix(creds))
}

fn mount_url(host: &str, share: &str, creds: &NetworkCredentials) -> String {
    let encoded = utf8_percent_encode(share, NON_ALPHANUMERIC);
    format!("//{}{host}/{encoded}", auth_prefix(creds))
}

/// План монтирования: команда или «наша шара уже смонтирована».
enum MountPlan {
    Command { cmd: Command, dir: PathBuf },
    AlreadyMounted { dir: PathBuf },
}

fn smb_mount_plan(
    url: &Url,
    creds: &NetworkCredentials,
    read_only: bool,
) -> Result<MountPlan, String> {
    let host = url.host_str().ok_or_else(|| "URL без хоста".to_string())?;
    let share = share_name(url).ok_or_else(|| "выберите шару на сервере".to_string())?;

    // Пользователь входит в ключ: одна шара под разными логинами —
    // это разные точки монтирования.
    let key = format!(
        "{}|{}|{}",
        url.as_str(),
        creds.username.as_deref().unwrap_or(""),
        creds.domain.as_deref().unwrap_or("")
    );
    let dir = mounts_dir().join(hash(&key));
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    // Уже смонтированная нами шара: повторно mount_smbfs не запускаем.
    let mounted = fs::read_dir(&dir)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false);
    if mounted {
        return Ok(MountPlan::AlreadyMounted { dir });
    }

    // Внимание: `mount_smbfs` принимает пароль только в URL/argv, поэтому
    // он попадает в список процессов на время вызова (ограничение
    // mount_smbfs; NetFS/FFI пока не подключены).
    let source = mount_url(host, &share, creds);
    let mut cmd = Command::new(tool(&MOUNT_SMBFS));
    if creds.password.as_deref().unwrap_or("").is_empty() {
        // Без пароля не ждём интерактивного приглашения (stdin закрыт).
        cmd.arg("-N");
    }
    if read_only {
        cmd.arg("-r");
    }
    cmd.arg(&source);
    Ok(MountPlan::Command { cmd, dir })
}

fn nfs_mount_plan(url: &Url, read_only: bool) -> Result<MountPlan, String> {
    let host = url.host_str().ok_or_else(|| "URL без хоста".to_string())?;
    let export = url.path();
    if export.is_empty() || export == "/" {
        return Err("укажите экспорт: nfs://server/export".into());
    }
    let mut cmd = Command::new(tool(&MOUNT_NFS));
    if read_only {
        cmd.arg("-o").arg("ro");
    }
    cmd.arg(format!("{host}:{export}"));
    Ok(MountPlan::Command {
        cmd,
        dir: fresh_mount_point(&first_path_segment(url)),
    })
}

fn webdav_mount_plan(
    url: &Url,
    creds: &NetworkCredentials,
    read_only: bool,
) -> Result<MountPlan, String> {
    let scheme = if url.scheme() == "davs" {
        "https"
    } else {
        "http"
    };
    let host = url.host_str().ok_or_else(|| "URL без хоста".to_string())?;
    let port = url
        .port()
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    let path = url.path();

    // https://user:password@host/path — иначе mount_webdav запрашивает
    // пароль через /dev/tty и висит. Компоненты userinfo percent-кодируются:
    // сырые `@ / :` в пароле иначе перестроили бы authority URL.
    // mount_webdav парсит URL и декодирует percent-encoding.
    let mut target = format!("{scheme}://");
    let user = creds.username.as_deref().filter(|user| !user.is_empty());
    let password = creds
        .password
        .as_deref()
        .filter(|password| !password.is_empty());
    if let Some(user) = user {
        target.push_str(&percent_encode_component(user));
        if let Some(password) = password {
            target.push(':');
            target.push_str(&percent_encode_component(password));
        }
        target.push('@');
    }
    target.push_str(&format!("{host}{port}{path}"));

    let mut cmd = Command::new(tool(&MOUNT_WEBDAV));
    if read_only {
        cmd.arg("-r");
    }
    cmd.arg(&target);
    Ok(MountPlan::Command {
        cmd,
        dir: fresh_mount_point(&first_path_segment(url)),
    })
}

/// Свободная точка монтирования в кэше fastview (/Volumes принадлежит root).
fn fresh_mount_point(name: &str) -> PathBuf {
    let base = mounts_dir().join("volumes");
    let safe: String = name
        .chars()
        .map(|ch| if ch == '/' || ch == ':' { '_' } else { ch })
        .collect();
    let mut candidate = base.join(&safe);
    let mut index = 1;
    while candidate.exists() {
        candidate = base.join(format!("{safe} ({index})"));
        index += 1;
    }
    candidate
}

fn first_path_segment(url: &Url) -> String {
    let segment = url
        .path()
        .trim_start_matches('/')
        .split('/')
        .next()
        .unwrap_or("");
    percent_decode_str(segment).decode_utf8_lossy().into_owned()
}

fn mounts_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("fastview")
        .join("mounts")
}

/// Шара уже смонтирована Finder-ом? Парсим `mount` и ищем smbfs-строку
/// с теми же шарой и сервером (сервер в выводе может быть Bonjour-именем
/// вида `host._smb._tcp.local`).
fn find_existing_smb_mount(url: &Url) -> Option<PathBuf> {
    let share = share_name(url)?.to_ascii_lowercase();
    let host = url
        .host_str()?
        .to_ascii_lowercase()
        .trim_end_matches("._smb._tcp.local")
        .to_string();

    let run = run_tool(&MOUNT, &[], Duration::from_secs(5)).ok()?;
    if run.timed_out {
        return None;
    }
    let text = String::from_utf8_lossy(&run.output.stdout);
    for line in text.lines() {
        if !line.contains("smbfs") {
            continue;
        }
        let Some((device, rest)) = line.split_once(" on ") else {
            continue;
        };
        let Some(point) = rest.split(" (").next() else {
            continue;
        };
        let device = device.trim_start_matches("//");
        let Some((device_auth, device_share)) = device.split_once('/') else {
            continue;
        };
        let device_share = percent_decode_str(device_share)
            .decode_utf8_lossy()
            .to_ascii_lowercase();
        let device_host = device_auth
            .split('@')
            .next_back()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .trim_end_matches("._smb._tcp.local")
            .to_string();
        if device_share == share && (device_host == host || host.starts_with(&device_host)) {
            return Some(PathBuf::from(point.trim().to_string()));
        }
    }
    None
}

fn handle(url: &Url, dir: PathBuf) -> MountHandle {
    MountHandle {
        id: hash(url.as_str()),
        url: url.to_string(),
        mount_point: dir,
        backend: "macos".into(),
    }
}

fn hash(value: &str) -> String {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Убирает секреты из stderr системных утилит: mount_smbfs/smbutil могут
/// эхо-нуть URL с учётными данными, а stderr уходит прямо в UI. По образцу
/// gvfs::redact_stderr (замена пароля) плюс userinfo в URL
/// (`//user:pass@host` → `//***@host`).
fn redact_stderr(text: &str, creds: &NetworkCredentials) -> String {
    let mut out = text.to_string();
    if let Some(password) = creds
        .password
        .as_deref()
        .filter(|password| !password.is_empty())
    {
        out = out.replace(password, "***");
    }
    redact_url_userinfo(&out)
}

/// Системные утилиты лежат в /usr/bin и /sbin: GUI-приложение не всегда
/// получает их через PATH, поэтому пробуем абсолютный путь первым.
fn tool(candidates: &[&'static str]) -> &'static str {
    candidates
        .iter()
        .copied()
        .find(|candidate| !candidate.starts_with('/') || std::path::Path::new(candidate).is_file())
        .unwrap_or(candidates[0])
}

fn run_tool(
    programs: &[&'static str],
    args: &[&str],
    timeout: Duration,
) -> Result<process::CommandRun, String> {
    let mut cmd = Command::new(tool(programs));
    cmd.args(args);
    run_tool_cmd(&mut cmd, timeout)
}

fn run_tool_cmd(cmd: &mut Command, timeout: Duration) -> Result<process::CommandRun, String> {
    process::run(cmd, timeout)
}

const DNS_SD: [&str; 2] = ["/usr/bin/dns-sd", "dns-sd"];
const SMBUTIL: [&str; 2] = ["/usr/bin/smbutil", "smbutil"];
const MOUNT_SMBFS: [&str; 2] = ["/sbin/mount_smbfs", "mount_smbfs"];
const MOUNT_NFS: [&str; 2] = ["/sbin/mount_nfs", "mount_nfs"];
const MOUNT_WEBDAV: [&str; 2] = ["/sbin/mount_webdav", "mount_webdav"];
const UMOUNT: [&str; 2] = ["/sbin/umount", "umount"];
const DISKUTIL: [&str; 2] = ["/usr/sbin/diskutil", "diskutil"];
const MOUNT: [&str; 2] = ["/sbin/mount", "mount"];
