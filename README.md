<div align="center">

# rustshot

[**Скачать для Windows**](https://github.com/maksin6606/rustshot/releases/latest)

![Rust](https://img.shields.io/badge/Rust-2024-000?logo=rust&logoColor=fff)
![Windows](https://img.shields.io/badge/Windows-10%20%2F%2011-0078D4?logo=windows11&logoColor=fff)
![Local only](https://img.shields.io/badge/cloud-not%20required-2ea44f)
![License](https://img.shields.io/badge/license-MIT-blue)

</div>

---

## Что это

rustshot делает всё одним заходом: нажал хоткей, выделил кусок экрана, накидал пометок. Если на картинке есть текст — кнопка OCR вытащит его локально, никуда ничего не отправляя. Дальше `Ctrl+V` в чат, там уже и картинка, и текст.

## Возможности

- **Захват области** — выделение мышью, ручки по краям, перетаскивание.
- **Все мониторы** — экран снимается одним полотном, выделение можно тянуть через оба монитора.
- **Аннотации** — стрелка, рамка, эллипс, перо, маркер, блюр, текст.
- **Палитра из 9 цветов** — применяется к новой фигуре или к выделенной.
- **Выделение и правка фигур** — клик по фигуре, перетаскивание, удаление, размер текста `A−` / `A+`.
- **Undo / redo** — `Ctrl+Z` / `Ctrl+Shift+Z`.
- **Локальный OCR** — Windows OCR (языки из системы, ru/en), текст сразу в буфере обмена. Никакой сети.
- **Буфер и файл** — `Enter` копирует, сохранение в PNG/JPEG в «Изображения».
- **Трей** — живёт в фоне, автозапуск с Windows, настраиваемый глобальный хоткей.

## Установка

1. Скачай `rustshot.exe` из [**Releases**](https://github.com/maksin6606/rustshot/releases/latest).
2. Запусти. Программа свернётся в трей.
3. Нажми хоткей (по умолчанию `Ctrl+Shift+S`), выдели область — и размечай.

> Файл не подписан, поэтому SmartScreen может ругаться: «Подробнее» → «Выполнить в любом случае».

## Хоткей

По умолчанию `Ctrl+Shift+S` (если занят — `Ctrl+Alt+S`, потом `Ctrl+Shift+PrtScr`).

Поменять: **иконка в трее → «Настройки…» → нажми новую комбинацию**. Нужен хотя бы один модификатор (`Ctrl` / `Alt` / `Shift`); `F1–F24` и `PrtScr` можно без. Настройка применяется сразу и хранится в:

```
%LOCALAPPDATA%\rustshot\config.txt
```

## Управление в оверлее

| Действие | Клавиши |
| --- | --- |
| Скопировать в буфер | `Enter` |
| Отмена / закрыть | `Esc` |
| Удалить выбранную фигуру | `Delete` |
| Отменить / вернуть | `Ctrl+Z` / `Ctrl+Shift+Z` |
| Размер текста | `A−` / `A+` в тулбаре |

## Сборка

Нужны Rust (stable) и MSVC Build Tools.

```bash
cargo build --release
# target/release/rustshot.exe
```

## Как устроено

| Слой | Чем сделано |
| --- | --- |
| Захват экрана | Win32 GDI (`windows` crate), DPI-aware |
| Оверлей и UI | `eframe` / `egui` (glow) |
| OCR | WinRT `Windows.Media.Ocr` — офлайн |
| Глобальный хоткей | `global-hotkey`, перерегистрация на лету |
| Трей и меню | `tray-icon` + `muda` |
| Буфер обмена | `arboard` |
| Автозапуск | HKCU `Run` |

```
src/
├── main.rs       — окно, трей, настройки, хоткей, буфер
├── capture.rs    — снимок монитора и DPI
├── overlay.rs    — оверлей, инструменты, палитра, тулбар
├── annotate.rs   — фигуры: стрелка, рамка, эллипс, перо, маркер, блюр, текст
├── ocr.rs        — WinRT OCR
└── autostart.rs  — автозапуск через реестр
```

## Лог

Если что-то не работает:

```
%LOCALAPPDATA%\rustshot\rustshot.log
```

Подробнее: `set RUSTSHOT_LOG=debug` перед запуском.

## Лицензия

[MIT](LICENSE) © 2026 maksin6606
