use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    time::{Duration, Instant},
};

use serde::Serialize;

use crate::{
    classify::extension,
    formats::{
        ArchiveData, ArchiveEntry, MAX_ARCHIVE_ENTRIES, output_with_password, parse_7z_slt,
        seven_zip_binary, seven_zip_failure, seven_zip_listing,
    },
    paths::safe_relative,
};

/// Состояние распаковки для индикатора прогресса в интерфейсе.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct ExtractProgress {
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub done_files: usize,
    pub total_files: usize,
}

/// Архив зашифрован, а пароль не передан.
pub const PASSWORD_REQUIRED: &str = "archive-password-required";
/// Пароль передан, но не подошёл.
pub const PASSWORD_WRONG: &str = "archive-password-wrong";
/// Суммарный размер распаковки превысил лимит.
pub const LIMIT_EXCEEDED: &str = "extract-limit-exceeded";
/// Лимит по умолчанию: защита от zip-бомб и заниженных заголовков.
pub const DEFAULT_MAX_EXTRACT_BYTES: u64 = 20 * 1024 * 1024 * 1024;

/// Извлечение архивов, поддерживаемых нативно: RPA, ZIP, 7z.
pub fn extract(path: &Path, dest: &Path) -> Result<usize, String> {
    extract_with_password(path, dest, None, |_| {})
}

/// То же, что `extract_with_password`, но без пароля; оставлено для
/// существующих вызовов (тесты, простые сценарии).
pub fn extract_with_progress(
    path: &Path,
    dest: &Path,
    progress: impl FnMut(ExtractProgress),
) -> Result<usize, String> {
    extract_with_password(path, dest, None, progress)
}

/// Распаковка с необязательным паролем и колбэком прогресса.
pub fn extract_with_password(
    path: &Path,
    dest: &Path,
    password: Option<&str>,
    progress: impl FnMut(ExtractProgress),
) -> Result<usize, String> {
    extract_limited(path, dest, password, DEFAULT_MAX_EXTRACT_BYTES, progress)
}

/// То же с явным лимитом суммарного размера (для тестов).
pub(crate) fn extract_limited(
    path: &Path,
    dest: &Path,
    password: Option<&str>,
    limit: u64,
    mut progress: impl FnMut(ExtractProgress),
) -> Result<usize, String> {
    let dest_existed = dest.exists();
    let result = if crate::unity::handles(path) {
        crate::unity::extract(path, dest, limit, &mut progress)
    } else {
        match extension(path).as_deref() {
            Some("rpa") => {
                let archive = crate::rpa::RpaArchive::open(path)?;
                archive.extract_with_progress_limited(path, dest, limit, &mut progress)
            }
            Some("zip") => extract_zip(path, dest, password, limit, &mut progress),
            Some("7z") => extract_7z(path, dest, password, limit, &mut progress),
            // RAR распаковывается внешним 7-Zip: встроенного декодера нет.
            Some("rar") => extract_rar(path, dest, password, limit, &mut progress),
            Some("pck") => {
                crate::pck::extract_with_password(path, dest, password, limit, &mut progress)
            }
            other => Err(format!("распаковка {other:?} не поддерживается")),
        }
    };
    if result.is_err() && !dest_existed {
        // Частично записанные файлы не оставляем в пользовательской папке.
        let _ = fs::remove_dir_all(dest);
    }
    result
}

/// Считает прогресс и ограничивает частоту колбэков.
pub(crate) struct Reporter<'a, F: FnMut(ExtractProgress)> {
    total_bytes: u64,
    total_files: usize,
    done_bytes: u64,
    done_files: usize,
    /// Лимит суммарного размера: защита от заниженных заголовков.
    limit: u64,
    last: Instant,
    callback: &'a mut F,
}

impl<'a, F: FnMut(ExtractProgress)> Reporter<'a, F> {
    pub(crate) fn new(
        total_bytes: u64,
        total_files: usize,
        limit: u64,
        callback: &'a mut F,
    ) -> Self {
        let mut reporter = Self {
            total_bytes,
            total_files,
            done_bytes: 0,
            done_files: 0,
            limit,
            last: Instant::now() - Duration::from_secs(1),
            callback,
        };
        reporter.emit();
        reporter
    }

    /// Фактически записано больше, чем допускает лимит: архив с
    /// заниженным заголовком останавливаем прямо во время копирования.
    pub(crate) fn exceeded(&self) -> bool {
        self.done_bytes > self.limit
    }

