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

/// Инициализация WinRT на текущий поток (безопасно вызывать повторно).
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

/// Движок OCR: ru-RU, потом en-US, потом языки профиля пользователя.
fn make_engine() -> Result<OcrEngine, String> {
    for tag in ["ru-RU", "en-US"] {
        let Ok(lang) = Language::CreateLanguage(&HSTRING::from(tag)) else {
            continue;
        };
        if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
            return Ok(engine);
        }
    }
    OcrEngine::TryCreateFromUserProfileLanguages()
        .map_err(|_| "Windows OCR недоступен: нет языкового пакета распознавания".to_string())
}

/// Распознаёт текст в RGBA-картинке средствами Windows OCR (WinRT).
pub fn ocr_rgba(img: &RgbaImage) -> Result<String, String> {
    let initialized = init_winrt()?;
    let res = (|| {
        let engine = make_engine()?;
        ocr_with(&engine, img)
    })();
    finish_winrt(initialized);
    res
}

/// Распознаёт текст заданным движком.
pub fn ocr_with(engine: &OcrEngine, img: &RgbaImage) -> Result<String, String> {
    if img.width() < 3 || img.height() < 3 {
        return Err("слишком маленькая область".into());
    }

    // Мелкий текст Windows OCR читает плохо (теряет точки, запятые, тонкие штрихи),
    // а текст, прижатый к краю выделения, теряет последний знак.
    // Поэтому: сначала добиваем поля по краям, потом увеличиваем.
    let img = pad_for_ocr(img);
    let img = upscale_for_ocr(&img);
    let (w, h) = (img.width() as i32, img.height() as i32);

    // RGBA -> BGRA
    let mut bgra = img.as_raw().clone();
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
        px[3] = 255;
    }

    unsafe { recognize(engine, &bgra, w, h) }
}

/// Поля вокруг картинки: заливаем средним цветом рамки, чтобы текст не упирался в край.
fn pad_for_ocr(img: &RgbaImage) -> RgbaImage {
    let pad = 16u32;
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

/// Увеличение картинки перед OCR: короткая сторона ~ 480 px, коэффициент до 4x.
fn upscale_for_ocr(img: &RgbaImage) -> RgbaImage {
    let short = img.width().min(img.height()) as f32;
    let mut f = 1.0f32;
    while short * f < 480.0 && f < 4.0 {
        f *= 2.0;
    }
    if f <= 1.0 {
        return img.clone();
    }
    let nw = ((img.width() as f32) * f).round() as u32;
    let nh = ((img.height() as f32) * f).round() as u32;
    image::imageops::resize(img, nw, nh, image::imageops::FilterType::Lanczos3)
}

unsafe fn recognize(engine: &OcrEngine, bgra: &[u8], w: i32, h: i32) -> Result<String, String> {
    let buffer = CryptographicBuffer::CreateFromByteArray(bgra).map_err(werr)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, w, h)
        .map_err(werr)?;

    let result = engine
        .RecognizeAsync(&bitmap)
        .map_err(werr)?
        .get()
        .map_err(werr)?;

    let lines = result.Lines().map_err(werr)?;
    let mut out = String::new();
    for i in 0..lines.Size().map_err(werr)? {
        let line = lines.GetAt(i).map_err(werr)?;
        let text = line.Text().map_err(werr)?.to_string();
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(text.trim_end());
    }
    Ok(out)
}
