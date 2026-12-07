use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use url::Url;

use super::backend::NetworkBackend;
use super::types::{
    DiscoveredService, MountHandle, MountOptions, NetworkCredentials, NetworkShare,
};
use super::uri::{gvfs_base, percent_encode_component, possible_mount_points};

/// Монтирование не должно висеть вечно: если gvfs просит пароль
/// интерактивно (D-Bus-диалог), gio может заблокироваться навсегда.
const MOUNT_TIMEOUT: Duration = Duration::from_secs(30);
/// Браузинг шары сервера тоже ограничен по времени.
const BROWSE_TIMEOUT: Duration = Duration::from_secs(20);
/// Точка монтирования появляется в FUSE не мгновенно после `gio mount`.
const MOUNT_POINT_TIMEOUT: Duration = Duration::from_secs(15);
/// Обнаружение через GVfs: список узлов и их target-uri.
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(10);
/// Отключение тоже не должно висеть вечно: зависший gio вешает команду
/// отключения и очистку whitelist.
const UNMOUNT_TIMEOUT: Duration = Duration::from_secs(10);
/// Больше узлов в списке «доступно в сети» не показываем.
const MAX_DISCOVERED: usize = 64;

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

        let output = run_gio_command(&mut cmd, &creds, MOUNT_TIMEOUT)?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "gio mount failed: {}",
                redact_stderr(stderr.trim(), &creds)
            ));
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
        // Пропускаем через тот же механизм с таймаутом, что и монтирование:
        // зависший gio не должен вешать отключение и очистку whitelist.
        let mut cmd = Command::new("gio");
        cmd.args(["mount", "-u"])
            .arg(handle.mount_point.to_string_lossy().as_ref());
        let output = run_gio_plain(&mut cmd, UNMOUNT_TIMEOUT)
            .map_err(|e| format!("gio unmount failed: {e}"))?;

        if !output.status.success() {
            // Пробуем размонтировать по URL, если по пути не получилось.
            let mut fallback = Command::new("gio");
            fallback.args(["mount", "-u"]).arg(handle.url.as_str());
            let output2 = run_gio_plain(&mut fallback, UNMOUNT_TIMEOUT)
                .map_err(|e| format!("gio unmount failed: {e}"))?;
            if !output2.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(format!("gio unmount failed: {stderr}"));
            }
        }
        Ok(())
    }

    fn list_shares(
        &self,
        url: &Url,
        creds: &NetworkCredentials,
    ) -> Result<Vec<NetworkShare>, String> {
        if !gio_available() {
            return Err("GVfs is not available: install gvfs and gio".into());
        }

        // Браузинг: монтируем корень сервера (smb://server/), затем читаем
        // его каталог — каждая запись там это шара. Учётные данные нужны
        // уже на этом шаге: иначе сервер с паролем не отдаст список шар.
        let server = super::uri::server_url(url)?;
        let mut mount_error: Option<String> = None;
        let mut mount_cmd = Command::new("gio");
        mount_cmd.arg("mount").arg(server.as_str());
        if let Ok(output) = run_gio_command(&mut mount_cmd, creds, BROWSE_TIMEOUT)
            && !output.status.success()
        {
            mount_error = Some(redact_stderr(
                String::from_utf8_lossy(&output.stderr).trim(),
                creds,
            ));
        }

        // Список шар: полный URI на каждую (-u) вместе со скрытыми (-h).
        // Вывод забирает run_gio_plain: приглашения здесь уже не нужны.
        let mut list_cmd = Command::new("gio");
        list_cmd.args(["list", "-h", "-u"]).arg(server.as_str());
        let output = match run_gio_plain(&mut list_cmd, BROWSE_TIMEOUT) {
            Ok(output) if output.status.success() => output,
            Ok(output) => {
                let stderr = redact_stderr(String::from_utf8_lossy(&output.stderr).trim(), creds);
                unmount_root_best_effort(&server);
                return Err(mount_error.unwrap_or_else(|| {
                    if stderr.is_empty() {
                        "gio list failed".into()
                    } else {
                        format!("gio list failed: {stderr}")
                    }
                }));
            }
            Err(error) => {
                unmount_root_best_effort(&server);
                return Err(mount_error.unwrap_or(error));
            }
        };

        // Корневой маунт нужен только на время браузинга: снимаем его
        // best-effort, иначе gvfs держит его до конца сессии. Ошибку
        // игнорируем — список шар уже получен.
        unmount_root_best_effort(&server);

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

    fn discover(&self) -> Result<Vec<DiscoveredService>, String> {
        discover_services()
    }
}

