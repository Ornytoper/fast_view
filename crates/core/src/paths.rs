use std::path::PathBuf;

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
    use super::safe_relative;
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
}
