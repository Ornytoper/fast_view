use std::{
    fs::File,
    io::{BufReader, Read, Write},
    path::Path,
    process::{Command, Output, Stdio},
    sync::OnceLock,
};

use serde::Serialize;

use crate::classify::extension;

pub const MAX_TABLE_ROWS: usize = 200;
pub const MAX_TABLE_COLS: usize = 50;
pub const MAX_CELL_CHARS: usize = 200;
pub const MAX_ARCHIVE_ENTRIES: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableData {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub truncated: bool,
    pub sheet: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveEntry {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveData {
    pub format: String,
    pub entries: Vec<ArchiveEntry>,
    pub truncated: bool,
    pub total: usize,
}

fn clip(value: &str) -> String {
    if value.chars().count() <= MAX_CELL_CHARS {
        return value.to_string();
    }
    value.chars().take(MAX_CELL_CHARS).collect::<String>() + "…"
}

fn build_table(sheet: Option<String>, raw: Vec<Vec<String>>) -> TableData {
    let mut rows = raw.into_iter();
    let header = rows.next().unwrap_or_default();
    let columns = header
        .into_iter()
        .take(MAX_TABLE_COLS)
        .map(|cell| clip(&cell))
        .collect();

    let mut body = Vec::new();
    let mut truncated = false;
    for row in rows {
        if body.len() >= MAX_TABLE_ROWS {
            truncated = true;
            break;
        }
        if row.len() > MAX_TABLE_COLS {
            truncated = true;
        }
        body.push(
            row.into_iter()
                .take(MAX_TABLE_COLS)
                .map(|cell| clip(&cell))
                .collect(),
        );
    }

    TableData {
        columns,
        rows: body,
        truncated,
        sheet,
    }
}

pub fn read_csv_table(path: &Path) -> Result<TableData, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .has_headers(false)
        .from_reader(BufReader::new(file));

    let mut raw: Vec<Vec<String>> = Vec::new();
    for record in reader.records() {
        let record = record.map_err(|e| e.to_string())?;
        raw.push(record.iter().map(str::to_string).collect());
        if raw.len() > MAX_TABLE_ROWS + 1 {
            break;
        }
    }

    Ok(build_table(None, raw))
}

pub fn read_sheet_table(path: &Path) -> Result<TableData, String> {
    use calamine::{Reader, open_workbook_auto};

    let mut workbook = open_workbook_auto(path).map_err(|e| e.to_string())?;
    let sheet = workbook
        .sheet_names()
        .first()
        .cloned()
        .ok_or_else(|| "в книге нет листов".to_string())?;

    let range = workbook
        .worksheet_range(&sheet)
        .map_err(|e| e.to_string())?;

    let mut raw: Vec<Vec<String>> = Vec::new();
    for row in range.rows() {
        raw.push(row.iter().map(cell_to_string).collect());
        if raw.len() > MAX_TABLE_ROWS + 1 {
            break;
        }
    }

    Ok(build_table(Some(sheet), raw))
}

fn cell_to_string(cell: &calamine::Data) -> String {
    use calamine::Data;

    match cell {
        Data::Empty => String::new(),
        Data::String(value) => value.clone(),
        Data::Float(value) => {
            if value.fract() == 0.0 && value.abs() < 1e15 {
                format!("{value:.0}")
            } else {
                format!("{value}")
            }
        }
        Data::Int(value) => value.to_string(),
        Data::Bool(value) => value.to_string(),
        Data::DateTime(value) => value.to_string(),
        Data::DateTimeIso(value) => value.clone(),
        Data::DurationIso(value) => value.clone(),
        Data::Error(error) => format!("#ОШИБКА:{error:?}"),
    }
}

pub fn read_table(path: &Path) -> Result<TableData, String> {
    match extension(path).as_deref() {
        Some("csv") | Some("tsv") => read_csv_table(path),
        Some("xlsx") | Some("xls") | Some("ods") => read_sheet_table(path),
        other => Err(format!("таблицы формата {other:?} не поддерживаются")),
    }
}

pub fn list_archive(path: &Path) -> Result<ArchiveData, String> {
    if crate::unity::handles(path) {
        return crate::unity::list(path);
    }

    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();

    if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        let file = File::open(path).map_err(|e| e.to_string())?;
        let decoder = flate2::read::GzDecoder::new(BufReader::new(file));
        return list_tar(decoder, "tar.gz");
    }

    match extension(path).as_deref() {
        Some("rpa") => list_rpa(path),
        Some("pck") => crate::pck::list(path),
        Some("7z") => crate::archive_extract::list_7z(path),
        Some("rar") => list_rar(path),
        Some("zip") => list_zip(path),
        Some("tar") => {
            let file = File::open(path).map_err(|e| e.to_string())?;
            list_tar(BufReader::new(file), "tar")
        }
        Some("gz") => {
            let file = File::open(path).map_err(|e| e.to_string())?;
            let decoder = flate2::read::GzDecoder::new(BufReader::new(file));
            list_tar(decoder, "tar.gz")
        }
        other => Err(format!("архивы формата {other:?} не поддерживаются")),
    }
}

