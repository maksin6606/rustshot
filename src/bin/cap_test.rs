#[path = "../capture.rs"]
mod capture;

fn main() {
    let shot = capture::capture_cursor_monitor().expect("capture failed");
    println!(
        "rect=({},{} {}x{}) scale={}",
        shot.rect.x, shot.rect.y, shot.rect.w, shot.rect.h, shot.scale
    );
    println!("image={}x{}", shot.image.width(), shot.image.height());
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "cap_test.png".to_string());
    shot.image.save(&out).expect("save failed");
    println!("saved={out}");
}
