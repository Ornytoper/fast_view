use std::path::{Path, PathBuf};

use serde::Serialize;

/// Запрос на открытие пути — из CLI, второго экземпляра или D-Bus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRequest {
    pub path: String,
    pub open_preview: bool,
    pub is_dir: bool,
    pub is_network: bool,
}

impl OpenRequest {
    pub fn from_path(path: &Path, open_preview: bool) -> Option<Self> {
        let canonical = path.canonicalize().ok()?;
        let is_dir = canonical.is_dir();
        Some(Self {
            path: canonical.to_string_lossy().into_owned(),
            open_preview: open_preview && !is_dir,
            is_dir,
            is_network: false,
        })
    }

    pub fn from_url(url: &str, open_preview: bool) -> Option<Self> {
        let parsed = url::Url::parse(url).ok()?;
        if !crate::network::is_supported(url) {
            return None;
        }
        // URL без пути к файлу считаем папкой.
        let path = parsed.path();
        let is_dir = path.is_empty() || path.ends_with('/');
        Some(Self {
            path: url.to_string(),
            open_preview: open_preview && !is_dir,
            is_dir,
            is_network: true,
        })
    }

    pub fn dir(&self) -> Option<PathBuf> {
        if self.is_network {
            return None;
        }
        let path = PathBuf::from(&self.path);
        if self.is_dir {
            Some(path)
        } else {
            path.parent().map(Path::to_path_buf)
        }
    }

    #[allow(dead_code)]
    pub fn network_url(&self) -> Option<&str> {
        if self.is_network {
            Some(&self.path)
        } else {
            None
        }
    }
}

/// Запуск в фоне как D-Bus-превьюер: окно скрыто до первого ShowFile.
pub fn daemon_mode(args: &[String]) -> bool {
    args.iter()
        .skip(1)
        .any(|arg| arg == "--daemon" || arg == "--previewer-daemon")
}

/// `fastview [--preview] <path>`; неизвестные флаги пропускаются.
/// Сетевые URI (smb://...) распознаются без попытки canonicalize.
pub fn parse_target(args: &[String]) -> Option<OpenRequest> {
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--preview" => {
                let value = iter.next()?;
                return resolve_target(value, true);
            }
            "--" => {
                let value = iter.next()?;
                return resolve_target(value, false);
            }
            flag if flag.starts_with('-') => continue,
            value => return resolve_target(value, false),
        }
    }
    None
}

fn resolve_target(value: &str, open_preview: bool) -> Option<OpenRequest> {
    if crate::network::is_supported(value) {
        OpenRequest::from_url(value, open_preview)
    } else {
        OpenRequest::from_path(Path::new(value), open_preview)
    }
}

/// Команды, которые выполняются без окна.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `--unpack-unity <папка сборки | файл бандла> [--out <папка>]`
    UnpackUnity {
        /// None — флаг указан без значения (показываем подсказку).
        source: Option<PathBuf>,
        dest: Option<PathBuf>,
    },
}

/// Разбирает аргументы командной строки на headless-команду.
///
/// GUI-аргументы (`--preview <путь>`) сюда не попадают: их обрабатывает
/// `parse_target`.
pub fn parse_command(args: &[String]) -> Option<Command> {
    let mut iter = args.iter().skip(1);
    let mut source = None;
    let mut dest = None;
    let mut found = false;

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--unpack-unity" => {
                found = true;
                source = iter.next().map(PathBuf::from);
            }
            "--out" => dest = iter.next().map(PathBuf::from),
            _ => {}
        }
    }

    found.then_some(Command::UnpackUnity { source, dest })
}

/// Выполняет команду и возвращает код выхода процесса.
pub fn execute(command: Command) -> i32 {
    match command {
        Command::UnpackUnity { source, dest } => unpack_unity(source, dest),
    }
}