    fn emit(&mut self) {
        (self.callback)(ExtractProgress {
            done_bytes: self.done_bytes,
            total_bytes: self.total_bytes,
            done_files: self.done_files,
            total_files: self.total_files,
        });
    }

    pub(crate) fn add(&mut self, bytes: u64) {
        self.done_bytes += bytes;
        if self.last.elapsed() >= Duration::from_millis(100) {
            self.last = Instant::now();
            self.emit();
        }
    }

    pub(crate) fn file_done(&mut self) {
        self.done_files += 1;
        if self.done_files >= self.total_files || self.last.elapsed() >= Duration::from_millis(100)
        {
            self.last = Instant::now();
            self.emit();
        }
    }

    pub(crate) fn finish(&mut self) {
        self.last = Instant::now();
        self.emit();
    }
}

/// Открывает файл назначения с защитой от симлинков: родитель должен
/// оставаться внутри `dest` (по каноническому пути), а сама цель не может
/// быть симлинком (O_NOFOLLOW на Unix).
pub(crate) fn open_output_file(dest: &Path, target: &Path) -> io::Result<File> {
    let canonical_dest = dest.canonicalize().map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("недоступна папка распаковки: {error}"),
        )
    })?;
    let parent = target
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "нет родительской папки"))?;
    let canonical_parent = parent.canonicalize().map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("недоступен родитель назначения: {error}"),
        )
    })?;
    if !canonical_parent.starts_with(&canonical_dest) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{}: запись вне папки распаковки (симлинк)",
                target.display()
            ),
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(target)
    }
    #[cfg(not(unix))]
    {
        std::fs::File::create(target)
    }
}

/// Копирует поток и сообщает о каждом прочитанном куске.
pub(crate) fn copy_reported<R, W, F>(
    reader: &mut R,
    writer: &mut W,
    reporter: &mut Reporter<F>,
) -> io::Result<()>
where
    R: Read + ?Sized,
    W: Write,
    F: FnMut(ExtractProgress),
{
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        writer.write_all(&buffer[..read])?;
        reporter.add(read as u64);
        if reporter.exceeded() {
            return Err(io::Error::new(io::ErrorKind::FileTooLarge, LIMIT_EXCEEDED));
        }
    }
}

fn extract_zip(
    path: &Path,
    dest: &Path,
    password: Option<&str>,
    limit: u64,
    progress: &mut impl FnMut(ExtractProgress),
) -> Result<usize, String> {
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;

    let mut total_bytes = 0;
    let mut total_files = 0;
    let mut encrypted = false;
    for index in 0..archive.len() {
        // by_index_raw не расшифровывает запись, поэтому работает и без
        // пароля — по нему и определяем, что архив зашифрован.
        if let Ok(entry) = archive.by_index_raw(index) {
            encrypted |= entry.encrypted();
            if !entry.is_dir() {
                total_bytes += entry.size();
                total_files += 1;
            }
        }
    }
    // Не начинаем распаковку, пока не знаем пароль: иначе в папке
    // останутся недописанные файлы.
    if encrypted && password.is_none() {
        return Err(PASSWORD_REQUIRED.into());
    }

    let mut reporter = Reporter::new(total_bytes, total_files, limit, progress);
    let mut written = 0;

    for index in 0..archive.len() {
        let mut entry = match password {
            Some(password) => match archive.by_index_decrypt(index, password.as_bytes()) {
                Ok(entry) => entry,
                Err(zip::result::ZipError::InvalidPassword) => {
                    return Err(PASSWORD_WRONG.into());
                }
                Err(_) => continue,
            },
            None => match archive.by_index(index) {
                Ok(entry) => entry,
                Err(_) => continue,
            },
        };
        let Ok(name) = entry.name() else {
            continue;
        };
        let Ok(relative) = safe_relative(&name) else {
            continue;
        };
        let target = dest.join(relative);

        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            continue;
        }

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut output = open_output_file(dest, &target).map_err(|e| e.to_string())?;
        if let Err(error) = copy_reported(&mut entry, &mut output, &mut reporter) {
            // ZipCrypto не проверяет пароль сразу: неверный проявляется
            // испорченными данными и ошибкой CRC при чтении.
            if entry.encrypted() && password.is_some() {
                return Err(PASSWORD_WRONG.into());
            }
            return Err(error.to_string());
        }
        reporter.file_done();
        written += 1;
    }

    reporter.finish();
    Ok(written)
}