fn list_zip(path: &Path) -> Result<ArchiveData, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let total = archive.len();

    let mut entries = Vec::new();
    for index in 0..total.min(MAX_ARCHIVE_ENTRIES) {
        let Ok(entry) = archive.by_index(index) else {
            continue;
        };
        let Ok(name) = entry.name() else {
            continue;
        };
        entries.push(ArchiveEntry {
            name: name.into_owned(),
            size: entry.size(),
            is_dir: entry.is_dir(),
        });
    }

    Ok(ArchiveData {
        format: "zip".into(),
        truncated: total > entries.len(),
        total,
        entries,
    })
}

fn list_rpa(path: &Path) -> Result<ArchiveData, String> {
    let archive = crate::rpa::RpaArchive::open(path)?;
    let total = archive.entries.len();
    let entries = archive
        .entries
        .iter()
        .take(MAX_ARCHIVE_ENTRIES)
        .map(|(name, entry)| ArchiveEntry {
            name: name.clone(),
            size: entry.size,
            is_dir: false,
        })
        .collect();

    Ok(ArchiveData {
        format: archive.version,
        entries,
        truncated: total > MAX_ARCHIVE_ENTRIES,
        total,
    })
}

/// RAR читается нативно через `rar-reader` (порт libarchive, BSD-2-Clause):
/// без внешнего 7-Zip и без несовместимого с GPL кода UnRAR.
fn list_rar(path: &Path) -> Result<ArchiveData, String> {
    let archive =
        rar_reader::Archive::open_path(path, rar_reader::Limits::default()).map_err(rar_error)?;
    let all = archive.entries();
    let total = all.len();
    let entries = all
        .iter()
        .take(MAX_ARCHIVE_ENTRIES)
        .map(|entry| ArchiveEntry {
            name: entry.name.clone(),
            size: entry.size,
            is_dir: entry.is_dir(),
        })
        .collect();

    Ok(ArchiveData {
        format: "rar".into(),
        entries,
        truncated: total > MAX_ARCHIVE_ENTRIES,
        total,
    })
}

/// Понятное сообщение об ошибке RAR: имя и версия формата не нужны,
/// а «encrypted headers» стоит объяснить.
pub(crate) fn rar_error(error: rar_reader::Error) -> String {
    match error {
        rar_reader::Error::Unsupported(rar_reader::Unsupported::EncryptedHeaders) => {
            "RAR с зашифрованными заголовками: нужен пароль".into()
        }
        other => format!("RAR: {other}"),
    }
}

/// Ищет CLI 7-Zip в PATH (`7z`, `7zz` или `7za`).
///
/// Основной RAR-ридер — `rar-reader`; 7-Zip нужен только как запасной
/// путь для зашифрованных архивов и RAR4 solid. Своих копий UnRAR-кода
/// проект не содержит: его лицензия несовместима с GPL-2.0.
pub(crate) fn seven_zip_binary() -> Option<&'static str> {
    static BINARY: OnceLock<Option<&'static str>> = OnceLock::new();
    *BINARY.get_or_init(|| {
        ["7z", "7zz", "7za"].into_iter().find(|binary| {
            Command::new(binary)
                .arg("i")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|status| status.success())
                .unwrap_or(false)
        })
    })
}