/// Обнаружение компьютеров в текущей сети через GVfs: `network:///`
/// показывает те же узлы, что и Nautilus (Avahi/DNS-SD и WSDD).
fn discover_services() -> Result<Vec<DiscoveredService>, String> {
    if !gio_available() {
        return Ok(Vec::new());
    }

    // Сначала — дочерние узлы network:///. С `-u` получаем готовые URI,
    // их можно передать в `gio info` без ручного percent-кодирования.
    let mut list_cmd = Command::new("gio");
    list_cmd.args(["list", "-hu", "network:///"]);
    let listing = run_gio_plain(&mut list_cmd, DISCOVERY_TIMEOUT)?;
    if !listing.status.success() {
        return Ok(Vec::new());
    }

    let uris: Vec<String> = String::from_utf8_lossy(&listing.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("network:///"))
        .take(MAX_DISCOVERED)
        .map(str::to_string)
        .collect();
    if uris.is_empty() {
        return Ok(Vec::new());
    }

    // Затем — отображаемое имя и целевой URI (smb://host/) каждого узла.
    // Один процесс на весь список: `gio info` принимает несколько адресов.
    let mut info_cmd = Command::new("gio");
    info_cmd.args(["info", "-a", "standard::display-name,standard::target-uri"]);
    info_cmd.args(&uris);
    let info = run_gio_plain(&mut info_cmd, DISCOVERY_TIMEOUT)?;

    // Ненулевой код из-за одного устаревшего узла не должен скрывать
    // остальные: валидные блоки всё равно попадают в stdout.
    Ok(parse_network_info(&String::from_utf8_lossy(&info.stdout)))
}

/// Разбирает вывод `gio info -a standard::display-name,standard::target-uri`.
/// Ключи атрибутов не локализуются, поэтому парсер не зависит от языка.
fn parse_network_info(text: &str) -> Vec<DiscoveredService> {
    let mut services = Vec::new();
    let mut display: Option<String> = None;

    for line in text.lines() {
        let line = line.trim();

        // Новый блок `gio info` — имя из предыдущего блока не переносим.
        if line.starts_with("uri:") {
            display = None;
            continue;
        }

        if let Some(value) = line.strip_prefix("standard::display-name:") {
            let value = value.trim();
            if !value.is_empty() {
                display = Some(value.to_string());
            }
            continue;
        }

        let Some(value) = line.strip_prefix("standard::target-uri:") else {
            continue;
        };
        // Целевой URI — единственный источник истины: узел без
        // поддерживаемой схемы (http, printer и т.п.) пропускаем.
        let Ok(url) = super::uri::normalize(value.trim()) else {
            continue;
        };
        let name = display
            .take()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| url.host_str().unwrap_or("network").to_string());

        services.push(DiscoveredService {
            name,
            scheme: url.scheme().to_string(),
            url: url.to_string(),
        });
        if services.len() >= MAX_DISCOVERED {
            break;
        }
    }

    services
}

fn gio_available() -> bool {
    let mut command = Command::new("gio");
    command.arg("version");
    command.stdin(Stdio::null());
    command.stdout(Stdio::null());
    command.stderr(Stdio::null());
    super::process::run(&mut command, Duration::from_secs(5))
        .ok()
        .is_some_and(|run| !run.timed_out && run.output.status.success())
}

