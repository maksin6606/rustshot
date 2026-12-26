use image::RgbaImage;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::core::HSTRING;

fn werr(err: windows::core::Error) -> String {
    format!("{err}")
}

/// Инициализация WinRT для OCR (безопасно вызывать повторно).
fn init_winrt() -> Result<bool, String> {
    unsafe {
        match RoInitialize(RO_INIT_MULTITHREADED) {
            Ok(()) => Ok(true),
            Err(e) => {
                let code = e.code().0 as u32;
                // RPC_E_CHANGED_MODE = апартамент уже инициализирован иначе — это нормально
                if code == 0x8001_0106 {
                    Ok(false)
                } else {
                    Err(format!("RoInitialize: 0x{code:08X}"))
                }
            }
        }
    }
}

fn finish_winrt(initialized: bool) {
    if initialized {
        unsafe { RoUninitialize() };
    }
}

fn engine_tag(engine: &OcrEngine) -> String {
    engine
        .RecognizerLanguage()
        .ok()
        .and_then(|l| l.LanguageTag().ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Все доступные движки OCR, без дублей по языку. Русский первым: профиль Windows
/// часто выставлен в en-US, и он превращает кириллицу в "He yaanocb 3anycTVITb".
fn all_engines() -> Vec<OcrEngine> {
    let mut out: Vec<OcrEngine> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut push = |engine: OcrEngine| {
        let tag = engine_tag(&engine);
        if !seen.contains(&tag) {
            seen.push(tag);
            out.push(engine);
        }
    };

    if let Ok(lang) = Language::CreateLanguage(&HSTRING::from("ru-RU")) {
        if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
            push(engine);
        }
    }
    if let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
        push(engine);
    }
    for tag in ["en-US", "zh-Hans-CN", "zh-Hant-TW", "ja-JP", "ko-KR"] {
        let Ok(lang) = Language::CreateLanguage(&HSTRING::from(tag)) else {
            continue;
        };
        if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
            push(engine);
        }
    }
    if let Ok(langs) = OcrEngine::AvailableRecognizerLanguages() {
        for i in 0..langs.Size().unwrap_or(0) {
            if let Ok(lang) = langs.GetAt(i) {
                if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
                    push(engine);
                }
            }
        }
    }
    out
}

#[derive(Clone)]
struct WordBox {
    text: String,
    /// Нормализованный центр слова по X (0..1 ширины картинки).
    x: f32,
}

#[derive(Clone)]
struct LineBox {
    /// Нормализованный центр строки по Y (0..1 высоты картинки).
    y: f32,
    words: Vec<WordBox>,
    text: String,
}

struct Candidate {
    tag: String,
    lines: Vec<LineBox>,
    score: i32,
}

