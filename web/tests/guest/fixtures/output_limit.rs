fn main() {
    let line = "x".repeat(200_000);
    for _ in 0..3 {
        println!("{line}");
    }
}