fn extract_7z(
    path: &Path,
    dest: &Path,
    password: Option<&str>,
    limit: u64,
    progress: &mut impl FnMut(ExtractProgress),
) -> Result<usize, String> {
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;

    let pwd = sevenz_rust2::Password::from(password.unwrap_or(""));
    let mut reader =
        sevenz_rust2::ArchiveReader::open(path, pwd).map_err(|error| sevenz_error(&error))?;

    let meta = reader.archive();
    let total_files = meta
        .files
        .iter()
        .filter(|entry| !entry.is_directory())
        .count();
    let total_bytes = meta
        .files
        .iter()
        .filter(|entry| !entry.is_directory())
        .map(|entry| entry.size())
        .sum();
    if total_bytes > limit {
        return Err(LIMIT_EXCEEDED.into());
    }

    let mut reporter = Reporter::new(total_bytes, total_files, limit, progress);
    let mut written = 0;

    reader
        .for_each_entries(|entry, data| {
            let Ok(relative) = safe_relative(entry.name()) else {
                return Ok(true);
            };
            let target = dest.join(relative);

            if entry.is_directory() {
                fs::create_dir_all(&target)?;
                return Ok(true);
            }

            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut output = open_output_file(dest, &target)?;
            copy_reported(data, &mut output, &mut reporter)?;
            if reporter.exceeded() {
                return Ok(false);
            }
            reporter.file_done();
            written += 1;
            Ok(true)
        })
        .map_err(|error| sevenz_error(&error))?;

    if reporter.exceeded() {
        return Err(LIMIT_EXCEEDED.into());
    }

    reporter.finish();
    Ok(written)
}

/// Похоже ли сообщение 7z на ошибку пароля (в т.ч. на русском).
fn looks_like_password_error(error: &str) -> bool {
    let lower = error.to_lowercase();
    ["password", "парол", "encrypted", "зашифрован"]
        .iter()
        .any(|needle| lower.contains(needle))
}

/// Пишущая обёртка, которая сообщает о каждом записанном куске: у
/// rar-reader нет собственного колбэка прогресса.
struct CountingWriter<'a, W: Write, F: FnMut(u64)> {
    inner: &'a mut W,
    on_write: F,
}

impl<W: Write, F: FnMut(u64)> Write for CountingWriter<'_, W, F> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buf)?;
        (self.on_write)(written as u64);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn rar_totals<R>(archive: &rar_reader::Archive<R>) -> (u64, usize) {
    archive
        .entries()
        .iter()
        .filter(|entry| entry.is_file())
        .fold((0u64, 0usize), |(bytes, files), entry| {
            (bytes.saturating_add(entry.size), files + 1)
        })
}

/// Всё ли в архиве умеет распаковывать rar-reader. Старое сжатие RAR 1.5/2.x
/// и RAR 5 с новой версией алгоритма он не читает — такие архивы отдаём 7-Zip.
fn rar_native_supported<R>(archive: &rar_reader::Archive<R>) -> bool {
    let rar4 = archive.format() == rar_reader::Format::Rar4;
    archive
        .entries()
        .iter()
        .filter(|entry| entry.is_file())
        .all(|entry| match entry.method {
            rar_reader::Method::Store => true,
            rar_reader::Method::Unknown(_) => false,
            _ if rar4 => entry.unpack_version >= 29,
            _ => entry.unpack_version == 50,
        })
}

