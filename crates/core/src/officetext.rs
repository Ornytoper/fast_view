//! Нативное извлечение текста из офисных форматов — без LibreOffice.
//!
//! Это фолбэк-режим: текст виден без форматирования и картинок. Полный
//! постраничный рендер по-прежнему делает LibreOffice → PDF, когда он найден.
//!
//! Поддерживаются: docx/docm/dotx/dotm (zip + word/document.xml),
//! odt/ott (zip + content.xml), pptx (zip + ppt/slides/*.xml) и RTF
//! (собственный парсер).

use std::{io::Read, path::Path};

/// Ограничение на объём извлечённого текста: превью не должно съедать память.
const MAX_TEXT_BYTES: usize = 1024 * 1024;

/// Потолок входного размера RTF: файл читается в память целиком, а
/// превью не должно съедать сотни мегабайт.
const MAX_RTF_INPUT_BYTES: u64 = 256 * 1024 * 1024;

/// Потолок числа слайдов pptx: каждый слайд переоткрывает zip-архив,
/// поэтому «архив» с сотнями тысяч слайдов не должен порождать
/// столько же открытий (I/O-усиление).
const MAX_PPTX_SLIDES: usize = 2000;

/// Извлекает текст из офисного документа. Возвращает текст и признак,
/// что он был обрезан лимитом.
pub fn extract_office_text(path: &Path, ext: &str) -> Result<(String, bool), String> {
    match ext {
        "docx" | "docm" | "dotx" | "dotm" => extract_docx(path),
        "odt" | "ott" => extract_odt(path),
        "pptx" => extract_pptx(path),
        "rtf" => extract_rtf(path),
        _ => Err(format!("нет нативного ридера для .{ext}")),
    }
}

