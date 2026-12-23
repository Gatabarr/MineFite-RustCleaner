use super::*;
use flate2::{Compression, write::GzEncoder};
use std::io::Cursor;
use tempfile::tempdir;
use zip::{ZipWriter, write::SimpleFileOptions};

fn settings(dir: &Path) -> Config {
    Config {
        save_path: dir.to_string_lossy().into_owned(),
        use_base_list: false,
        ..Config::default()
    }
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

fn zip_bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in files {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn removes_only_adjacent_identical_records_within_one_log() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("log.txt");
    let row = "[11:00:00] [Render thread/INFO]: [System] [CHAT] [PM] Привет";
    let next = row.replace("11:00:00", "11:00:01");
    let content = format!("\u{feff}{row}\r\n{row}\r\n{row}\n{next}\n[CHAT]: Ответ\n{next}");
    fs::write(&path, &content).unwrap();
    let result = clean_file(&path, settings(dir.path())).unwrap();
    assert_eq!((result.lines_count, result.duplicates), (4, 2));
    assert_eq!(result.preview, "Привет\nПривет\nОтвет\nПривет");
    assert_eq!(fs::read_to_string(result.out_path).unwrap(), result.preview);
    assert_eq!(fs::read_to_string(path).unwrap(), content);
}

#[test]
fn reads_concatenated_gzip_members_and_windows_1251() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("2026-12-22-4_log.GZ");
    let mut bytes = gzip("[CHAT] Первая\n".as_bytes());
    bytes.extend(gzip(&WINDOWS_1251.encode("[PM]: Вторая").0));
    fs::write(&path, bytes).unwrap();
    let result = clean_file(&path, settings(dir.path())).unwrap();
    assert!(result.out_path.ends_with("cleaned_2026-12-22-4.log"));
    assert_eq!(result.preview, "Первая\nВторая");
}

#[test]
fn zip_reads_logs_in_order_without_extracting_or_deduplicating_across_files() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("logs.ZIP");
    let data = zip_bytes(&[
        ("logs/one.LOG", b"[CHAT] A\n[CHAT] A\n"),
        ("icon.png", b"\0\0"),
        ("logs/two.txt", b"[CHAT] A\n"),
        ("logs/three.log.gz", &gzip(b"[PM] B\n[PM] B\n")),
    ]);
    fs::write(&path, data).unwrap();
    let result = clean_file(&path, settings(dir.path())).unwrap();
    assert_eq!(result.preview, "A\nA\nB");
    assert_eq!((result.lines_count, result.duplicates), (3, 2));
    assert!(!dir.path().join("logs").exists());
    assert!(result.out_path.ends_with("cleaned_logs.log"));
}

#[test]
fn filters_and_spacing_apply_to_output_and_preview() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("latest.log");
    let mut cfg = settings(dir.path());
    cfg.add_spaces = true;
    cfg.remove_non_rp = true;
    let input =
        "INFO\n[CHAT] ((skip))\n[CHAT] [Чат фракции] skip\n[CHAT] Hi\n[CHAT] Hi\n[PM] there";
    fs::write(&path, gzip(input.as_bytes())).unwrap();
    let result = clean_file(&path, cfg).unwrap();
    assert_eq!(result.lines_count, 2);
    assert_eq!(result.preview, "Hi\n\nthere\n");
    assert_eq!(fs::read_to_string(result.out_path).unwrap(), result.preview);
}

#[test]
fn invalid_archives_do_not_replace_previous_output() {
    let dir = tempdir().unwrap();
    let output = dir.path().join("cleaned_latest.log");
    fs::write(&output, "existing").unwrap();
    let mut truncated = gzip(b"[CHAT] partial\n");
    truncated.truncate(truncated.len() - 3);
    for (name, bytes, error) in [
        ("latest.log.gz", truncated.clone(), "GZIP"),
        ("latest.gzip", b"bad".to_vec(), "GZIP"),
        ("latest.zip", b"PK\x03\x04bad".to_vec(), "ZIP"),
        (
            "latest.zip",
            zip_bytes(&[("image.png", b"data")]),
            "нет файлов",
        ),
        (
            "latest.zip",
            zip_bytes(&[("a.log", b"[CHAT] partial\n"), ("b.gz", &truncated)]),
            "b.gz",
        ),
    ] {
        let path = dir.path().join(name);
        fs::write(&path, bytes).unwrap();
        let err = clean_file(&path, settings(dir.path())).err().unwrap();
        assert!(err.contains(error), "{err}");
        assert_eq!(fs::read_to_string(&output).unwrap(), "existing");
    }
}

#[test]
fn empty_filtered_binary_and_oversized_input_report_an_error() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("latest.log");
    for (data, error) in [
        ("INFO".to_owned(), "Не найдены"),
        ("[CHAT] [Чат фракции]".to_owned(), "фильтрами"),
        ("\0[CHAT] no".to_owned(), "UTF-8"),
        ("a".repeat(MAX_LINE_BYTES + 1), "длиннее"),
    ] {
        fs::write(&path, data).unwrap();
        let err = clean_file(&path, settings(dir.path())).err().unwrap();
        assert!(err.contains(error), "{err}");
        assert!(!dir.path().join("cleaned_latest.log").exists());
    }
}

#[test]
fn preview_is_bounded_and_repeated_runs_replace_instead_of_append() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("latest.log");
    let input: String = (0..100).map(|i| format!("[CHAT] {i}\n")).collect();
    fs::write(&path, input).unwrap();
    for _ in 0..2 {
        let result = clean_file(&path, settings(dir.path())).unwrap();
        assert_eq!(result.preview.lines().count(), 75);
        assert_eq!(result.lines_count, 100);
        assert_eq!(
            fs::read_to_string(result.out_path).unwrap().lines().count(),
            100
        );
    }
}

#[test]
fn picker_and_drop_accept_the_same_log_extensions() {
    for name in ["log.txt", "latest.LOG", "a_log.GZ", "a.Gzip", "logs.Zip"] {
        assert!(input::supported(Path::new(name)), "{name}");
    }
    assert!(!input::supported(Path::new("log.zip.exe")));
    assert_eq!(input::output_name(Path::new("a.log.gz")), "cleaned_a.log");
    assert_eq!(input::output_name(Path::new("a.txt.GZIP")), "cleaned_a.txt");
}

#[test]
fn invalid_save_location_is_reported_without_touching_input() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("latest.log");
    fs::write(&path, "[CHAT] A").unwrap();
    let error = clean_file(&path, settings(&path)).err().unwrap();
    assert!(error.contains("папку сохранения"));
    assert_eq!(fs::read_to_string(path).unwrap(), "[CHAT] A");
}