/// Распознаёт текст в RGBA-картинке. На смешанных Russian+English кадрах строчно
/// собирает лучший результат от разных движков: русский читает кириллицу,
/// английский — латиницу, включая имена и заголовки программ.
pub fn ocr_rgba(img: &RgbaImage) -> Result<String, String> {
    let initialized = init_winrt()?;
    let res = (|| {
        let engines = all_engines();
        if engines.is_empty() {
            return Err("Windows OCR недоступен: нет языкового пакета распознавания".to_string());
        }

        let padded = pad_for_ocr(img, 24);
        let prepared = upscale_for_ocr(&padded);
        let mut candidates: Vec<Candidate> = Vec::new();

        for engine in &engines {
            let tag = engine_tag(engine);
            for variant in [&padded, &prepared] {
                if let Ok(lines) = recognize_lines(engine, variant) {
                    let text = lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
                    let score = score_text(&text, &tag);
                    candidates.push(Candidate { tag: tag.clone(), lines, score });
                }
            }
        }

        let Some(primary_idx) = (0..candidates.len()).max_by_key(|&i| candidates[i].score) else {
            return Err("OCR не распознал текст".to_string());
        };
        let primary = &candidates[primary_idx];
        if std::env::var_os("RUSTSHOT_OCR_DEBUG").is_some() {
            for (ci, c) in candidates.iter().enumerate() {
                eprintln!("cand[{ci}] {} score={} lines={}", c.tag, c.score, c.lines.len());
                for l in &c.lines {
                    eprintln!("  y={:.4} | {}", l.y, l.text);
                }
            }
            eprintln!("primary={}", primary.tag);
        }
        let tol = 0.012f32;
        let mut merged: Vec<String> = Vec::with_capacity(primary.lines.len());

        for pline in &primary.lines {
            let yn = pline.y;
            let primary_line = &pline.text;

            // Все строки на этой же высоте, от всех кандидатов.
            let mut peers: Vec<(&str, &LineBox)> = Vec::new();
            for cand in &candidates {
                if let Some(line) = cand
                    .lines
                    .iter()
                    .filter(|l| (l.y - yn).abs() <= tol)
                    .min_by(|a, b| (a.y - yn).abs().total_cmp(&(b.y - yn).abs()))
                {
                    peers.push((cand.tag.as_str(), line));
                }
            }

            let mut best_line = primary_line.clone();
            let mut best_val = score_text(primary_line, &primary.tag);
            let mut best_words: Option<&LineBox> = None;
            for &(tag, line) in &peers {
                let mut val = score_text(&line.text, tag);

                // Смешанные кадры: русский движок коверкает латиницу ("Proxy" -> "Рюху",
                // "Revolution Idle" -> "Rev01ution Ic11e"), английский коверкает
                // кириллицу ("проверка" -> "npoBepKa"). Решаем по строке.
                let primary_is_ru = primary.tag.starts_with("ru");
                let cand_is_ru = tag.starts_with("ru");
                if cand_is_ru != primary_is_ru {
                    let (en_line, ru_line) = if primary_is_ru {
                        (line.text.as_str(), primary_line.as_str())
                    } else {
                        (primary_line.as_str(), line.text.as_str())
                    };
                    let en_clean = count_latin_letters(en_line) >= 3
                        && count_cyrillic_letters(en_line) == 0
                        && latin_garble_markers(en_line) == 0
                        && latin_plausibility(en_line) >= 1.0;
                    if en_clean && !has_common_ru_word(ru_line) {
                        if cand_is_ru { val -= 200; } else { val += 200; }
                    } else if has_clear_ru_word(ru_line) || latin_garble_markers(en_line) > 0 {
                        if cand_is_ru { val += 200; } else { val -= 200; }
                    }
                }

                if val > best_val {
                    best_val = val;
                    best_line = line.text.clone();
                    best_words = Some(line);
                }
            }

            // Дополнительная сборка по словам: внутри русской строки английские
            // имена/названия ("Rev01ution Ic11e") берём у en-US движка, а русские
            // слова оставляем у ru. Сопоставляем слова по X-координате.
            if !best_line.contains('\n') {
                let base_tag = if best_words.is_some() {
                    peers
                        .iter()
                        .find(|(_, l)| l.text == best_line)
                        .map(|(t, _)| *t)
                        .unwrap_or(primary.tag.as_str())
                } else {
                    primary.tag.as_str()
                };
                if let Some((_, base_line)) = peers.iter().find(|(t, l)| {
                    *t == base_tag && l.text == best_line
                }) {
                    best_line = refine_words(base_line, base_tag, &peers);
                }
            }
            merged.push(best_line);
        }

        let out = repair_repeated_words(&merged.join("\n"));
        if out.trim().is_empty() {
            return Err("OCR не распознал текст".to_string());
        }
        Ok(out)
    })();
    finish_winrt(initialized);
    res
}

fn count_latin_letters(text: &str) -> usize {
    text.chars().filter(|c| c.is_ascii_alphabetic()).count()
}