/// Читает файл из zip-архива в строку (с запасом на сжатие).
fn zip_read(path: &Path, name: &str) -> Result<String, String> {
    use zip::ZipArchive;

    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut archive = ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut entry = archive.by_name(name).map_err(|e| format!("{name}: {e}"))?;

    let mut bytes = Vec::new();
    entry
        .by_ref()
        .take((MAX_TEXT_BYTES * 8 + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_TEXT_BYTES * 8 {
        return Err("документ слишком большой для извлечения текста".into());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

// --- Минимальный потоковый сканер XML --------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Piece<'a> {
    /// `<name ...>`
    Open(&'a str),
    /// `</name>`
    Close(&'a str),
    /// `<name ... />`
    Empty(&'a str),
    /// Текст между тегами.
    Text(&'a str),
}

/// Разбивает XML на поток тегов и текста. «Битый» XML не ломает сканер:
/// нераспознанное становится текстом.
fn xml_pieces(xml: &str) -> Vec<Piece<'_>> {
    let bytes = xml.as_bytes();
    let mut pieces = Vec::new();
    let mut cursor = 0usize;

    while cursor < xml.len() {
        if bytes[cursor] != b'<' {
            let stop = xml[cursor..]
                .find('<')
                .map(|offset| cursor + offset)
                .unwrap_or(xml.len());
            pieces.push(Piece::Text(&xml[cursor..stop]));
            cursor = stop;
            continue;
        }

        let Some(close_offset) = xml[cursor..].find('>') else {
            pieces.push(Piece::Text(&xml[cursor..]));
            break;
        };
        let raw = &xml[cursor + 1..cursor + close_offset];
        let (closing, name_part) = if let Some(rest) = raw.strip_prefix('/') {
            (true, rest)
        } else {
            (false, raw)
        };
        let self_closing = name_part.trim_end().ends_with('/');
        let name_part = name_part.trim_end().trim_end_matches('/');
        let name_end = name_part
            .find(|ch: char| ch.is_whitespace())
            .unwrap_or(name_part.len());
        let name = &name_part[..name_end];

        if name.is_empty() {
            // Не тег, а просто "<" в тексте.
            pieces.push(Piece::Text("<"));
            cursor += 1;
            continue;
        }

        // Имя — срез исходной строки: без аллокаций и без утечки на
        // каждый просмотренный документ.
        let piece = if closing {
            Piece::Close(name)
        } else if self_closing {
            Piece::Empty(name)
        } else {
            Piece::Open(name)
        };
        pieces.push(piece);
        cursor += close_offset + 1;
    }

    pieces
}

/// Собирает текст абзацев из потока тегов: всё текстовое содержимое внутри
/// `<para_tag>`, спец-теги превращаются в пробел/таб/перевод строки.
fn xml_paragraphs(xml: &str, para_tag: &str) -> String {
    let mut out = String::new();
    let mut in_paragraph = false;
    let mut in_field_code = false;

    for piece in xml_pieces(xml) {
        match piece {
            Piece::Open(name) if name == para_tag => in_paragraph = true,
            Piece::Close(name) if name == para_tag => {
                in_paragraph = false;
                out.push('\n');
            }
            Piece::Empty(name) if name == para_tag => {
                in_paragraph = false;
                out.push('\n');
            }
            Piece::Open("w:instrText") => in_field_code = true,
            Piece::Close("w:instrText") => in_field_code = false,
            Piece::Open(_) | Piece::Empty(_) | Piece::Close(_) => {
                let name = match piece {
                    Piece::Open(name) | Piece::Close(name) | Piece::Empty(name) => name,
                    Piece::Text(_) => unreachable!(),
                };
                if !in_paragraph {
                    continue;
                }
                match name {
                    "w:tab" | "text:tab" => out.push('\t'),
                    "text:s" => out.push(' '),
                    "w:br" | "a:br" => out.push('\n'),
                    _ => {}
                }
            }
            Piece::Text(text) => {
                if in_paragraph && !in_field_code {
                    out.push_str(&decode_entities(text));
                }
            }
        }
    }

    if out.len() > MAX_TEXT_BYTES {
        out.truncate(MAX_TEXT_BYTES);
    }
    out.trim_end().to_string()
}

/// Декодирует базовые XML-сущности.
fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }

    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        rest = &rest[index..];
        let semicolon = rest.find(';').unwrap_or(rest.len());
        if semicolon == 0 || semicolon > 10 {
            out.push('&');
            rest = &rest[1..];
            continue;
        }
        let entity = &rest[1..semicolon];
        let decoded = match entity {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            other => other
                .strip_prefix('#')
                .and_then(|code| {
                    if let Some(hex) = code.strip_prefix('x').or_else(|| code.strip_prefix('X')) {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        code.parse::<u32>().ok()
                    }
                })
                .and_then(char::from_u32),
        };
        match decoded {
            Some(ch) => {
                out.push(ch);
                rest = &rest[semicolon + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn extract_docx(path: &Path) -> Result<(String, bool), String> {
    let xml = zip_read(path, "word/document.xml")?;
    let text = xml_paragraphs(&xml, "w:p");
    ok_or_empty(text)
}

fn extract_odt(path: &Path) -> Result<(String, bool), String> {
    let xml = zip_read(path, "content.xml")?;
    let text = xml_paragraphs(&xml, "text:p");
    ok_or_empty(text)
}

fn extract_pptx(path: &Path) -> Result<(String, bool), String> {
    use zip::ZipArchive;

    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let archive = ZipArchive::new(file).map_err(|e| e.to_string())?;

    // Слайды в порядке номеров.
    let mut slides: Vec<(u32, String)> = archive
        .file_names()
        .filter_map(|entry| {
            let name = entry.ok()?;
            let rest = name.strip_prefix("ppt/slides/slide")?;
            let number: u32 = rest.strip_suffix(".xml")?.parse().ok()?;
            Some((number, name.into_owned()))
        })
        .collect();
    slides.sort_by_key(|(number, _)| *number);

    let mut out = String::new();
    for (index, (_, name)) in slides.iter().enumerate() {
        if index >= MAX_PPTX_SLIDES {
            break;
        }
        if index > 0 {
            out.push_str("\n\n");
        }
        out.push_str(&format!("— {} —\n", index + 1));
        let xml = zip_read(path, name)?;
        let text = xml_paragraphs(&xml, "a:p");
        out.push_str(&text);

        if out.len() > MAX_TEXT_BYTES {
            out.truncate(MAX_TEXT_BYTES);
            break;
        }
    }

    ok_or_empty(out)
}

fn ok_or_empty(text: String) -> Result<(String, bool), String> {
    let truncated = text.len() >= MAX_TEXT_BYTES;
    if text.trim().is_empty() {
        return Err("в документе не нашлось текста".into());
    }
    Ok((text, truncated))
}

// --- RTF --------------------------------------------------------------------

/// Мини-парсер RTF: текст, абзацы, табы, unicode-символы. Служебные
/// группы (шрифты, стили, картинки, колонтитулы) пропускаются.
pub fn extract_rtf(path: &Path) -> Result<(String, bool), String> {
    // Размер проверяем через metadata до чтения: fs::read тащит в память
    // весь файл, даже когда он в разы больше разумного для превью.
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > MAX_RTF_INPUT_BYTES {
        return Err("RTF-файл слишком большой для извлечения текста".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if !bytes.starts_with(b"{\\rtf") {
        return Err("это не RTF-файл".into());
    }

    // Кодировка ANSI-байтов задается \ansicpgNNNN в заголовке.
    // encoding_rs знает метки «cp1251»/«windows-1251», но не «1251».
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).into_owned();
    let ansi = head
        .split("ansicpg")
        .nth(1)
        .and_then(|rest| rest.chars().take(4).collect::<String>().parse::<u16>().ok())
        .map(|code| {
            let cp = format!("cp{code}").into_bytes();
            let win = format!("windows-{code}").into_bytes();
            encoding_rs::Encoding::for_label(&cp).or_else(|| encoding_rs::Encoding::for_label(&win))
        })
        .unwrap_or(None)
        .unwrap_or(encoding_rs::WINDOWS_1252);

    let mut out = String::new();

    // Состояние: глубина групп и уровень «пропускаемой» группы.
    let mut depth = 0usize;
    let mut skip_until: Option<usize> = None;
    // Сколько fallback-символов после \uN пропустить (\ucN, по умолчанию 1).
    let mut ucskip: usize = 1;
    let mut pending_skip = 0usize;

    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        match byte {
            b'{' => {
                depth += 1;
                index += 1;
            }
            b'}' => {
                // Группа-пропуск кончается сама.
                if skip_until.is_some_and(|until| until >= depth) {
                    skip_until = None;
                }
                depth = depth.saturating_sub(1);
                index += 1;
            }
            b'\\' => {
                let rest = &bytes[index..];

                // Fallback после \uN: \'hh и одиночные символы пропускаются,
                // любой другой токен завершает последовательность.
                if pending_skip > 0 && skip_until.is_none() {
                    match byte {
                        _ if rest.get(1) == Some(&b'\'') => {
                            index += rest.len().min(4);
                            pending_skip -= 1;
                            continue;
                        }
                        b'\\' | b'{' | b'}' => pending_skip = 0,
                        _ => {
                            index += 1;
                            pending_skip -= 1;
                            continue;
                        }
                    }
                }

                let (word, param, consumed) = parse_control(rest);
                index += consumed;

                if let Some(word) = word {
                    // Начало группы-пропуска: {\*\...} или {\fonttbl ...}.
                    if param.is_none() && SKIP_WORDS.contains(&word) {
                        skip_until = Some(depth);
                    } else if skip_until.is_none() {
                        match word {
                            "par" | "line" => out.push('\n'),
                            "tab" => out.push('\t'),
                            "emdash" => out.push('—'),
                            "endash" => out.push('–'),
                            "lquote" => out.push('‘'),
                            "rquote" => out.push('’'),
                            "ldblquote" => out.push('«'),
                            "rdblquote" => out.push('»'),
                            "bullet" => out.push('•'),
                            "uc" => ucskip = param.unwrap_or(1).max(0) as usize,
                            "u" => {
                                // Отрицательные значения — дополнительная плоскость.
                                let code = param.unwrap_or(0);
                                let real = if code < 0 { 65536 + code } else { code };
                                if let Some(ch) = char::from_u32(real.max(0) as u32) {
                                    out.push(ch);
                                }
                                pending_skip = ucskip;
                            }
                            "'" => {
                                // \'hh — ANSI-байт в текущей кодировке.
                                let hex = rest.get(2..4).and_then(|pair| {
                                    std::str::from_utf8(pair)
                                        .ok()
                                        .and_then(|text| u8::from_str_radix(text, 16).ok())
                                });
                                if let Some(value) = hex {
                                    push_ansi_byte(&mut out, ansi, value);
                                }
                            }
                            _ => {}
                        }
                    }
                } else if param.is_none() && skip_until.is_none() {
                    // \{ \} \\ — экранированные символы выводятся как есть.
                    // Одиночный бэкслэш в конце файла: rest длиной 1,
                    // rest[1] паниковал бы.
                    if let Some(&b) = rest.get(1) {
                        out.push(b as char);
                    }
                }
            }
            _ => {
                if let Some(until) = skip_until {
                    if depth >= until {
                        index += 1;
                        continue;
                    }
                    skip_until = None;
                }
                if pending_skip > 0 {
                    // Fallback-символ после \uN пропускается.
                    index += 1;
                    pending_skip -= 1;
                    continue;
                }
                if byte < 0x80 {
                    out.push(byte as char);
                    index += 1;
                } else {
                    // ANSI-байты идут подряд — декодируем их вместе.
                    let mut len = 1;
                    while index + len < bytes.len() && bytes[index + len] >= 0x80 {
                        len += 1;
                    }
                    let (text, _, had_errors) = ansi.decode(&bytes[index..index + len]);
                    if !had_errors {
                        out.push_str(&text);
                    }
                    index += len;
                }
            }
        }

        if out.len() > MAX_TEXT_BYTES {
            out.truncate(MAX_TEXT_BYTES);
            break;
        }
    }

    ok_or_empty(out)
}

fn push_ansi_byte(out: &mut String, encoding: &'static encoding_rs::Encoding, value: u8) {
    let bytes = [value];
    let (text, _, had_errors) = encoding.decode(&bytes);
    if !had_errors {
        out.push_str(&text);
    }
}

/// `\word[-N][ ]`, `\'hh`, `\*`, `\{`, `\}` — возвращает (слово, параметр, длина).
fn parse_control(bytes: &[u8]) -> (Option<&str>, Option<i32>, usize) {
    if bytes.len() < 2 {
        return (None, None, bytes.len());
    }
    let second = bytes[1];
    match second {
        b'\\' | b'{' | b'}' => (None, None, 2), // экранированный символ
        b'*' => (Some("*"), None, 2),
        b'\'' => (Some("'"), None, bytes.len().min(4)),
        b'0'..=b'9' | b'-' => {
            let mut end = 1;
            if bytes[end] == b'-' {
                end += 1;
            }
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            let value: i32 = std::str::from_utf8(&bytes[1..end])
                .ok()
                .and_then(|text| text.parse().ok())
                .unwrap_or(0);
            (None, Some(value), end)
        }
        _ => {
            let mut end = 1;
            while end < bytes.len() && bytes[end].is_ascii_alphabetic() {
                end += 1;
            }
            let word = std::str::from_utf8(&bytes[1..end]).unwrap_or("");
            if end >= bytes.len() {
                return (Some(word), None, end);
            }
            // Параметр может следовать за словом. Дефис может оказаться
            // последним байтом файла — за границу среза не читаем.
            let mut cursor = end;
            if cursor < bytes.len() && bytes[cursor] == b'-' {
                cursor += 1;
            }
            if cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                    cursor += 1;
                }
                let param: i32 = std::str::from_utf8(&bytes[end..cursor])
                    .ok()
                    .and_then(|text| text.parse().ok())
                    .unwrap_or(0);
                // Разделитель — один пробел, он часть токена.
                if cursor < bytes.len() && bytes[cursor] == b' ' {
                    cursor += 1;
                }
                (Some(word), Some(param), cursor)
            } else {
                // Без параметра: разделитель (пробел) — часть токена.
                if bytes[end] == b' ' {
                    end += 1;
                }
                (Some(word), None, end)
            }
        }
    }
}

/// Группы-назначения, текст которых не показывается.
const SKIP_WORDS: &[&str] = &[
    "*",
    "fonttbl",
    "colortbl",
    "stylesheet",
    "info",
    "pict",
    "object",
    "header",
    "footer",
    "footerf",
    "footerl",
    "footerr",
    "headerf",
    "headerl",
    "headerr",
    "generator",
    "themedata",
    "colorschememapping",
    "datastore",
    "listtable",
    "listoverridetable",
    "rsidtbl",
    "latentstyles",
    "datafield",
    "relaxng",
    "xmlnstbl",
    "pgptbl",
    "aftncn",
    "aftnsep",
    "aftnstart",
    "ftnsep",
    "bkmkstart",
    "bkmkend",
    "shpinst",
    "nonshppict",
    "panose",
    "fldinst",
    "private",
    "wgrffmtfilter",
    "template",
    "xmlinst",
    "objclass",
    "defchp",
    "defpap",
    "listtext",
    "nesttableprops",
    "filetbl",
    "flddata",
    "pn",
    "do",
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn make_zip(path: &Path, files: &[(&str, &str)]) {
        let file = std::fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        for (name, content) in files {
            writer
                .start_file::<_, ()>(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn docx_text_is_extracted() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("doc.docx");
        make_zip(
            &path,
            &[(
                "word/document.xml",
                "<?xml version=\"1.0\"?><w:document><w:body><w:p><w:r><w:t>Привет &amp; пока</w:t></w:r></w:p><w:p><w:r><w:t>Вторая строка</w:t></w:r></w:p></w:body></w:document>",
            )],
        );

        let (text, truncated) = extract_office_text(&path, "docx").unwrap();
        assert!(!truncated);
        assert!(text.contains("Привет & пока"));
        assert!(text.contains("Вторая строка"));
        assert_eq!(text.lines().count(), 2, "{text:?}");
    }

    #[test]
    fn docx_prefix_tags_do_not_confuse() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("doc.docx");
        // <w:proofErr> и <w:tab/> не должны ломать разбор <w:p>/<w:t>.
        make_zip(
            &path,
            &[(
                "word/document.xml",
                "<w:document><w:body><w:proofErr w:first=\"1\"/><w:p><w:r><w:t>текст</w:t><w:tab/><w:t>далее</w:t></w:r></w:p></w:body></w:document>",
            )],
        );

        let (text, _) = extract_office_text(&path, "docx").unwrap();
        assert!(text.contains("текст"), "{text:?}");
        assert!(text.contains("далее"), "{text:?}");
        assert!(text.contains('\t'), "{text:?}");
    }

    #[test]
    fn odt_text_is_extracted() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("doc.odt");
        make_zip(
            &path,
            &[(
                "content.xml",
                "<office:document-content><office:body><text:p>Заголовок<text:span> с деталями</text:span></text:p><text:p>вторая</text:p></office:body></office:document-content>",
            )],
        );

        let (text, _) = extract_office_text(&path, "odt").unwrap();
        assert!(text.contains("Заголовок с деталями"), "{text:?}");
        assert!(text.contains("вторая"));
    }

    #[test]
    fn entities_are_decoded() {
        assert_eq!(decode_entities("&lt;b&gt; &amp; &#65; &#x42;"), "<b> & A B");
        assert_eq!(decode_entities("a & b"), "a & b");
        assert_eq!(decode_entities("&unknown;"), "&unknown;");
    }

    #[test]
    fn rtf_text_and_unicode() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("doc.rtf");
        std::fs::write(
            &path,
            "{\\rtf1\\ansi{\\fonttbl{\\f0 Times;}}\\ansicpg1251\\uc1\r\n\\par \\u1055?\\u1088?\\tab \\u1082?\\u1086?\\u1085?\\u1077?\\u1094?\\par}",
        )
        .unwrap();

        let (text, _) = extract_rtf(&path).unwrap();
        assert!(text.contains("Пр"), "{text:?}");
        assert!(text.contains("конец"), "{text:?}");
        assert!(text.contains('\t'), "{text:?}");
    }

    #[test]
    fn rtf_ansi_escapes_decode() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("doc.rtf");
        // \'d1\'f2 = «Ст» в cp1251.
        std::fs::write(
            &path,
            "{\\rtf1\\ansi\\ansicpg1251 \\'d1\\'f2\\'f0\\'ee\\'ea\\u2261\\'bd}",
        )
        .unwrap();

        let (text, _) = extract_rtf(&path).unwrap();
        assert!(text.contains("Строк"), "{text:?}");
        // После \u2261 (≡) fallback \'bd пропускается.
        assert!(!text.contains("н≡н"), "{text:?}");
    }

    #[test]
    fn rtf_skips_service_groups() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("doc.rtf");
        std::fs::write(
            &path,
            "{\\rtf1\\ansi{\\generator Riched}{\\info{\\title Secret Title}}body{\\pict abc}}",
        )
        .unwrap();

        let (text, _) = extract_rtf(&path).unwrap();
        assert!(!text.contains("Riched"), "{text:?}");
        assert!(!text.contains("Secret"), "{text:?}");
        assert!(!text.contains("abc"), "{text:?}");
        assert!(text.contains("body"), "{text:?}");
    }

    #[test]
    fn rtf_escapes_are_literal() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("doc.rtf");
        std::fs::write(&path, "{\\rtf1\\ansi a\\{b\\}c\\\\d}").unwrap();

        let (text, _) = extract_rtf(&path).unwrap();
        // \{ \} \\ — это скобки и бэкслеш в тексте.
        assert!(text.contains("{b}c"), "{text:?}");
    }

    #[test]
    fn rtf_trailing_backslash_does_not_panic() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("doc.rtf");
        // Файл обрывается на одиночном бэкслеше: раньше rest[1]
        // паниковал бы (panic="abort" ронял бы весь процесс).
        std::fs::write(&path, "{\\rtf1 abc\\").unwrap();

        let (text, _) = extract_rtf(&path).unwrap();
        assert!(text.contains("abc"), "{text:?}");
    }

    #[test]
    fn rtf_dash_at_eof_does_not_panic() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("doc.rtf");
        // Дефис — последний байт файла: parse_control читал бы
        // bytes[cursor] за границей среза.
        for rtf in [r"{\rtf1\par-", r"{\rtf1\u-"] {
            std::fs::write(&path, rtf).unwrap();
            // Паника здесь уронила бы тест; Ok/Err допустимы оба.
            let _ = extract_rtf(&path);
        }
    }

    #[test]
    fn rtf_oversize_input_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("big.rtf");
        // Разреженный файл: metadata сообщает большой размер, а данные
        // не записаны — лимит должен сработать до чтения.
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(MAX_RTF_INPUT_BYTES + 1).unwrap();

        assert!(extract_rtf(&path).is_err());
    }

    #[test]
    fn pptx_slides_in_order() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("slides.pptx");
        make_zip(
            &path,
            &[
                (
                    "ppt/slides/slide2.xml",
                    "<p:sld><a:p><a:t>Второй</a:t></a:p></p:sld>",
                ),
                (
                    "ppt/slides/slide1.xml",
                    "<p:sld><a:p><a:t>Первый</a:t></a:p></p:sld>",
                ),
            ],
        );

        let (text, _) = extract_office_text(&path, "pptx").unwrap();
        let first = text.find("Первый").expect("первый слайд");
        let second = text.find("Второй").expect("второй слайд");
        assert!(first < second, "{text:?}");
    }

    #[test]
    fn unsupported_ext_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("doc.doc");
        std::fs::write(&path, b"legacy").unwrap();
        assert!(extract_office_text(&path, "doc").is_err());
    }
}