/// Создаёт папки по одной, не проходя через симлинки: `create_dir_all`
/// молча следует по уже существующей ссылке и мог бы создать каталог за
/// пределами папки распаковки. `dest` должен быть каноническим.
fn create_dirs_safe(dest: &Path, target: &Path) -> Result<(), String> {
    let relative = target
        .strip_prefix(dest)
        .map_err(|_| format!("{}: путь вне папки распаковки", target.display()))?;
    let mut current = dest.to_path_buf();
    for component in relative.components() {
        let std::path::Component::Normal(part) = component else {
            return Err(format!("{}: небезопасный путь в архиве", target.display()));
        };
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(format!("{}: симлинк в пути распаковки", current.display()));
            }
            Ok(metadata) if !metadata.is_dir() => {
                return Err(format!("{}: не папка", current.display()));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => match fs::create_dir(&current)
            {
                Ok(()) => {}
                // Папку мог создать параллельный поток — перепроверяем.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    let metadata = fs::symlink_metadata(&current).map_err(|e| e.to_string())?;
                    if metadata.file_type().is_symlink() || !metadata.is_dir() {
                        return Err(format!(
                            "{}: небезопасный путь распаковки",
                            current.display()
                        ));
                    }
                }
                Err(error) => return Err(error.to_string()),
            },
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

fn rar_extract_error(error: rar_reader::Error) -> String {
    match error {
        rar_reader::Error::Limit(
            rar_reader::LimitKind::EntrySize | rar_reader::LimitKind::TotalSize,
        ) => LIMIT_EXCEEDED.into(),
        rar_reader::Error::Output(error) if error.to_string().contains(LIMIT_EXCEEDED) => {
            LIMIT_EXCEEDED.into()
        }
        rar_reader::Error::Unsupported(rar_reader::Unsupported::EncryptedData) => {
            PASSWORD_REQUIRED.into()
        }
        other => crate::formats::rar_error(other),
    }
}

fn extract_rar(
    path: &Path,
    dest: &Path,
    password: Option<&str>,
    limit: u64,
    progress: &mut impl FnMut(ExtractProgress),
) -> Result<usize, String> {
    let mut limits = rar_reader::Limits::default();
    limits.max_entry_size = limit;
    limits.max_total_size = limit;
    // Соотношение сжатия не ограничиваем: лимит распаковки уже задан.
    limits.max_ratio = u64::MAX;
    limits.ratio_floor = 0;
    let mut archive = match rar_reader::Archive::open_path(path, limits) {
        Ok(archive) => archive,
        Err(rar_reader::Error::Unsupported(rar_reader::Unsupported::EncryptedHeaders)) => {
            if password.is_none() {
                return Err(PASSWORD_REQUIRED.into());
            }
            // Заголовки rar-reader не расшифровывает — пробуем 7-Zip.
            return extract_rar_with_7z(path, dest, password, limit, None, progress);
        }
        Err(error) => return Err(crate::formats::rar_error(error)),
    };

    let encrypted = archive.entries().iter().any(|entry| entry.encrypted);
    if encrypted && password.is_none() {
        return Err(PASSWORD_REQUIRED.into());
    }
    // RAR4 solid читается rar-reader только до первого файла: такие
    // архивы отдаём 7-Zip (RAR5 solid поддерживается нативно).
    let rar4_solid = archive.format() == rar_reader::Format::Rar4
        && archive
            .entries()
            .iter()
            .any(|entry| entry.solid && entry.is_file());
    let (total_bytes, total_files) = rar_totals(&archive);

    if encrypted || rar4_solid || !rar_native_supported(&archive) {
        return extract_rar_with_7z(
            path,
            dest,
            password,
            limit,
            Some((total_bytes, total_files, encrypted)),
            progress,
        );
    }

    if total_bytes > limit {
        return Err(LIMIT_EXCEEDED.into());
    }

    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    // Дальше работаем с каноническим путём: create_dirs_safe и
    // open_output_file проверяют, что ничего не выходит за его пределы.
    let dest = dest.canonicalize().map_err(|e| e.to_string())?;

    let mut done_bytes = 0u64;
    let mut done_files = 0usize;
    let mut last = Instant::now() - Duration::from_secs(1);
    let mut written = 0usize;

    for index in 0..archive.entries().len() {
        // Ссылку на элемент отпускаем до extract: далее нужен &mut archive.
        let (is_file, is_dir, relative) = {
            let entry = &archive.entries()[index];
            if entry.is_file() || entry.is_dir() {
                // Небезопасный путь (path traversal, абсолютный путь,
                // Windows-устройство) пропускаем, как zip-распаковщик выше.
                let relative = entry.sanitized_path().ok();
                (entry.is_file(), entry.is_dir(), relative)
            } else {
                // Симлинки, хардлинки и junction-ы не создаём.
                (false, false, None)
            }
        };
        let Some(relative) = relative else {
            continue;
        };
        let target = dest.join(relative);

        if is_dir {
            create_dirs_safe(&dest, &target)?;
            continue;
        }
        if !is_file {
            continue;
        }

        if let Some(parent) = target.parent() {
            create_dirs_safe(&dest, parent)?;
        }
        let mut output = open_output_file(&dest, &target).map_err(|e| e.to_string())?;
        {
            let mut writer = CountingWriter {
                inner: &mut output,
                on_write: |added| {
                    done_bytes += added;
                    if last.elapsed() >= Duration::from_millis(100) {
                        last = Instant::now();
                        (progress)(ExtractProgress {
                            done_bytes,
                            total_bytes,
                            done_files,
                            total_files,
                        });
                    }
                },
            };
            archive
                .extract(index, &mut writer)
                .map_err(rar_extract_error)?;
        }
        output.flush().map_err(|e| e.to_string())?;
        done_files += 1;
        written += 1;
        (progress)(ExtractProgress {
            done_bytes,
            total_bytes,
            done_files,
            total_files,
        });
    }

    (progress)(ExtractProgress {
        done_bytes: total_bytes,
        total_bytes,
        done_files: total_files,
        total_files,
    });
    Ok(written)
}

/// Суммарный размер файлов в дереве `dir`: симлинки не раскрываем
/// (после `7z x -snl-` их быть не должно), считаем только обычные
/// файлы, папки обходим рекурсивно.
fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        // file_type у DirEntry симлинки не раскрывает: ссылки в дереве
        // не должны вести нас за пределы папки распаковки.
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            total = total.saturating_add(dir_size(&entry.path()));
        } else if file_type.is_file()
            && let Ok(meta) = entry.metadata()
        {
            total = total.saturating_add(meta.len());
        }
    }
    total
}