fn count_cyrillic_letters(text: &str) -> usize {
    text.chars()
        .filter(|c| ('\u{0400}'..='\u{04ff}').contains(c))
        .count()
}

/// Собирает строку из слов разных движков по X-координатам. Заменяет только
/// явно испорченные слова («Rev01ution», «Ic11e», «3acTpgn»), чистые слова
/// основной строки не трогает.
fn refine_words(base: &LineBox, base_tag: &str, peers: &[(&str, &LineBox)]) -> String {
    if base.words.is_empty() {
        return base.text.clone();
    }
    let base_is_ru = base_tag.starts_with("ru");
    let mut out: Vec<String> = Vec::with_capacity(base.words.len());
    for bw in &base.words {
        let mut best = bw.text.clone();
        let mut base_q = word_quality(&bw.text, base_tag);
        if word_suspicious(&bw.text, base_tag) {
            for &(tag, line) in peers {
                if tag.starts_with("ru") == base_is_ru {
                    continue;
                }
                let Some(pw) = line
                    .words
                    .iter()
                    .filter(|w| (w.x - bw.x).abs() <= 0.03)
                    .min_by(|a, b| (a.x - bw.x).abs().total_cmp(&(b.x - bw.x).abs()))
                else { continue; };
                // Меняем только на заведомо чистое слово, иначе «OUM6Ka» может
                // превратиться в «ОИМ6Ка».
                if has_digit_inside_word(&pw.text) || latin_garble_markers(&pw.text) > 0 {
                    continue;
                }
                let q = word_quality(&pw.text, tag);
                if q > base_q + 20 {
                    base_q = q;
                    best = pw.text.clone();
                }
            }
        }
        out.push(best);
    }
    join_words(&out)
}

/// Слово выглядит мусором: цифры внутри букв, «3/4/Vl» или чужой алфавит.
fn word_suspicious(word: &str, tag: &str) -> bool {
    if has_digit_inside_word(word) || latin_garble_markers(word) > 0 {
        return true;
    }
    let cyr = count_cyrillic_letters(word);
    let lat = count_latin_letters(word);
    if tag.starts_with("ru") {
        lat >= 3 && cyr < lat
    } else {
        cyr > 0
    }
}

fn word_quality(word: &str, tag: &str) -> i32 {
    let mut q = score_text(word, tag);
    if has_digit_inside_word(word) || latin_garble_markers(word) > 0 {
        q -= 80;
    }
    let cyr = count_cyrillic_letters(word);
    let lat = count_latin_letters(word);
    let plain = !word.chars().any(|c| c.is_ascii_digit());
    if tag.starts_with("ru") {
        if cyr >= 2 && lat == 0 && plain {
            q += 100;
        }
    } else if lat >= 2 && cyr == 0 && plain && latin_plausibility(word) >= 1.0 {
        q += 100;
    }
    q
}

