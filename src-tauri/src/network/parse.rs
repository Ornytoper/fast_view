//! Разбор вывода системных утилит обнаружения сети.
//!
//! Модуль не зависит от платформы и покрыт обычными тестами: сами утилиты
//! (`net view`, `dns-sd`, `smbutil`) запускаются только на своей ОС, а их
//! текстовый вывод можно проверить где угодно.

/// Компьютеры из вывода `net view` (Windows): строки, начинающиеся с `\\`.
pub fn net_view_hosts(text: &str) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();

    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("\\\\") else {
            continue;
        };
        let host = rest
            .split(['\\', ' ', '\t'])
            .next()
            .unwrap_or("")
            .trim()
            .trim_end_matches('.');
        if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
            continue;
        }
        if !hosts
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(host))
        {
            hosts.push(host.to_string());
        }
    }

    hosts
}

/// Имена экземпляров `_smb._tcp` из вывода `dns-sd -B` (macOS).
///
/// Строка добавления выглядит так:
/// `12:00:00.000  Add  3  12 local.  _smb._tcp.  Keenetic-3688`
pub fn dns_sd_instances(text: &str) -> Vec<String> {
    let mut instances: Vec<String> = Vec::new();

    for line in text.lines() {
        if !line.contains(" Add ") {
            continue;
        }
        let Some(index) = line.rfind("_smb._tcp.") else {
            continue;
        };
        let name = line[index + "_smb._tcp.".len()..]
            .trim()
            .trim_end_matches('.');
        if name.is_empty() || instances.iter().any(|existing| existing == name) {
            continue;
        }
        instances.push(name.to_string());
    }

    instances
}

/// Хост и порт из вывода `dns-sd -L`:
/// `Keenetic-3688._smb._tcp.local. can be reached at Keenetic-3688.local.:445`.
pub fn dns_sd_reached_host(text: &str) -> Option<(String, Option<u16>)> {
    let marker = "can be reached at ";
    let index = text.find(marker)?;
    let token = text[index + marker.len()..]
        .split_whitespace()
        .next()?
        .trim_end_matches(['.', ',', ';']);

    let mut host = token;
    let mut port = None;
    if let Some((before, after)) = token.rsplit_once(':')
        && !before.is_empty()
        && after.chars().all(|ch| ch.is_ascii_digit())
    {
        host = before;
        port = after.parse::<u16>().ok();
    }

    // IPv6 приходит в скобках: [fe80::1]:445.
    let host = if host.starts_with('[') && host.ends_with(']') {
        &host[1..host.len() - 1]
    } else {
        host.trim_end_matches('.')
    };
    if host.is_empty() {
        return None;
    }

    Some((host.to_string(), port))
}