fn unpack_unity(source: Option<PathBuf>, dest: Option<PathBuf>) -> i32 {
    const USAGE: &str =
        "использование: fastview --unpack-unity <папка_сборки | файл_бандла> [--out <папка>]";

    let Some(source) = source else {
        eprintln!("{USAGE}");
        return 2;
    };
    let source = match source.canonicalize() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("{}: {error}", source.display());
            return 2;
        }
    };
    if !fastview_core::unity::handles(&source) {
        eprintln!("{}: это не ресурсы Unity3D", source.display());
        return 2;
    }

    let dest = dest.unwrap_or_else(|| {
        let parent = source.parent().unwrap_or(Path::new("."));
        fastview_core::paths::unique_dir(parent, &fastview_core::unity::output_dir_name(&source))
    });
    if let Err(error) = std::fs::create_dir_all(&dest) {
        eprintln!("{}: {error}", dest.display());
        return 1;
    }
    eprintln!("распаковка {} → {}", source.display(), dest.display());

    let limit = fastview_core::archive_extract::DEFAULT_MAX_EXTRACT_BYTES;
    let mut reported = 0usize;
    let result = fastview_core::unity::extract(&source, &dest, limit, &mut |progress| {
        if progress.done_files != reported && progress.done_files > 0 {
            reported = progress.done_files;
            eprintln!("  файлов: {reported}");
        }
    });

    match result {
        Ok(files) => {
            println!("{files} файлов в {}", dest.display());
            0
        }
        Err(error) => {
            eprintln!("ошибка распаковки: {error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        std::iter::once("fastview")
            .chain(list.iter().copied())
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn dir_argument_is_a_dir_target() {
        let tmp = tempfile::tempdir().unwrap();
        let target = parse_target(&args(&[tmp.path().to_str().unwrap()])).unwrap();
        assert!(target.is_dir);
        assert!(!target.open_preview);
        assert_eq!(target.dir().unwrap(), tmp.path().canonicalize().unwrap());
    }

    #[test]
    fn preview_flag_opens_file_with_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("note.txt");
        std::fs::write(&file, b"hi").unwrap();

        let target = parse_target(&args(&["--preview", file.to_str().unwrap()])).unwrap();
        assert!(!target.is_dir);
        assert!(target.open_preview);
        assert_eq!(target.dir().unwrap(), tmp.path().canonicalize().unwrap());
    }

    #[test]
    fn unknown_flags_are_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let target = parse_target(&args(&["--verbose", tmp.path().to_str().unwrap()])).unwrap();
        assert!(target.is_dir);
    }

    #[test]
    fn detects_daemon_mode() {
        assert!(daemon_mode(&args(&["--daemon"])));
        assert!(daemon_mode(&args(&["--previewer-daemon"])));
        assert!(!daemon_mode(&args(&["--preview", "/tmp"])));
    }

    #[test]
    fn missing_value_returns_none() {
        assert_eq!(parse_target(&args(&["--preview"])), None);
    }

    #[test]
    fn unpack_unity_command_is_parsed() {
        let command = parse_command(&args(&["--unpack-unity", "/games/Game_Data"])).unwrap();
        assert_eq!(
            command,
            Command::UnpackUnity {
                source: Some(PathBuf::from("/games/Game_Data")),
                dest: None,
            }
        );

        let command = parse_command(&args(&[
            "--unpack-unity",
            "data.unity3d",
            "--out",
            "/tmp/out",
        ]))
        .unwrap();
        assert_eq!(
            command,
            Command::UnpackUnity {
                source: Some(PathBuf::from("data.unity3d")),
                dest: Some(PathBuf::from("/tmp/out")),
            }
        );

        // Флаг без значения — подсказка, а не паника.
        assert_eq!(
            parse_command(&args(&["--unpack-unity"])).unwrap(),
            Command::UnpackUnity {
                source: None,
                dest: None,
            }
        );
    }

    #[test]
    fn gui_arguments_are_not_unpack_commands() {
        assert_eq!(parse_command(&args(&["--preview", "/tmp/a.txt"])), None);
        assert_eq!(parse_command(&args(&["/tmp"])), None);
    }

    #[test]
    fn missing_path_returns_none() {
        assert_eq!(parse_target(&args(&["--preview", "/nope/none"])), None);
    }
}