/// Один и тот же англ. файл/название часто встречается в кадре несколько раз:
/// где-то распозналось чисто («Idle»), а где-то с мусором («Iclle», «Ic11e»).
/// Чистые слова из этого же кадра используются как словарь для починки почти-совпадений.
fn repair_repeated_words(text: &str) -> String {
    let mut vocab: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let clean: String = word
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        if clean.len() >= 4
            && clean.chars().all(|c| c.is_ascii_alphabetic())
            && latin_plausibility(&clean) >= 1.0
            && !vocab.contains(&clean)
        {
            vocab.push(clean);
        }
    }
    if vocab.is_empty() {
        return text.to_string();
    }

    let mut out_lines: Vec<String> = Vec::new();
    for line in text.lines() {
        let mut out_words: Vec<String> = Vec::new();
        let mut changed = false;
        for word in line.split_whitespace() {
            let core: String = word
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect();
            let suspicious = core.len() >= 4 && core.chars().all(|c| c.is_ascii_alphanumeric())
                && (has_digit_inside_word(&core)
                    || latin_garble_markers(&core) > 0
                    || (core.chars().any(|c| c.is_ascii_alphabetic())
                        && !core.chars().all(|c| c.is_ascii_uppercase())
                        && latin_plausibility(&core) < 1.0));
            let mut fixed = word.to_string();
            if suspicious {
                let max_dist = if core.len() >= 5 { 2 } else { 1 };
                let mut best: Option<(usize, &String)> = None;
                for cand in &vocab {
                    let d = levenshtein(&core.to_ascii_lowercase(), &cand.to_ascii_lowercase());
                    if d > 0 && d <= max_dist && best.map_or(true, |(bd, _)| d < bd) {
                        best = Some((d, cand));
                    }
                }
                if let Some((_, cand)) = best {
                    let prefix: String = word.chars().take_while(|c| !c.is_ascii_alphanumeric()).collect();
                    let suffix: String = word.chars().rev().take_while(|c| !c.is_ascii_alphanumeric()).collect::<Vec<_>>().into_iter().rev().collect();
                    let cased = if word.chars().next().map_or(false, |c| c.is_ascii_uppercase()) {
                        let mut cs = cand.chars();
                        cs.next().map(|f| f.to_ascii_uppercase()).into_iter().collect::<String>() + cs.as_str()
                    } else {
                        cand.clone()
                    };
                    fixed = format!("{prefix}{cased}{suffix}");
                    changed = true;
                }
            }
            out_words.push(fixed);
        }
        // Строки без замен оставляем как есть, чтобы не терять пробелы/отступы.
        out_lines.push(if changed { out_words.join(" ") } else { line.to_string() });
    }
    out_lines.join("\n")
}

/// Расстояние Левенштейна без аллокаций сверх двух строк.
fn levenshtein(a: &str, b: &str) -> usize {
    let aa: Vec<char> = a.chars().collect();
    let bb: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=bb.len()).collect();
    let mut cur = vec![0usize; bb.len() + 1];
    for (i, &ca) in aa.iter().enumerate() {
        cur[0] = i + 1;
        for (j, &cb) in bb.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[bb.len()]
}

fn join_words(words: &[String]) -> String {
    let mut out = String::new();
    for (i, w) in words.iter().enumerate() {
        if i > 0
            && !matches!(
                w.chars().next(),
                Some(',' | '.' | ':' | ';' | '!' | '?' | ')' | ']' | '}' | '»' | '%')
            )
            && !matches!(words[i - 1].chars().last(), Some('(' | '[' | '{' | '«'))
        {
            out.push(' ');
        }
        out.push_str(w);
    }
    out
}

fn has_digit_inside_word(text: &str) -> bool {
    for word in text.split_whitespace() {
        let cs: Vec<char> = word.chars().collect();
        for (i, c) in cs.iter().enumerate() {
            if c.is_ascii_digit() && i > 0 && i + 1 < cs.len()
                && cs[i - 1].is_alphabetic() && cs[i + 1].is_alphabetic()
            {
                return true;
            }
        }
    }
    false
}

