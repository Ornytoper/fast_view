use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

/// Пути к медиа-утилитам, найденным для текущего запуска приложения.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaTools {
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
}

fn tool_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

fn is_usable(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn platform_fallback_dirs() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        // Finder запускает GUI-приложение с усечённым PATH, который обычно
        // не содержит каталогов Homebrew. Проверяем их после PATH.
        vec![
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ]
    }
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
}

/// Ищет `ffmpeg` и `ffprobe` по PATH, затем в fallback-каталогах.
///
/// Сначала предпочитается пара из одного каталога. Если такой пары нет,
/// сохраняются первые найденные по отдельности инструменты: `ffprobe` нужен
/// только для необязательной подсказки длительности и не должен запрещать
/// перекодирование при наличии `ffmpeg`.
pub fn discover(path_var: Option<&OsStr>, fallback_dirs: &[PathBuf]) -> MediaTools {
    let mut ffmpeg = None;
    let mut ffprobe = None;

    let path_dirs = path_var
        .map(std::env::split_paths)
        .into_iter()
        .flatten()
        .filter(|dir| !dir.as_os_str().is_empty());

    for dir in path_dirs.chain(fallback_dirs.iter().cloned()) {
        let ffmpeg_candidate = dir.join(tool_name("ffmpeg"));
        let ffprobe_candidate = dir.join(tool_name("ffprobe"));
        let has_ffmpeg = is_usable(&ffmpeg_candidate);
        let has_ffprobe = is_usable(&ffprobe_candidate);

        if has_ffmpeg && has_ffprobe {
            return MediaTools {
                ffmpeg: Some(ffmpeg_candidate),
                ffprobe: Some(ffprobe_candidate),
            };
        }
        if ffmpeg.is_none() && has_ffmpeg {
            ffmpeg = Some(ffmpeg_candidate);
        }
        if ffprobe.is_none() && has_ffprobe {
            ffprobe = Some(ffprobe_candidate);
        }
    }

    MediaTools { ffmpeg, ffprobe }
}

/// Результаты поиска кэшируются на время запуска, включая отсутствие утилит.
pub fn tools() -> &'static MediaTools {
    static TOOLS: OnceLock<MediaTools> = OnceLock::new();
    TOOLS.get_or_init(|| {
        let path_var = std::env::var_os("PATH");
        discover(path_var.as_deref(), &platform_fallback_dirs())
    })
}

pub fn ffmpeg_program() -> Option<&'static Path> {
    tools().ffmpeg.as_deref()
}

pub fn ffprobe_program() -> Option<&'static Path> {
    tools().ffprobe.as_deref()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn install_executable(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
        fs::create_dir_all(dir).unwrap();
        let path = dir.join(tool_name(name));
        fs::write(&path, b"fixture").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    fn install_non_executable(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
        let path = install_executable(dir, name);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        }
        #[cfg(not(unix))]
        {
            fs::remove_file(&path).unwrap();
            fs::create_dir(&path).unwrap();
        }
        path
    }

    #[test]
    fn path_lookup_finds_ffmpeg_and_ffprobe() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        let ffmpeg = install_executable(&bin, "ffmpeg");
        let ffprobe = install_executable(&bin, "ffprobe");

        let found = discover(Some(bin.as_os_str()), &[]);

        assert_eq!(found.ffmpeg, Some(ffmpeg));
        assert_eq!(found.ffprobe, Some(ffprobe));
    }

    #[test]
    fn non_executable_path_entries_fall_back_to_standard_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let shadow = tmp.path().join("shadow");
        let fallback = tmp.path().join("fallback");
        install_non_executable(&shadow, "ffmpeg");
        install_non_executable(&shadow, "ffprobe");
        let ffmpeg = install_executable(&fallback, "ffmpeg");
        let ffprobe = install_executable(&fallback, "ffprobe");

        let found = discover(Some(shadow.as_os_str()), std::slice::from_ref(&fallback));

        assert_eq!(found.ffmpeg, Some(ffmpeg));
        assert_eq!(found.ffprobe, Some(ffprobe));
    }

    #[test]
    fn prefers_a_matching_pair_over_tools_split_between_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let first = tmp.path().join("first");
        let pair = tmp.path().join("pair");
        install_executable(&first, "ffmpeg");
        let ffmpeg = install_executable(&pair, "ffmpeg");
        let ffprobe = install_executable(&pair, "ffprobe");

        let found = discover(Some(first.as_os_str()), std::slice::from_ref(&pair));

        assert_eq!(found.ffmpeg, Some(ffmpeg));
        assert_eq!(found.ffprobe, Some(ffprobe));
    }

    #[test]
    fn keeps_separately_installed_tools_when_no_pair_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let video = tmp.path().join("video");
        let probe = tmp.path().join("probe");
        let ffmpeg = install_executable(&video, "ffmpeg");
        let ffprobe = install_executable(&probe, "ffprobe");

        let found = discover(Some(video.as_os_str()), std::slice::from_ref(&probe));

        assert_eq!(found.ffmpeg, Some(ffmpeg));
        assert_eq!(found.ffprobe, Some(ffprobe));
    }

    #[test]
    fn reports_missing_tools_without_invoking_anything() {
        let tmp = tempfile::tempdir().unwrap();
        let empty = tmp.path().join("empty");
        fs::create_dir_all(&empty).unwrap();

        let found = discover(Some(empty.as_os_str()), &[]);

        assert!(found.ffmpeg.is_none());
        assert!(found.ffprobe.is_none());
    }
}
