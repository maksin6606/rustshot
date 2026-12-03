#[path = "../ocr.rs"]
mod ocr;

use windows::Globalization::Language;
use windows::Media::Ocr::OcrEngine;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| "cap_test.png".into());
    let img = image::open(&path).expect("не открылся PNG").to_rgba8();
    println!("image={}x{}", img.width(), img.height());

    unsafe {
        let _ = windows::Win32::System::WinRT::RoInitialize(
            windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
        );
    }
    match OcrEngine::AvailableRecognizerLanguages() {
        Ok(langs) => {
            println!("--- доступные языки OCR ---");
            for i in 0..langs.Size().unwrap_or(0) {
                if let Ok(l) = langs.GetAt(i) {
                    println!(
                        "  {}",
                        l.LanguageTag().map(|s| s.to_string()).unwrap_or_default()
                    );
                }
            }
        }
        Err(e) => println!("AvailableRecognizerLanguages: {e}"),
    }

    if let Some(tag) = args.get(2) {
        let lang = Language::CreateLanguage(&windows::core::HSTRING::from(tag.as_str()))
            .expect("bad language tag");
        match OcrEngine::TryCreateFromLanguage(&lang) {
            Ok(engine) => match ocr::ocr_with(&engine, &img) {
                Ok(text) => println!(
                    "--- OCR[{tag}] ({} симв.) ---\n{text}",
                    text.chars().count()
                ),
                Err(e) => println!("OCR[{tag}] error: {e}"),
            },
            Err(e) => println!("engine[{tag}]: {e}"),
        }
        return;
    }

    match ocr::ocr_rgba(&img) {
        Ok(text) => {
            println!("--- OCR ({} симв.) ---", text.chars().count());
            println!("{text}");
        }
        Err(e) => println!("OCR error: {e}"),
    }
}