/// Частые русские слова: если они есть в строке, она почти наверняка кириллическая,
/// даже если английский движок прочитал её как правдоподобную латиницу.
fn has_common_ru_word(text: &str) -> bool {
    const WORDS: &[&str] = &[
        "не", "на", "и", "в", "с", "к", "у", "о", "от", "до", "по", "за", "из", "для",
        "как", "что", "это", "то", "или", "а", "но", "да", "мы", "вы", "он", "она", "они",
        "все", "всё", "был", "была", "были", "будет", "есть", "нет", "можно", "нужно",
        "ошибка", "ошибки", "текст", "файл", "файлы", "папка", "скриншот", "изображение",
        "окно", "окна", "программа", "настройки", "настройках", "проверьте", "проверка",
        "перезапустите", "запустить", "запустить", "удалось", "не удалось", "доступ",
        "запрещён", "запрещен", "адрес", "порт", "брандмауэр", "антивирус", "прав",
        "измените", "случайный", "диапазоне", "прокси", "соединение", "подключение",
        "сохранено", "сохранить", "скопировано", "копировать", "открыть", "закрыть",
        "выбрать", "выделение", "область", "экран", "монитор", "панель", "инструменты",
        "результат", "данные", "страница", "список", "имя", "пароль", "логин", "вход",
        "выход", "отмена", "применить", "готово", "далее", "назад", "вперёд", "поиск",
        "режим", "цвет", "шрифт", "размер", "сброс", "удалить", "добавить", "изменить",
    ];
    text.split(|c: char| !c.is_alphanumeric() && c != 'ё')
        .filter(|w| w.chars().any(|c| ('\u{0400}'..='\u{04ff}').contains(&c)))
        .any(|w| WORDS.contains(&w.to_lowercase().as_str()))
}

/// То же, но только для слов от 3 букв: короткие «о/с/в» могут случайно
/// появиться даже в мусорном прочтении английского текста.
fn has_clear_ru_word(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric() && c != 'ё')
        .filter(|w| w.chars().count() >= 3)
        .filter(|w| w.chars().any(|c| ('\u{0400}'..='\u{04ff}').contains(&c)))
        .any(|w| {
            let lower = w.to_lowercase();
            lower == "ошибка"
                || lower.starts_with("ошибк")
                || lower.starts_with("провер")
                || lower.starts_with("доступ")
                || lower.starts_with("запрещ")
                || lower.starts_with("настрой")
                || lower.starts_with("удал")
                || lower.starts_with("перезапуст")
                || lower.contains("запуст")
                || lower.contains("сохран")
                || lower.contains("копир")
        })
}

/// Признаки того, что английский движок прочитал кириллицу как латиницу
/// ("3anycTVlTb", "npoBepKa", "Vl" вместо "л").
fn latin_garble_markers(text: &str) -> usize {
    let mut markers = 0usize;
    for word in text.split_whitespace() {
        let cs: Vec<char> = word.chars().collect();
        let all_upper = cs.iter().any(|c| c.is_ascii_uppercase())
            && !cs.iter().any(|c| c.is_ascii_lowercase());
        for (i, &c) in cs.iter().enumerate() {
            let letter_neighbor = (i > 0 && cs[i - 1].is_alphabetic())
                || (i + 1 < cs.len() && cs[i + 1].is_alphabetic());
            if matches!(c, '3' | '4' | '7') && letter_neighbor {
                markers += 1;
            }
            if c == 'V' && i + 1 < cs.len() && cs[i + 1] == 'l' {
                markers += 1;
            }
            if !all_upper && c.is_ascii_uppercase() && i > 0 && cs[i - 1].is_ascii_lowercase() {
                markers += 1;
            }
        }
    }
    markers
}

/// Правдоподобие латинского текста: отсекает «OHKOB VIM» (мусор из кириллицы),
/// но пропускает «Proxy», «OUM6Ka», «Hello World».
fn latin_plausibility(text: &str) -> f32 {
    let mut score = 0.0f32;
    for word in text.split_whitespace() {
        let letters: Vec<char> = word.chars().filter(|c| c.is_ascii_alphabetic()).collect();
        if letters.len() < 3 {
            continue;
        }
        let upper = letters.iter().filter(|c| c.is_ascii_uppercase()).count();
        let vowels = letters
            .iter()
            .filter(|c| "aeiouy".contains(c.to_ascii_lowercase()))
            .count() as f32;
        let vowel_ratio = vowels / letters.len() as f32;
        let mut max_cons = 0usize;
        let mut cur = 0usize;
        for c in &letters {
            if "aeiouy".contains(c.to_ascii_lowercase()) {
                cur = 0;
            } else {
                cur += 1;
                max_cons = max_cons.max(cur);
            }
        }
        if upper == letters.len() {
            if letters.len() <= 4 && vowels >= 1.0 {
                score += 0.5;
            }
        } else if letters[0].is_ascii_uppercase() && vowel_ratio >= 0.25 && max_cons <= 3 {
            score += 1.0;
        }
    }
    score
}