/// Убирает пароль из текста ошибки/stderr, чтобы он не попал в UI и логи.
fn redact_stderr(text: &str, creds: &NetworkCredentials) -> String {
    let Some(password) = creds
        .password
        .as_deref()
        .filter(|password| !password.is_empty())
    else {
        return text.to_string();
    };
    text.replace(password, "***")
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
/// Компоненты percent-кодируются (всё, кроме unreserved): сырые `@ / ; : # % ?`
/// иначе перестроили бы authority, и gio подключился бы к чужому хосту с
/// кредами пользователя. gio/GIO разбирает URI по RFC 3986 и декодирует
/// userinfo, поэтому `;` остаётся структурным разделителем, а закодированный
/// `;` внутри домена декодируется обратно.
fn build_mount_url(url: &Url, creds: &NetworkCredentials) -> String {
    let scheme = url.scheme();
    let host = url.host_str().unwrap_or("unknown");
    let port = url
        .port()
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    let user = creds.username.as_deref().filter(|u| !u.is_empty());
    let domain = creds.domain.as_deref().filter(|d| !d.is_empty());
    let path = url.path();

    let auth = match (domain, user) {
        (Some(domain), Some(user)) => format!(
            "{};{}@",
            percent_encode_component(domain),
            percent_encode_component(user)
        ),
        (None, Some(user)) => format!("{}@", percent_encode_component(user)),
        _ => String::new(),
    };

    format!("{scheme}://{auth}{host}{port}{path}")
}

/// Снимает корневой маунт сервера после браузинга best-effort: ошибка
/// намеренно игнорируется, чтобы очистка не ломала уже полученный список.
fn unmount_root_best_effort(server: &Url) {
    let mut cmd = Command::new("gio");
    cmd.args(["mount", "-u"]).arg(server.as_str());
    let _ = run_gio_plain(&mut cmd, BROWSE_TIMEOUT);
}

/// Запускает gio-команду с таймаутом, не читая stdin и не отнимая stdout:
/// нужен там, где ответ на приглашения не требуется (обнаружение, список
/// шар), а вывод команды — сама полезная нагрузка.
fn run_gio_plain(cmd: &mut Command, timeout: Duration) -> Result<std::process::Output, String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("gio failed: {e}"))?;

    let started = Instant::now();
    loop {
        match child.try_wait().map_err(|e| format!("gio failed: {e}"))? {
            Some(_) => break,
            None if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "gio did not finish in {} seconds",
                    timeout.as_secs()
                ));
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }

    child
        .wait_with_output()
        .map_err(|e| format!("gio failed: {e}"))
}

