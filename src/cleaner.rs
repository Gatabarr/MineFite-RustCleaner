use crate::{config::Config, input};
use encoding_rs::WINDOWS_1251;
use std::borrow::Cow;
use std::fs;
use std::io::{BufRead, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::thread;

#[cfg(test)]
mod tests;

pub struct CleanResult {
    pub lines_count: usize,
    pub duplicates: usize,
    pub preview: String,
    pub out_path: String,
}

fn get_base_excluded_words() -> Vec<String> {
    let path = crate::config::get_app_dir().join("base_list.txt");
    if !path.exists() {
        let default_content = "
        ► Нажми ◄\n
        Добро пожаловать на материк Миртан\n
        Получить помощь по командам /ehelp. Подать жалобу - /report, задать вопрос - /ask.\n
        Вам доступен Фолиант Знаний! Начните исследовать мир, открыв его по команде /folio.\n
        доступ к важным системам, а так же раздел информации для новичков по пунктам.\n
        Не знаете куда пойти и какие локации есть? Откройте онлайн карту - map.minefite.net.\n
        Новичок в РП или майнкрафте? Откройте наши гайды для новичков в игре! /newinfo\n
        Если живете и играете в городе фракции, купите ключи для закрытия своих сундуков и дверей!\n
        Ключи доступны в крафте по команде /crafting, в разделе прочее!\n
        Доступна новая версия Plasmo Voice\n
        §eJourneyMap:§f Нажмите\n
        Вы не можете использовать\n
        [Земли]\n
        [АФК+]\n
        ПЭЙ ДЭЙ\n
        Откройте наше игровое меню по команде /mn! Там доступны все основные меню и быстрый\n
        [Отладка]\n
        [Оповещение] »\n
        Ты достиг нового уровня и получил очко\n
        Используйте /profile чтобы увидеть новую статистику!\n
        Вы успешно повысили уровень\n
        Поздравляем, вы достигли уровня\n
        [Заведение]\n
        [FeedbackForwardingSender]\n
        временно забанил\n
        Загрузка модели\n
        Ваш рост был изменен\n
        был кикнут администратором";
        let _ = fs::write(&path, default_content);
    }

    if let Ok(content) = fs::read_to_string(path) {
        content
            .lines()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    } else {
        vec![]
    }
}

pub fn process_log_file(
    input_path: PathBuf,
    cfg: Config,
    on_done: impl FnOnce(Result<CleanResult, String>) + Send + 'static,
) {
    thread::spawn(move || on_done(clean_file(&input_path, cfg)));
}

const MAX_LOG_BYTES: usize = 512 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 1024 * 1024;
const PREVIEW_LINES: usize = 75;

fn clean_file(input_path: &Path, mut cfg: Config) -> Result<CleanResult, String> {
    if cfg.use_base_list {
        cfg.excluded_words.extend(get_base_excluded_words());
    }
    let excluded: Vec<_> = cfg
        .excluded_words
        .iter()
        .map(|w| w.trim())
        .filter(|w| w.len() > 2)
        .collect();

    let save_dir = Path::new(cfg.save_path.trim());
    if !save_dir.is_absolute() {
        return Err("Укажите полный путь к папке сохранения в настройках.".into());
    }
    let out_path = save_dir.join(input::output_name(input_path));
    let save_error = |e| format!("Проверьте папку сохранения {} — {e}", save_dir.display());
    fs::create_dir_all(save_dir).map_err(save_error)?;
    let mut temp = tempfile::NamedTempFile::new_in(save_dir).map_err(save_error)?;
    let mut writer = BufWriter::new(temp.as_file_mut());

    let mut result = CleanResult {
        lines_count: 0,
        duplicates: 0,
        preview: String::new(),
        out_path: out_path.to_string_lossy().into_owned(),
    };
    let mut remaining = MAX_LOG_BYTES;
    let mut found_chat = false;
    input::read_logs(input_path, |reader| {
        // Сравниваем соседние исходные записи вместе со временем, отдельно в каждом логе.
        let mut previous = Vec::new();
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            let size = reader
                .take((MAX_LINE_BYTES + 1) as u64)
                .read_until(b'\n', &mut bytes)
                .map_err(|e| format!("Ошибка чтения данных — {e}"))?;
            if size == 0 {
                break;
            }
            if size > MAX_LINE_BYTES {
                return Err("Строка длиннее 1 МиБ.".into());
            }
            remaining = remaining
                .checked_sub(size)
                .ok_or("Общий размер распакованных логов больше 512 МиБ.")?;
            if bytes.contains(&0) {
                return Err("Ожидался текст в UTF-8 или Windows-1251.".into());
            }
            if bytes.last() == Some(&b'\n') {
                bytes.pop();
            }
            if bytes.last() == Some(&b'\r') {
                bytes.pop();
            }
            let raw = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
            let line = match std::str::from_utf8(raw) {
                Ok(s) => Cow::Borrowed(s),
                Err(_) => WINDOWS_1251.decode_without_bom_handling(raw).0,
            };
            let Some(msg) = message(&line) else {
                previous.clear();
                continue;
            };
            found_chat = true;
            if previous == raw {
                result.duplicates += 1;
                continue;
            }
            previous.clear();
            previous.extend_from_slice(raw);

            if excluded.iter().any(|w| msg.contains(w))
                || (cfg.remove_non_rp && msg.starts_with("((") && msg.ends_with("))"))
            {
                continue;
            }

            let separator = if result.lines_count == 0 { "" } else { "\n" };
            let spacing = if cfg.add_spaces { "\n" } else { "" };
            write!(writer, "{separator}{msg}{spacing}").map_err(save_error)?;
            let preview_line = result.lines_count * if cfg.add_spaces { 2 } else { 1 };
            if preview_line < PREVIEW_LINES {
                result.preview.push_str(separator);
                result.preview.extend(msg.chars().take(2048));
                if preview_line + 1 < PREVIEW_LINES {
                    result.preview.push_str(spacing);
                }
            }
            result.lines_count += 1;
        }
        Ok(())
    })?;

    if !found_chat {
        return Err(
            "Не найдены сообщения [CHAT] или [PM]. Выберите исходный лог Minecraft.".into(),
        );
    }
    if result.lines_count == 0 {
        return Err("Все сообщения исключены фильтрами. Проверьте настройки.".into());
    }
    writer.flush().map_err(save_error)?;
    drop(writer);
    temp.persist(&out_path).map_err(|e| save_error(e.error))?;
    Ok(result)
}

fn message(line: &str) -> Option<&str> {
    let pos = match (line.find("[CHAT]"), line.find("[PM]")) {
        (Some(c), Some(p)) => c.min(p),
        (Some(i), None) | (None, Some(i)) => i,
        _ => return None,
    };
    let mut msg = &line[pos..];
    while let Some(rest) = msg
        .strip_prefix("[CHAT]")
        .or_else(|| msg.strip_prefix("[PM]"))
    {
        msg = rest.trim();
        if let Some(rest) = msg.strip_prefix(':') {
            msg = rest.trim_start();
        }
    }
    (!msg.is_empty()).then_some(msg)
}