/// Запасной путь для зашифрованных архивов и RAR4 solid: внешний 7-Zip.
/// `known` — уже посчитанные (байты, файлы, зашифрованность) из rar-reader;
/// для зашифрованных заголовков их приходится брать из листинга 7z.
fn extract_rar_with_7z(
    path: &Path,
    dest: &Path,
    password: Option<&str>,
    limit: u64,
    known: Option<(u64, usize, bool)>,
    progress: &mut impl FnMut(ExtractProgress),
) -> Result<usize, String> {
    let binary = seven_zip_binary()
        .ok_or_else(|| "для этого RAR нужен 7-Zip с поддержкой RAR: установите 7zip".to_string())?;

    let (total_bytes, total_files, encrypted) = match known {
        Some(known) => known,
        None => {
            let (listing, encrypted) = match seven_zip_listing(path, password) {
                Ok(listing) => listing,
                Err(error) => {
                    if looks_like_password_error(&error) {
                        return Err(if password.is_some() {
                            PASSWORD_WRONG.into()
                        } else {
                            PASSWORD_REQUIRED.into()
                        });
                    }
                    return Err(error);
                }
            };
            let entries = parse_7z_slt(&listing);
            let files = entries.iter().filter(|entry| !entry.is_dir).count();
            let bytes = entries
                .iter()
                .filter(|entry| !entry.is_dir)
                .map(|entry| entry.size)
                .sum::<u64>();
            (bytes, files, encrypted)
        }
    };

    if encrypted && password.is_none() {
        return Err(PASSWORD_REQUIRED.into());
    }
    if total_bytes > limit {
        return Err(LIMIT_EXCEEDED.into());
    }

    fs::create_dir_all(dest).map_err(|e| e.to_string())?;

    let mut command = std::process::Command::new(binary);
    command.arg("x").args(["-y", "-bd"]);
    // Симлинки и хардлинки не создаём: распаковка не должна оставлять
    // ссылки, ведущие за пределы выбранной папки.
    command.args(["-snl-", "-snh-"]);
    let mut output_arg = std::ffi::OsString::from("-o");
    output_arg.push(dest.as_os_str());
    command.arg(output_arg).arg("--").arg(path);

    let output = output_with_password(command, password).map_err(|e| e.to_string())?;
    if !output.status.success() {
        let error = seven_zip_failure(&output);
        return Err(
            if encrypted && password.is_some() && looks_like_password_error(&error) {
                PASSWORD_WRONG.into()
            } else {
                error
            },
        );
    }

    // Проверка выше доверяет метаданным архива, а 7z пишет на диск
    // столько, сколько реально распакуется: заниженные заголовки
    // позволяют написать на диск гигабайты мимо лимита. Считаем
    // фактический размер; при превышении возвращаем ошибку, а
    // частичную распаковку удалит откат в extract_limited.
    let extracted = dir_size(dest);
    if extracted > limit {
        return Err(LIMIT_EXCEEDED.into());
    }

    // 7z не отдаёт процентный прогресс в пайп: индикатор до конца
    // остаётся неопределённым, а на финише показываем 100%.
    (progress)(ExtractProgress {
        done_bytes: total_bytes,
        total_bytes,
        done_files: total_files,
        total_files,
    });
    Ok(total_files)
}

fn sevenz_error(error: &sevenz_rust2::Error) -> String {
    let text = error.to_string();
    if text.contains(LIMIT_EXCEEDED) {
        return LIMIT_EXCEEDED.into();
    }
    match error {
        sevenz_rust2::Error::PasswordRequired => PASSWORD_REQUIRED.into(),
        sevenz_rust2::Error::MaybeBadPassword(_) => PASSWORD_WRONG.into(),
        _other => text,
    }
}