/// Запускает 7z и при необходимости передаёт пароль через stdin.
///
/// Пароль в аргументах (`-p…`) был бы виден другим процессам через `ps`;
/// 7-Zip умеет читать его строкой из стандартного ввода.
///
/// Важно: не добавляйте к вызову голый `-p`. Для команд `x`/`l` это
/// означает «пароль — пустая строка» (проверено по исходникам 7-Zip:
/// `PasswordEnabled` без значения), и stdin не читается вовсе. Пароль
/// подтягивается из stdin только когда `-p` вообще не передан, а архив
/// зашифрован; `-p-` — явный отказ от пароля.
pub(crate) fn output_with_password(
    mut command: Command,
    password: Option<&str>,
) -> std::io::Result<Output> {
    command
        .stdin(if password.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    if let Some(password) = password
        && let Some(mut stdin) = child.stdin.take()
    {
        // Если 7z не спросит пароль, запись просто останется в закрытом
        // канале — ошибку не считаем фатальной.
        let _ = writeln!(stdin, "{password}");
    }
    child.wait_with_output()
}

/// Текст ошибки 7z: последняя непустая строка stderr (или stdout).
pub(crate) fn seven_zip_failure(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let text = if stderr.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    let detail = text
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("неизвестная ошибка");
    format!("7zip: {detail}")
}

/// Заголовок RAR через `7z l -slt`. Возвращает текст листинга и признак
/// того, что хотя бы одна запись зашифрована (`Encrypted = +`).
pub(crate) fn seven_zip_listing(
    path: &Path,
    password: Option<&str>,
) -> Result<(String, bool), String> {
    let binary = seven_zip_binary()
        .ok_or_else(|| "для RAR нужен 7-Zip: установите пакет 7zip".to_string())?;
    let mut command = Command::new(binary);
    command.arg("l").arg("-slt");
    if password.is_none() {
        // Явный «пароля нет»: иначе 7z ждал бы ввод на stdin.
        command.arg("-p-");
    }
    command.arg("--").arg(path);

    let output =
        output_with_password(command, password).map_err(|error| format!("7zip: {error}"))?;
    if !output.status.success() {
        return Err(seven_zip_failure(&output));
    }

    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let encrypted = text.lines().any(|line| line.trim() == "Encrypted = +");
    Ok((text, encrypted))
}

/// Разбор вывода `7z l -slt`: блоки `Path =`, `Size =`, `Folder = +`.
pub fn parse_7z_slt(text: &str) -> Vec<ArchiveEntry> {
    let mut entries: Vec<ArchiveEntry> = Vec::new();
    let mut current: Option<ArchiveEntry> = None;
    let mut in_entries = false;

    let flush = |current: &mut Option<ArchiveEntry>, entries: &mut Vec<ArchiveEntry>| {
        if let Some(entry) = current.take()
            && !entry.name.is_empty()
        {
            entries.push(entry);
        }
    };

    for line in text.lines() {
        if line.starts_with("----------") {
            in_entries = true;
            continue;
        }
        if !in_entries {
            continue;
        }

        if line.trim().is_empty() {
            flush(&mut current, &mut entries);
            continue;
        }

        if let Some(value) = line.strip_prefix("Path = ") {
            flush(&mut current, &mut entries);
            let name: String = value.chars().take(512).collect();
            current = Some(ArchiveEntry {
                name,
                size: 0,
                is_dir: false,
            });
        } else if let Some(value) = line.strip_prefix("Size = ") {
            if let Some(entry) = current.as_mut() {
                entry.size = value.trim().parse().unwrap_or(0);
            }
        } else if let Some(value) = line.strip_prefix("Folder = ") {
            if let Some(entry) = current.as_mut() {
                entry.is_dir = value.trim() == "+";
            }
        } else if let Some(value) = line.strip_prefix("Attributes = ")
            && value.contains('D')
            && let Some(entry) = current.as_mut()
        {
            entry.is_dir = true;
        }
    }

    flush(&mut current, &mut entries);
    entries
}

fn list_tar<R: Read>(reader: R, format: &str) -> Result<ArchiveData, String> {
    let mut archive = tar::Archive::new(reader);
    let mut entries = Vec::new();
    let mut truncated = false;

    for entry in archive.entries().map_err(|e| e.to_string())? {
        let Ok(entry) = entry else {
            continue;
        };
        if entries.len() >= MAX_ARCHIVE_ENTRIES {
            truncated = true;
            break;
        }

        let header = entry.header();
        let name = entry
            .path()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();

        entries.push(ArchiveEntry {
            name,
            size: header.size().unwrap_or(0),
            is_dir: header.entry_type().is_dir(),
        });
    }

    Ok(ArchiveData {
        format: format.into(),
        total: entries.len(),
        truncated,
        entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn reads_csv_with_header() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("table.csv");
        std::fs::write(&path, "name,qty\napple,3\npear,10\n").unwrap();

        let table = read_csv_table(&path).unwrap();
        assert_eq!(table.columns, vec!["name", "qty"]);
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[0], vec!["apple", "3"]);
        assert!(!table.truncated);
    }

    #[test]
    fn truncates_long_csv() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("big.csv");
        let mut text = String::from("a,b\n");
        for index in 0..(MAX_TABLE_ROWS + 20) {
            text.push_str(&format!("{index},x\n"));
        }
        std::fs::write(&path, text).unwrap();

        let table = read_csv_table(&path).unwrap();
        assert_eq!(table.rows.len(), MAX_TABLE_ROWS);
        assert!(table.truncated);
    }

    #[test]
    fn lists_zip_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("sample.zip");
        let file = File::create(&path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file::<_, ()>("note.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"hello").unwrap();
        writer.finish().unwrap();

        let archive = list_archive(&path).unwrap();
        assert_eq!(archive.format, "zip");
        assert_eq!(archive.total, 1);
        assert_eq!(archive.entries[0].name, "note.txt");
        assert_eq!(archive.entries[0].size, 5);
    }

    #[test]
    #[ignore = "нужны fixtures с xlsx/ods"]
    fn reads_fixture_spreadsheets() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for name in ["table.xlsx", "table.ods"] {
            let path = repo.join("fixtures/office").join(name);
            if !path.exists() {
                continue;
            }
            let table = read_table(&path).expect(name);
            assert!(!table.columns.is_empty(), "{name}: нет колонок");
            assert!(!table.rows.is_empty(), "{name}: нет строк");
        }
    }

    #[test]
    fn parses_7z_slt_output() {
        let sample = "7-Zip 23.01\n\nListing archive: sample.7z\n\n--\nPath = sample.7z\nType = 7z\nPhysical Size = 100\n\n----------\nPath = data.json\nSize = 8\nPacked Size = 8\n\nPath = sub\nSize = 0\nFolder = +\n\nPath = sub/note.txt\nSize = 15\n";
        let entries = parse_7z_slt(sample);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].name, "data.json");
        assert_eq!(entries[0].size, 8);
        assert!(entries[1].is_dir);
        assert_eq!(entries[2].name, "sub/note.txt");
    }

    #[test]
    #[ignore = "нужен 7z и fixtures"]
    fn lists_fixture_7z() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let path = repo.join("fixtures/archives/sample.7z");
        if !path.exists() {
            return;
        }
        let archive = list_archive(&path).unwrap();
        assert!(!archive.entries.is_empty());
        assert!(
            archive
                .entries
                .iter()
                .any(|entry| entry.name.contains("note"))
        );
    }

    #[test]
    fn lists_tar_gz_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("sample.tar.gz");
        let file = File::create(&path).unwrap();
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        let mut builder = tar::Builder::new(encoder);

        let mut header = tar::Header::new_gnu();
        header.set_size(4);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, "dir/note.txt", &b"data"[..])
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();

        let archive = list_archive(&path).unwrap();
        assert_eq!(archive.format, "tar.gz");
        assert_eq!(archive.entries.len(), 1);
        assert_eq!(archive.entries[0].name, "dir/note.txt");
        assert_eq!(archive.entries[0].size, 4);
    }
}