/// Распознаёт текст заданным движком (используется в ocr_test).
pub fn ocr_with(engine: &OcrEngine, img: &RgbaImage) -> Result<String, String> {
    let initialized = init_winrt()?;
    let res = (|| {
        let prepared = prepare_for_ocr(img);
        let lines = recognize_lines(engine, &prepared)?;
        Ok(lines.into_iter().map(|l| l.text).collect::<Vec<_>>().join("\n"))
    })();
    finish_winrt(initialized);
    res
}

/// Поля вокруг картинки + увеличение: мелкий текст и текст у края читаются плохо.
#[allow(dead_code)]
fn prepare_for_ocr(img: &RgbaImage) -> RgbaImage {
    let padded = pad_for_ocr(img, 24);
    upscale_for_ocr(&padded)
}

fn pad_for_ocr(img: &RgbaImage, pad: u32) -> RgbaImage {
    let (w, h) = (img.width(), img.height());
    let mut acc = [0u64; 3];
    let mut n = 0u64;
    let mut add = |p: &image::Rgba<u8>| {
        for k in 0..3 {
            acc[k] += p[k] as u64;
        }
        n += 1;
    };
    for x in 0..w {
        add(img.get_pixel(x, 0));
        add(img.get_pixel(x, h - 1));
    }
    for y in 1..h.saturating_sub(1) {
        add(img.get_pixel(0, y));
        add(img.get_pixel(w - 1, y));
    }
    let bg = if n > 0 {
        image::Rgba([
            (acc[0] / n) as u8,
            (acc[1] / n) as u8,
            (acc[2] / n) as u8,
            255,
        ])
    } else {
        image::Rgba([255, 255, 255, 255])
    };
    let mut out = RgbaImage::from_pixel(w + pad * 2, h + pad * 2, bg);
    image::imageops::replace(&mut out, img, pad as i64, pad as i64);
    out
}

fn upscale_for_ocr(img: &RgbaImage) -> RgbaImage {
    let short = img.width().min(img.height()) as f32;
    let mut f = 1.0f32;
    while short * f < 700.0 && f < 6.0 {
        f *= 2.0;
    }
    if f <= 1.0 {
        return img.clone();
    }
    let nw = ((img.width() as f32) * f).round() as u32;
    let nh = ((img.height() as f32) * f).round() as u32;
    image::imageops::resize(img, nw, nh, image::imageops::FilterType::Lanczos3)
}

fn recognize_lines(engine: &OcrEngine, img: &RgbaImage) -> Result<Vec<LineBox>, String> {
    let (w, h) = (img.width() as i32, img.height() as i32);
    // RGBA -> BGRA
    let mut bgra = img.as_raw().clone();
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
        px[3] = 255;
    }
    unsafe { recognize(engine, &bgra, w, h) }
}