/// Список файлов 7z без распаковки — из заголовка архива.
pub fn list_7z(path: &Path) -> Result<ArchiveData, String> {
    let archive = sevenz_rust2::Archive::open(path).map_err(|e| e.to_string())?;
    let total = archive.files.len();

    let entries = archive
        .files
        .iter()
        .take(MAX_ARCHIVE_ENTRIES)
        .map(|entry| ArchiveEntry {
            name: entry.name().to_string(),
            size: entry.size(),
            is_dir: entry.is_directory(),
        })
        .collect();

    Ok(ArchiveData {
        format: "7z".into(),
        entries,
        truncated: total > MAX_ARCHIVE_ENTRIES,
        total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn build_encrypted_zip(path: &Path, password: &str, entries: &[(&str, &[u8])], aes: bool) {
        let file = File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        for (name, data) in entries {
            let options = if aes {
                zip::write::SimpleFileOptions::default()
                    .with_aes_encryption(zip::AesMode::Aes256, password)
            } else {
                use zip::unstable::write::FileOptionsExt;
                zip::write::SimpleFileOptions::default()
                    .with_deprecated_encryption(password.as_bytes())
                    .unwrap()
            };
            writer.start_file::<_, ()>(*name, options).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }

    fn build_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        for (name, data) in entries {
            writer
                .start_file::<_, ()>(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }

    /// CRC32 (IEEE) для заголовков RAR4.
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xedb8_8320 & mask);
            }
        }
        !crc
    }

    fn rar_block(body: &[u8]) -> Vec<u8> {
        let mut block = ((crc32(body) & 0xffff) as u16).to_le_bytes().to_vec();
        block.extend_from_slice(body);
        block
    }

    /// Минимальный RAR4 с файлами «stored»: нужен, чтобы проверить
    /// распаковку через 7z без бинарного fixture в репозитории.
    fn build_rar(path: &Path, entries: &[(&str, &[u8])]) {
        let mut out = vec![0x52, 0x61, 0x72, 0x21, 0x1a, 0x07, 0x00];

        let mut archive = vec![0x73];
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&13u16.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&rar_block(&archive));

        for (name, data) in entries {
            let name = name.as_bytes();
            let head_size = (32 + name.len()) as u16;
            let mut header = vec![0x74];
            header.extend_from_slice(&0x8000u16.to_le_bytes()); // LONG_BLOCK
            header.extend_from_slice(&head_size.to_le_bytes());
            header.extend_from_slice(&(data.len() as u32).to_le_bytes());
            header.extend_from_slice(&(data.len() as u32).to_le_bytes());
            header.push(3); // HOST_OS: Unix
            header.extend_from_slice(&crc32(data).to_le_bytes());
            header.extend_from_slice(&0u32.to_le_bytes()); // FTIME
            header.push(20); // UNP_VER
            header.push(0x30); // METHOD: stored
            header.extend_from_slice(&(name.len() as u16).to_le_bytes());
            header.extend_from_slice(&0x20u32.to_le_bytes()); // ATTR
            header.extend_from_slice(name);
            out.extend_from_slice(&rar_block(&header));
            out.extend_from_slice(data);
        }

        let mut end = vec![0x7b];
        end.extend_from_slice(&0x4000u16.to_le_bytes());
        end.extend_from_slice(&7u16.to_le_bytes());
        out.extend_from_slice(&rar_block(&end));

        fs::write(path, out).unwrap();
    }

    #[test]
    fn extracts_zip_with_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("a.zip");
        build_zip(
            &archive,
            &[("dir/note.txt", b"hello"), ("root.txt", b"root")],
        );

        let dest = tmp.path().join("out");
        let count = extract(&archive, &dest).unwrap();
        assert_eq!(count, 2);
        assert_eq!(fs::read(dest.join("dir/note.txt")).unwrap(), b"hello");
        assert_eq!(fs::read(dest.join("root.txt")).unwrap(), b"root");
    }

    #[test]
    fn skips_zip_traversal_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("evil.zip");
        build_zip(&archive, &[("../evil.txt", b"x"), ("ok.txt", b"ok")]);

        let dest = tmp.path().join("out");
        let count = extract(&archive, &dest).unwrap();
        assert_eq!(count, 1);
        assert!(!tmp.path().join("evil.txt").exists());
        assert!(dest.join("ok.txt").exists());
    }

    #[test]
    fn encrypted_zip_asks_for_password() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("secret.zip");
        build_encrypted_zip(
            &archive,
            "s3cret",
            &[("dir/note.txt", b"hello"), ("root.txt", b"root")],
            false,
        );

        let dest = tmp.path().join("out");
        assert_eq!(
            extract_with_password(&archive, &dest, None, |_| {}).unwrap_err(),
            PASSWORD_REQUIRED
        );
        let empty = fs::read_dir(&dest)
            .map(|mut dir| dir.next().is_none())
            .unwrap_or(true);
        assert!(empty, "без пароля ничего не распаковывается");

        assert_eq!(
            extract_with_password(&archive, &dest, Some("wrong"), |_| {}).unwrap_err(),
            PASSWORD_WRONG
        );

        let count = extract_with_password(&archive, &dest, Some("s3cret"), |_| {}).unwrap();
        assert_eq!(count, 2);
        assert_eq!(fs::read(dest.join("dir/note.txt")).unwrap(), b"hello");
    }

    #[test]
    fn encrypted_aes_zip_asks_for_password() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("aes.zip");
        build_encrypted_zip(&archive, "s3cret", &[("note.txt", b"hello")], true);

        let dest = tmp.path().join("out");
        assert_eq!(
            extract_with_password(&archive, &dest, None, |_| {}).unwrap_err(),
            PASSWORD_REQUIRED
        );
        assert_eq!(
            extract_with_password(&archive, &dest, Some("wrong"), |_| {}).unwrap_err(),
            PASSWORD_WRONG
        );
        assert_eq!(
            extract_with_password(&archive, &dest, Some("s3cret"), |_| {}).unwrap(),
            1
        );
        assert_eq!(fs::read(dest.join("note.txt")).unwrap(), b"hello");
    }

    #[test]
    fn encrypted_7z_uses_the_password() {
        use std::process::Command;

        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("note.txt");
        fs::write(&source, b"hello seven zip").unwrap();
        let archive = tmp.path().join("secret.7z");

        let created = Command::new("7z")
            .current_dir(tmp.path())
            .args(["a", "-ps3cret", "-y"])
            .arg(&archive)
            .arg(&source)
            .output();
        let Ok(output) = created else {
            return; // 7z не установлен — тест пропускаем
        };
        if !output.status.success() {
            return;
        }

        let dest = tmp.path().join("out");
        assert_eq!(
            extract_with_password(&archive, &dest, None, |_| {}).unwrap_err(),
            PASSWORD_REQUIRED
        );
        assert_eq!(
            extract_with_password(&archive, &dest, Some("wrong"), |_| {}).unwrap_err(),
            PASSWORD_WRONG
        );
        let count = extract_with_password(&archive, &dest, Some("s3cret"), |_| {}).unwrap();
        assert_eq!(count, 1);
        assert_eq!(fs::read(dest.join("note.txt")).unwrap(), b"hello seven zip");
    }

    #[test]
    fn zip_extract_stops_when_limit_is_exceeded() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("a.zip");
        build_zip(
            &archive,
            &[("one.txt", b"hello world"), ("two.txt", b"second file")],
        );

        let dest = tmp.path().join("out");
        let error = extract_limited(&archive, &dest, None, 10, |_| {}).unwrap_err();
        assert_eq!(error, LIMIT_EXCEEDED);
        assert!(
            !dest.exists(),
            "частично распакованные файлы удаляются вместе с папкой"
        );
    }

    #[cfg(unix)]
    #[test]
    fn zip_extract_does_not_write_through_symlinks() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("a.zip");
        build_zip(&archive, &[("sub/x.txt", b"escape?")]);

        let dest = tmp.path().join("dest");
        fs::create_dir_all(&dest).unwrap();
        let outside = tmp.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        symlink(&outside, dest.join("sub")).unwrap();

        let error = extract_limited(&archive, &dest, None, u64::MAX, |_| {}).unwrap_err();
        assert!(error.contains("симлинк"), "ошибка: {error}");
        assert!(
            !outside.join("x.txt").exists(),
            "запись через симлинк должна быть отклонена"
        );
    }

    /// Ресурсы Unity уходят в свой путь распаковки, а не в «формат не
    /// поддерживается».
    #[test]
    fn unity_input_takes_the_unity_path() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("data.unity3d");
        std::fs::write(&source, b"UnityFS\0\0\0\0\x08short").unwrap();
        let dest = dir.path().join("out");

        let error = extract(&source, &dest).unwrap_err();
        assert!(
            !error.contains("не поддерживается"),
            "ожидалась ошибка Unity, получено: {error}"
        );
        assert!(!dest.exists(), "неудачная распаковка не оставляет папку");
    }

    #[test]
    fn reports_progress_for_zip() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("a.zip");
        let big = vec![7u8; 300 * 1024];
        build_zip(&archive, &[("dir/note.txt", b"hello"), ("big.bin", &big)]);

        let dest = tmp.path().join("out");
        let mut updates = Vec::new();
        let count =
            extract_with_progress(&archive, &dest, |progress| updates.push(progress)).unwrap();

        assert_eq!(count, 2);
        assert!(!updates.is_empty(), "прогресс должен сообщаться");
        let first = updates.first().unwrap();
        assert_eq!(first.done_bytes, 0);
        assert_eq!(first.total_files, 2);
        let last = updates.last().unwrap();
        assert_eq!(last.done_files, 2);
        assert_eq!(last.done_bytes, last.total_bytes);
        assert!(last.total_bytes >= big.len() as u64);
    }

    #[test]
    fn extracts_stored_rar() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("a.rar");
        build_rar(
            &archive,
            &[("dir/note.txt", b"hello rar"), ("root.txt", b"root")],
        );

        let dest = tmp.path().join("out");
        let count = extract(&archive, &dest).unwrap();
        assert_eq!(count, 2);
        assert_eq!(fs::read(dest.join("dir/note.txt")).unwrap(), b"hello rar");
        assert_eq!(fs::read(dest.join("root.txt")).unwrap(), b"root");
    }

    #[test]
    fn rar_extract_does_not_escape_dest() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("evil.rar");
        build_rar(&archive, &[("../evil.txt", b"x"), ("ok.txt", b"ok")]);

        let dest = tmp.path().join("out");
        let count = extract(&archive, &dest).unwrap();
        assert_eq!(count, 1);
        assert!(!tmp.path().join("evil.txt").exists());
        assert!(dest.join("ok.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn rar_extract_does_not_create_dirs_through_symlinks() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("links.rar");
        build_rar(&archive, &[("sub/child/x.txt", b"x")]);

        let dest = tmp.path().join("dest");
        fs::create_dir_all(&dest).unwrap();
        let outside = tmp.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        symlink(&outside, dest.join("sub")).unwrap();

        let error = extract(&archive, &dest).unwrap_err();
        assert!(error.contains("симлинк"), "ошибка: {error}");
        assert!(
            !outside.join("child").exists(),
            "папки не должны создаваться через симлинк"
        );
    }

    #[test]
    fn rar_7z_fallback_extracts_stored_rar() {
        if seven_zip_binary().is_none() {
            return; // 7z не установлен — тест пропускаем
        }

        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("a.rar");
        build_rar(&archive, &[("dir/note.txt", b"hello rar")]);

        let dest = tmp.path().join("out");
        let count = extract_rar_with_7z(
            &archive,
            &dest,
            None,
            DEFAULT_MAX_EXTRACT_BYTES,
            Some((10, 1, false)),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(count, 1);
        assert_eq!(fs::read(dest.join("dir/note.txt")).unwrap(), b"hello rar");
    }

    #[test]
    fn rar_7z_fallback_checks_real_size_against_limit() {
        if seven_zip_binary().is_none() {
            return; // 7z не установлен — тест пропускаем
        }

        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("a.rar");
        build_rar(&archive, &[("note.txt", b"hello rar bytes")]);

        let dest = tmp.path().join("out");
        // Метаданные говорят «0 байт», а 7z запишет реальные: лимит
        // должен сработать по факту распаковки, а не по заголовкам.
        let error = extract_rar_with_7z(&archive, &dest, None, 5, Some((0, 0, false)), &mut |_| {})
            .unwrap_err();
        assert_eq!(error, LIMIT_EXCEEDED);
    }

    #[test]
    fn recognizes_7z_password_errors() {
        assert!(looks_like_password_error(
            "7zip: ERROR: Wrong password : secret.rar"
        ));
        assert!(looks_like_password_error("Пароль неверен"));
        assert!(!looks_like_password_error("7zip: ERROR: CRC Failed"));
    }

    #[test]
    #[ignore = "нужен fixture sample.7z"]
    fn extracts_fixture_7z() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let archive = repo.join("fixtures/archives/sample.7z");
        if !archive.exists() {
            return;
        }

        let listing = list_7z(&archive).unwrap();
        assert!(!listing.entries.is_empty());

        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("out");
        let count = extract(&archive, &dest).unwrap();
        assert!(count >= 1);
    }
}