/// Запускает gio-команду с таймаутом и отвечает на приглашения в stdout.
///
/// gio tool запрашивает учётные данные через `prompt_for`, читая строки из
/// stdin и печатая маркеры-приглашения `User:`, `Domain:`, `Password:`
/// (эти слова не локализуются, см. gio-tool-mount.c). Ридер-поток следит
/// за потоком stdout и отвечает нужным значением на каждое приглашение.
fn run_gio_command(
    cmd: &mut Command,
    creds: &NetworkCredentials,
    timeout: Duration,
) -> Result<std::process::Output, String> {
    let password = creds.password.clone().filter(|p| !p.is_empty());
    if password.is_none() {
        // Отвечать на приглашения нечем: обычный запуск, не отнимая stdout
        // у вызывающей стороны (list_shares читает из него список шар).
        return run_gio_plain(cmd, timeout);
    }

    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("gio failed: {e}"))?;

    // Ридер-поток: сканирует stdout gio и отвечает на приглашения.
    let reader = child.stdout.take().map(|stdout| {
        let stdin = child.stdin.take();
        let user = creds.username.clone().unwrap_or_default();
        let domain = creds.domain.clone().unwrap_or_default();
        let password = password.clone().unwrap_or_default();
        std::thread::spawn(move || {
            answer_gio_prompts(stdout, stdin, &user, &domain, &password);
        })
    });

    let started = std::time::Instant::now();
    let mut timed_out = false;
    loop {
        match child.try_wait().map_err(|e| format!("gio failed: {e}"))? {
            Some(_) => break,
            None if started.elapsed() >= timeout => {
                timed_out = true;
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }

    let output = child
        .wait_with_output()
        .map_err(|e| format!("gio failed: {e}"))?;
    // Ридер может остаться висеть до закрытия stdout — не даём ему пережить
    // дедлайн: kill уже сделал pipe EOF, поток завершится сам.
    if timed_out {
        if let Some(handle) = reader {
            let _ = handle.join();
        }
        return Err(format!(
            "gio did not finish in {} seconds (wrong credentials or interactive prompt?)",
            timeout.as_secs()
        ));
    }
    let _ = reader;
    Ok(output)
}

/// Отвечает на приглашения gio в stdout: появление маркера `\nUser`,
/// `\nDomain` или `\nPassword` (строки-приглашения не локализуются) —
/// пишем соответствующее значение в stdin. Приглашения печатаются без
/// перевода строки ("Password: "), поэтому читаем побайтово.
/// Пустое значение в ответ заставляет gio прервать монтирование, поэтому
/// отвечаем только когда значение есть.
fn answer_gio_prompts(
    stdout: std::process::ChildStdout,
    stdin: Option<std::process::ChildStdin>,
    user: &str,
    domain: &str,
    password: &str,
) {
    use std::io::{Read, Write};

    let mut stdin = match stdin {
        Some(stdin) => stdin,
        None => return, // без учётных данных gio прервётся сам на первом приглашении
    };

    let mut answered_user = false;
    let mut answered_domain = false;
    let mut answered_password = false;
    // Окно последних байт вывода: маркер ищем на границе перевода строки.
    let mut window = String::new();

    let mut answer = |answered: &mut bool, marker: &str, value: &str, window: &str| {
        if *answered || value.is_empty() {
            return false;
        }
        let preceded = window.len() == marker.len()
            || window
                .strip_suffix(marker)
                .is_some_and(|prefix| prefix.ends_with('\n'));
        if preceded {
            *answered = true;
            let _ = stdin.write_all(value.as_bytes());
            let _ = stdin.write_all(b"\n");
            let _ = stdin.flush();
        }
        preceded
    };

    let mut byte = [0u8; 1];
    let mut stdout = stdout;
    loop {
        match stdout.read(&mut byte) {
            Ok(0) | Err(_) => return, // stdout закрыт — gio закончил
            Ok(_) => {}
        }
        let ch = byte[0] as char;
        if ch.is_ascii() {
            window.push(ch);
        } else {
            // Небезопасная для char последовательность — сбрасываем окно,
            // маркеры ASCII и так не пересекут границу.
            window.clear();
            continue;
        }
        if window.len() > 64 {
            let cut = window.len() - 64;
            window.drain(..cut);
        }

        // Приглашения идут в порядке User → Domain → Password, но проверяем
        // все три независимо: пустой логин не должен блокировать ответ на
        // Domain/Password.
        if !answered_user {
            answered_user = answer(&mut answered_user, "User", user, &window);
        }
        if !answered_domain {
            answered_domain = answer(&mut answered_domain, "Domain", domain, &window);
        }
        if !answered_password {
            answered_password = answer(&mut answered_password, "Password", password, &window);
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

/// Резервный поиск по каталогу gvfs: точное совпадение хоста в имени
/// gvfs-маунта. `contains` здесь недопустим: подстрока хоста («file»)
/// сматчилась бы на чужой маунт («fileserver…»), и в whitelist попал бы
/// каталог чужого ресурса.
fn find_mount_point_by_host(host: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(gvfs_base()).ok()?;
    entries.flatten().map(|entry| entry.path()).find(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| gvfs_host_matches(name, host))
    })
}

/// Проверяет, что в имени gvfs-маунта (`type:key=value,key=value`, ключи
/// отсортированы — см. `uri::gvfs_mount_name`) ключ `server=` (smb) или
/// `host=` (остальные бэкенды) точно равен хосту, а не содержит его как
/// подстроку. Значения percent-экранированы, поэтому сравниваем и как есть,
/// и декодированными; регистр хоста не важен.
fn gvfs_host_matches(name: &str, host: &str) -> bool {
    let Some((_, keys)) = name.split_once(':') else {
        return false;
    };
    keys.split(',')
        .filter_map(|pair| {
            pair.strip_prefix("server=")
                .or_else(|| pair.strip_prefix("host="))
        })
        .any(|value| {
            value.eq_ignore_ascii_case(host) || percent_decode(value).eq_ignore_ascii_case(host)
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
    fn mount_url_keeps_non_default_port() {
        let url = Url::parse("smb://server:1445/share").unwrap();
        let built = build_mount_url(&url, &NetworkCredentials::default());
        assert_eq!(built, "smb://server:1445/share");
    }

    #[test]
    fn mount_url_percent_encodes_auth_components() {
        // Сырые `@ / ;` в логине/домене не должны перестраивать authority:
        // компонент кодируется, структурный `;` между доменом и user — нет.
        let url = Url::parse("smb://server/share").unwrap();
        let creds = NetworkCredentials {
            username: Some("u@ser name".into()),
            domain: Some("do/main".into()),
            password: None,
        };
        let built = build_mount_url(&url, &creds);
        assert_eq!(built, "smb://do%2Fmain;u%40ser%20name@server/share");
    }

    #[test]
    fn mount_url_percent_encodes_percent_sign() {
        let url = Url::parse("smb://server/share").unwrap();
        let creds = NetworkCredentials {
            username: Some("50%".into()),
            domain: None,
            password: None,
        };
        let built = build_mount_url(&url, &creds);
        assert_eq!(built, "smb://50%25@server/share");
    }

    #[test]
    fn mount_point_host_match_is_exact_not_substring() {
        // Точное совпадение по ключу `server=`/`host=`, а не `contains`:
        // подстрока хоста не должна матчиться на чужой маунт.
        assert!(gvfs_host_matches(
            "smb-share:server=fileserver,share=docs",
            "fileserver"
        ));
        assert!(
            !gvfs_host_matches("smb-share:server=fileserver,share=docs", "file"),
            "подстрока хоста «file» не должна матчиться"
        );
        // Ключи gvfs-имени отсортированы: `server=` может идти не первым.
        assert!(gvfs_host_matches(
            "smb-share:domain=WORK,port=445,server=fileserver,share=docs",
            "fileserver"
        ));
        // Другие бэкенды GVfs используют ключ `host=`.
        assert!(gvfs_host_matches("dav:host=web,ssl=false", "web"));
        assert!(!gvfs_host_matches("dav:host=web,ssl=false", "we"));
        // Регистр хоста не важен; percent-экранированные значения декодируются.
        assert!(gvfs_host_matches(
            "smb-share:server=FILESERVER,share=docs",
            "fileserver"
        ));
        assert!(gvfs_host_matches(
            "smb-share:server=fe80%3A%3A1,share=docs",
            "fe80::1"
        ));
        // Чужой хост и мусорные имена не матчатся.
        assert!(!gvfs_host_matches(
            "smb-share:server=other,share=docs",
            "fileserver"
        ));
        assert!(!gvfs_host_matches("smb-share", "fileserver"));
        assert!(!gvfs_host_matches("no-colon-here fileserver", "fileserver"));
    }

    #[test]
    fn parses_discovered_network_services() {
        // Реальный формат `gio info` (заголовки локализованы, ключи — нет).
        let text = "\
отображаемое имя: Keenetic-3688
uri: network:///dnssd-server-Keenetic-3688._smb._tcp
атрибуты:
  standard::display-name: Keenetic-3688
  standard::target-uri: smb://Keenetic-3688.local:445/
отображаемое имя: truenas
uri: network:///dnssd-server-truenas._smb._tcp
атрибуты:
  standard::display-name: truenas
  standard::target-uri: smb://truenas.local/
";
        let services = parse_network_info(text);
        assert_eq!(services.len(), 2);
        assert_eq!(services[0].name, "Keenetic-3688");
        assert_eq!(services[0].scheme, "smb");
        assert_eq!(services[0].url, "smb://Keenetic-3688.local:445/");
        assert_eq!(services[1].name, "truenas");
        assert_eq!(services[1].url, "smb://truenas.local/");
    }

    #[test]
    fn discovery_skips_unsupported_targets_and_falls_back_to_host() {
        let text = "\
uri: network:///printer
атрибуты:
  standard::target-uri: http://printer.local/
uri: network:///no-name
атрибуты:
  standard::target-uri: smb://fileserver.local/share
";
        let services = parse_network_info(text);
        assert_eq!(services.len(), 1, "http-узел пропущен");
        assert_eq!(services[0].name, "fileserver.local", "имя из хоста");
        assert_eq!(services[0].url, "smb://fileserver.local/share");
    }

    #[test]
    #[ignore = "требует gvfs/avahi и сеть"]
    fn discovers_available_services() {
        let services = discover_services().unwrap();
        for service in &services {
            assert!(!service.name.is_empty(), "у узла есть имя");
            assert!(
                crate::network::is_supported(&service.url),
                "поддерживаемая схема: {}",
                service.url
            );
        }
    }

    #[test]
    fn gio_available_does_not_panic() {
        // На macOS/Windows без GVfs вернёт false; на Linux с GVfs — true.
        let _ = gio_available();
    }
}
