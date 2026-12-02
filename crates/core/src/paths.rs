use std::path::{Path, PathBuf};

/// Свободное имя каталога рядом: `game`, `game (1)`, `game (2)`.
pub fn unique_dir(parent: &Path, stem: &str) -> PathBuf {
    let mut candidate = parent.join(stem);
    let mut index = 1;
    while candidate.exists() {
        candidate = parent.join(format!("{stem} ({index})"));
        index += 1;
    }
    candidate
}

/// Защита от path traversal: только относительные пути без `..`,
/// абсолютных компонент и обратных слэшей.
pub fn safe_relative(name: &str) -> Result<PathBuf, String> {
    let mut result = PathBuf::new();

    for component in name.split('/') {
        if component.is_empty() || component == "." {
            continue;
        }
        if component == ".." {
            return Err(format!("небезопасный путь в архиве: {name}"));
        }
        if component.contains('\\') || component.contains(':') {
            return Err(format!("небезопасный путь в архиве: {name}"));
        }
        result.push(component);
    }

    if result.as_os_str().is_empty() {
        return Err(format!("пустое имя файла в архиве: {name}"));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::{safe_relative, unique_dir};
    use std::path::PathBuf;

    #[test]
    fn accepts_normal_paths() {
        assert_eq!(
            safe_relative("game/script.rpy").unwrap(),
            PathBuf::from("game/script.rpy")
        );
        assert_eq!(
            safe_relative("./a//b.txt").unwrap(),
            PathBuf::from("a/b.txt")
        );
    }

    #[test]
    fn rejects_traversal() {
        assert!(safe_relative("../evil").is_err());
        assert!(safe_relative("a/../../b").is_err());
        assert!(safe_relative("..").is_err());
        assert!(safe_relative("a\\b").is_err());
        assert!(safe_relative("C:/x").is_err());
    }

    #[test]
    fn unique_dir_avoids_collisions() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path();

        assert_eq!(unique_dir(parent, "game"), parent.join("game"));

        std::fs::create_dir(parent.join("game")).unwrap();
        assert_eq!(unique_dir(parent, "game"), parent.join("game (1)"));

        std::fs::create_dir(parent.join("game (1)")).unwrap();
        assert_eq!(unique_dir(parent, "game"), parent.join("game (2)"));
    }
}