unsafe fn recognize(
    engine: &OcrEngine,
    bgra: &[u8],
    w: i32,
    h: i32,
) -> Result<Vec<LineBox>, String> {
    let buffer = CryptographicBuffer::CreateFromByteArray(bgra).map_err(werr)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, w, h)
        .map_err(werr)?;

    let result = engine
        .RecognizeAsync(&bitmap)
        .map_err(werr)?
        .get()
        .map_err(werr)?;

    let lines = result.Lines().map_err(werr)?;
    let mut out: Vec<LineBox> = Vec::new();
    for i in 0..lines.Size().map_err(werr)? {
        let line = lines.GetAt(i).map_err(werr)?;
        let text = line.Text().map_err(werr)?.to_string().trim_end().to_string();
        // Средняя Y-координата слов строки, нормализованная на высоту картинки:
        // так строки разных движков можно сопоставить даже при разном разбиении.
        let words = line.Words().map_err(werr)?;
        let mut y_sum = 0.0f32;
        let mut word_boxes: Vec<WordBox> = Vec::new();
        for j in 0..words.Size().map_err(werr)? {
            if let Ok(word) = words.GetAt(j) {
                if let (Ok(t), Ok(rect)) = (word.Text(), word.BoundingRect()) {
                    let cx = (rect.X + rect.Width * 0.5) / w as f32;
                    let cy = rect.Y + rect.Height * 0.5;
                    y_sum += cy;
                    word_boxes.push(WordBox { text: t.to_string(), x: cx });
                }
            }
        }
        let y = if !word_boxes.is_empty() {
            y_sum / word_boxes.len() as f32 / h as f32
        } else {
            out.last().map(|l| l.y).unwrap_or(0.0)
        };
        out.push(LineBox { y, words: word_boxes, text });
    }
    Ok(out)
}

/// Оценивает правдоподобие результата, чтобы en-US-мусор на кириллице не перебивал русский.
fn score_text(text: &str, tag: &str) -> i32 {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return -1000;
    }

    let mut score = 0i32;
    let mut cyr = 0i32;
    let mut latin = 0i32;
    let mut seven_run = 0i32;

    for ch in trimmed.chars() {
        if ch == '7' {
            seven_run += 1;
            if seven_run >= 3 {
                score -= 15;
            }
            continue;
        }
        seven_run = 0;
        if ch.is_whitespace() {
            score += 1;
        } else if ch.is_ascii_digit() || ",.-:;()[]{}#@%+/\\'\"!?".contains(ch) {
            score += 2;
        } else if ch.is_alphabetic() {
            let c = ch.to_ascii_lowercase();
            if ('\u{0400}'..='\u{04ff}').contains(&c) {
                cyr += 1;
                score += 4;
            } else if c.is_ascii_alphabetic() {
                latin += 1;
                score += 3;
            } else {
                score += 1;
            }
        } else {
            score -= 2;
        }
    }

    // Слова с кириллицей и русской гласной — признак настоящего русского текста.
    for word in trimmed.split_whitespace() {
        let letters: Vec<char> = word
            .chars()
            .filter(|c| c.is_alphabetic())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        let cyr_in_word = letters
            .iter()
            .copied()
            .filter(|c| ('\u{0400}'..='\u{04ff}').contains(c))
            .count();
        let lat_in_word = letters.len() - cyr_in_word;
        if cyr_in_word > 0 && lat_in_word > 0 {
            score -= 8; // перемешанные алфавиты внутри слова = мусор
        }
        if cyr_in_word >= 2 && "аеёиоуыэюя".chars().any(|v| letters.contains(&v)) {
            score += 8;
        }
        // Цифры, вкраплённые в слово ("3anycTVITb", "npoKcY1") — типичный мусор en-US.
        let mut digit_inside = false;
        let chars: Vec<char> = word.chars().collect();
        for (i, c) in chars.iter().enumerate() {
            if c.is_ascii_digit() && i > 0 && i + 1 < chars.len()
                && chars[i - 1].is_alphabetic()
                && chars[i + 1].is_alphabetic()
            {
                digit_inside = true;
                break;
            }
        }
        if digit_inside {
            score -= 6;
        }
    }

    if tag.starts_with("ru") {
        if cyr > 0 {
            score += 20;
        } else {
            score -= 15; // русский движок не нашёл кириллицы — вероятно английский текст
        }
        // Русский движок на английском тексте выдаёт псевдокириллицу ("Непо World").
        if latin >= 3 && cyr < latin {
            score -= 60;
        }
    } else if tag.starts_with("en") && cyr > 0 {
        score -= 40;
    }

    score
}