/// Имена дисковых шар из вывода `smbutil view` (macOS).
///
/// Заголовок задаёт колонки; имя шары может содержать пробелы, поэтому
/// режем строку по позиции колонки `Type`, а не по пробелам.
pub fn smbutil_shares(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let header = lines.iter().position(|line| {
        let lower = line.to_ascii_lowercase();
        lower.contains("share") && lower.contains("type")
    });
    let type_column = header.and_then(|index| lines[index].find("Type"));

    let mut shares: Vec<String> = Vec::new();

    for (index, line) in lines.iter().enumerate() {
        if Some(index) == header {
            continue;
        }
        let line = line.trim_end();
        if line.trim().is_empty() || line.trim_start().starts_with('-') {
            continue;
        }

        // Байтовый индекс колонки `Type` взят из строки заголовка; в строке
        // данных с многобайтовым именем (контролируется сервером) он может
        // попасть внутрь символа. Срез по не-границе паникует (а release
        // собран с panic="abort"), поэтому при отсутствии границы
        // откатываемся на разбиение по пробелам.
        let column =
            type_column.filter(|column| line.len() > *column && line.is_char_boundary(*column));

        let mut is_disk = match column {
            Some(column) => line[column..]
                .trim_start()
                .to_ascii_lowercase()
                .starts_with("disk"),
            _ => line
                .split_whitespace()
                .nth(1)
                .is_some_and(|kind| kind.eq_ignore_ascii_case("disk")),
        };

        let mut name = match column {
            Some(column) => line[..column].trim(),
            _ => line.split_whitespace().next().unwrap_or(""),
        };

        // Имя длиннее колонки сдвигает `Type` вправо. Тогда ищем тип по
        // тексту строки, а имя берём до него. Индекс из find безопасен без
        // проверки границы: шаблон `" disk"` состоит из ASCII-байтов, а
        // многобайтовая UTF-8-последовательность не содержит ASCII-байтов.
        if !is_disk && let Some(index) = line.to_ascii_lowercase().find(" disk") {
            is_disk = true;
            name = line[..index].trim();
        }
        if !is_disk {
            continue;
        }
        let name = name.trim();
        if name.is_empty()
            || name.ends_with('$')
            || name.eq_ignore_ascii_case("IPC$")
            || shares.iter().any(|existing| existing == name)
        {
            continue;
        }
        shares.push(name.to_string());
    }

    shares
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_net_view_servers() {
        let text = "\
Серверы, доступные в сети

\\\\KEENETIC-3688
\\\\TRUENAS
\\\\keenetic-3688
Команда выполнена успешно.
";
        let hosts = net_view_hosts(text);
        assert_eq!(hosts, vec!["KEENETIC-3688", "TRUENAS"]);
    }

    #[test]
    fn parses_dns_sd_instances() {
        let text = "\
Browsing for _smb._tcp.local.
DATE: ---Tue 01 Dec 2026---
12:00:01.100  Add        3  12 local.  _smb._tcp.  Keenetic-3688
12:00:01.200  Add        3  12 local.  _smb._tcp.  truenas
12:00:01.200  Rmv        0  12 local.  _smb._tcp.  gone
";
        let instances = dns_sd_instances(text);
        assert_eq!(instances, vec!["Keenetic-3688", "truenas"]);
    }

    #[test]
    fn parses_dns_sd_resolved_host() {
        let text = "\
Lookup Keenetic-3688._smb._tcp.local.
Keenetic-3688._smb._tcp.local. can be reached at Keenetic-3688.local.:445 (interface 12)
";
        assert_eq!(
            dns_sd_reached_host(text),
            Some(("Keenetic-3688.local".into(), Some(445)))
        );
    }

    #[test]
    fn parses_dns_sd_resolved_host_without_port() {
        let text = "x can be reached at nas.local. (interface 4)";
        assert_eq!(dns_sd_reached_host(text), Some(("nas.local".into(), None)));
    }

    #[test]
    fn parses_smbutil_disk_shares() {
        let text = "\
Share                         Type    Size   Used  Comment
----------------------------------------------------------
public                        Disk    1.2 TB 400 MB
My Documents                  Disk    20 GB  1 GB
IPC$                          Pipe
print$                        Disk
";
        let shares = smbutil_shares(text);
        assert_eq!(shares, vec!["public", "My Documents"]);
    }

    #[test]
    fn smbutil_without_header_falls_back_to_tokens() {
        let text = "public Disk 1 TB\nprivate Pipe\n";
        assert_eq!(smbutil_shares(text), vec!["public"]);
    }

    #[test]
    fn smbutil_multibyte_name_shifted_column_does_not_panic() {
        // `Type` в заголовке начинается с байта 23 (`Share` + 18 пробелов).
        // Имя из 12 кириллических символов занимает 24 байта, так что
        // индекс 23 попадает внутрь последнего символа: срез по не-границе
        // паниковал бы. Ожидаем fallback на split_whitespace.
        let text = format!(
            "Share{}Type\n{}\n{}   Disk   1 GB  0 B\n",
            " ".repeat(18),
            "-".repeat(40),
            "ПриветМирМир",
        );
        assert_eq!(smbutil_shares(&text), vec!["ПриветМирМир".to_string()]);
    }

    #[test]
    fn smbutil_multibyte_name_with_aligned_column_still_parses() {
        // Граница символа совпадает с колонкой (`Share` + 17 пробелов =
        // индекс 22; 11 кириллических символов = 22 байта) — срез по
        // колонке работает как раньше, fallback не нужен.
        let text = format!(
            "Share{}Type\n{}\n{}Disk 1 GB\n",
            " ".repeat(17),
            "-".repeat(40),
            "ПриветМирМи",
        );
        assert_eq!(smbutil_shares(&text), vec!["ПриветМирМи".to_string()]);
    }
}
