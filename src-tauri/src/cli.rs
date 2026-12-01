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
    fn missing_path_returns_none() {
        assert_eq!(parse_target(&args(&["--preview", "/nope/none"])), None);
    }
}
