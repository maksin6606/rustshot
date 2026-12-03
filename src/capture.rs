use image::RgbaImage;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, GetMonitorInfoW,
    HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, ReleaseDC, SRCCOPY,
    SelectObject,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

#[derive(Debug, Clone, Copy, Default)]
pub struct PhysRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub struct ScreenShot {
    /// Пиксели снятого монитора (RGBA).
    pub image: RgbaImage,
    /// Прямоугольник монитора в физических координатах рабочего стола.
    pub rect: PhysRect,
    /// DPI-масштаб монитора (1.0 = 100%, 1.5 = 150%).
    pub scale: f32,
}

/// Определяет монитор, на котором курсор: его физический прямоугольник и DPI-масштаб.
pub unsafe fn monitor_under_cursor() -> (PhysRect, f32) {
    let mut pt = POINT { x: 0, y: 0 };
    let _ = GetCursorPos(&mut pt);
    let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);

    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = GetMonitorInfoW(mon, &mut info);
    let r = info.rcMonitor;
    let rect = PhysRect {
        x: r.left,
        y: r.top,
        w: r.right - r.left,
        h: r.bottom - r.top,
    };

    let mut dx: u32 = 96;
    let mut dy: u32 = 96;
    let scale = if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() {
        dx as f32 / 96.0
    } else {
        1.0
    };
    (rect, scale)
}

/// Снимает весь монитор, на котором сейчас курсор.
pub fn capture_cursor_monitor() -> Result<ScreenShot, String> {
    unsafe {
        let (rect, scale) = monitor_under_cursor();
        if rect.w <= 0 || rect.h <= 0 {
            return Err(format!("плохой прямоугольник монитора: {:?}", rect));
        }
        let img = capture_rect(rect.x, rect.y, rect.w, rect.h)?;
        Ok(ScreenShot {
            image: img,
            rect,
            scale,
        })
    }
}

/// GDI-снимок произвольной области рабочего стола (физические пиксели).
pub fn capture_rect(x: i32, y: i32, w: i32, h: i32) -> Result<RgbaImage, String> {
    unsafe {
        let screen = GetDC(HWND(std::ptr::null_mut()));
        if screen.is_invalid() {
            return Err("GetDC вернул пустой HDC".into());
        }

        let mem = CreateCompatibleDC(screen);
        if mem.is_invalid() {
            let _ = ReleaseDC(HWND(std::ptr::null_mut()), screen);
            return Err("CreateCompatibleDC не сработал".into());
        }

        let bmp = CreateCompatibleBitmap(screen, w, h);
        if bmp.is_invalid() {
            let _ = DeleteDC(mem);
            let _ = ReleaseDC(HWND(std::ptr::null_mut()), screen);
            return Err("CreateCompatibleBitmap не сработал".into());
        }

        let old = SelectObject(mem, HGDIOBJ(bmp.0));
        let ok = BitBlt(mem, 0, 0, w, h, screen, x, y, SRCCOPY | CAPTUREBLT);

        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut buf: Vec<u8> = vec![0; (w as usize) * (h as usize) * 4];
        let lines = if ok.is_ok() {
            GetDIBits(
                mem,
                bmp,
                0,
                h as u32,
                Some(buf.as_mut_ptr() as *mut _),
                &mut info,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };

        SelectObject(mem, old);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mem);
        let _ = ReleaseDC(HWND(std::ptr::null_mut()), screen);

        if lines == 0 {
            return Err("BitBlt/GetDIBits вернули ноль строк".into());
        }

        // BGRA -> RGBA
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }

        RgbaImage::from_raw(w as u32, h as u32, buf)
            .ok_or_else(|| "не удалось собрать RgbaImage".to_string())
    }
}
