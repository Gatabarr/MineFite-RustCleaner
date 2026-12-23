use flate2::read::MultiGzDecoder;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek};
use std::path::Path;
use zip::ZipArchive;

const GZIP: &[u8] = b"\x1f\x8b";
const MAX_ZIP_ENTRIES: usize = 4096;
pub const EXTENSIONS: &[&str] = &["log", "txt", "gz", "gzip", "zip"];

pub fn supported(path: &Path) -> bool {
    EXTENSIONS.contains(&extension(path).as_str())
}

fn extension(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

pub fn output_name(path: &Path) -> String {
    let mut name = Path::new(path.file_name().unwrap_or_default()).to_path_buf();
    if matches!(extension(&name).as_str(), "gz" | "gzip" | "zip") {
        name.set_extension("");
    }
    let mut name = name.to_string_lossy().into_owned();
    if !matches!(extension(Path::new(&name)).as_str(), "log" | "txt") {
        if name.to_ascii_lowercase().ends_with("_log") {
            name.truncate(name.len() - 4);
        }
        name.push_str(".log");
    }
    format!("cleaned_{name}")
}

pub fn read_logs(
    path: &Path,
    mut consume: impl FnMut(&mut dyn BufRead) -> Result<(), String>,
) -> Result<(), String> {
    let file = File::open(path).map_err(|e| format!("Не удалось открыть файл — {e}"))?;
    let mut reader = BufReader::new(file);
    let header = reader.fill_buf().map_err(|e| e.to_string())?;
    let ext = extension(path);
    if header.starts_with(b"PK\x03\x04") || header.starts_with(b"PK\x05\x06") {
        return read_zip(reader, &mut consume);
    }
    if ext == "zip" && !header.starts_with(GZIP) {
        return Err("Повреждён ZIP или выбрано неверное расширение.".into());
    }
    read_log(reader, &ext, &mut consume)
}

fn read_log(
    mut reader: impl BufRead,
    ext: &str,
    consume: &mut impl FnMut(&mut dyn BufRead) -> Result<(), String>,
) -> Result<(), String> {
    if reader
        .fill_buf()
        .map_err(|e| e.to_string())?
        .starts_with(GZIP)
    {
        consume(&mut BufReader::new(MultiGzDecoder::new(reader))).map_err(|e| format!("GZIP — {e}"))
    } else if matches!(ext, "gz" | "gzip") {
        Err("Повреждён GZIP или выбрано неверное расширение.".into())
    } else {
        consume(&mut reader)
    }
}

fn read_zip(
    reader: impl Read + Seek,
    consume: &mut impl FnMut(&mut dyn BufRead) -> Result<(), String>,
) -> Result<(), String> {
    let mut archive =
        ZipArchive::new(reader).map_err(|e| format!("Не удалось прочитать ZIP — {e}"))?;
    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(format!("В ZIP больше {MAX_ZIP_ENTRIES} записей."));
    }
    let mut found = false;
    for i in 0..archive.len() {
        let entry = archive.by_index_data(i).map_err(|e| format!("ZIP — {e}"))?;
        if !entry.is_file() {
            continue;
        }
        let name = String::from_utf8_lossy(entry.name_raw());
        let ext = extension(Path::new(name.as_ref()));
        if !matches!(ext.as_str(), "log" | "txt" | "gz" | "gzip") {
            continue;
        }
        if entry.encrypted() {
            return Err(format!("ZIP — снимите пароль с файла {name}."));
        }
        let name = name.into_owned();
        let file = archive
            .by_index(i)
            .map_err(|e| format!("ZIP, {name} — {e}"))?;
        read_log(BufReader::new(file), &ext, consume).map_err(|e| format!("ZIP, {name} — {e}"))?;
        found = true;
    }
    if !found {
        return Err("В ZIP нет файлов .log, .txt, .gz или .gzip.".into());
    }
    Ok(())
}
