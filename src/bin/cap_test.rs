#[path = "../capture.rs"]
mod capture;

fn main() {
    let mut args = std::env::args().skip(1);
    let first = args.next();
    let (virtual_desktop, out) = match first.as_deref() {
        Some("virtual") => (true, args.next().unwrap_or_else(|| "cap_test.png".into())),
        Some(path) => (false, path.to_string()),
        None => (false, "cap_test.png".to_string()),
    };

    let shot = if virtual_desktop {
        capture::capture_virtual_desktop().expect("capture failed")
    } else {
        capture::capture_cursor_monitor().expect("capture failed")
    };

    println!(
        "rect=({},{} {}x{}) scale={} cursor_mon=({},{} {}x{})",
        shot.rect.x,
        shot.rect.y,
        shot.rect.w,
        shot.rect.h,
        shot.scale,
        shot.cursor_mon.x,
        shot.cursor_mon.y,
        shot.cursor_mon.w,
        shot.cursor_mon.h
    );
    println!("image={}x{}", shot.image.width(), shot.image.height());
    shot.image.save(&out).expect("save failed");
    println!("saved={out}");
}
