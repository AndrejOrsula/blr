
fn main() {
    let mut scene = blr::Scene::new();
    let cells = 8;
    for x in 0..cells {
        for y in 0..cells {
            let fx = x as f64 / (cells - 1) as f64;
            let fy = y as f64 / (cells - 1) as f64;
            let wave = (fx * 9.0).sin() * (fy * 8.0).cos();
            let height = 0.34 + (wave + 1.0) * 0.44;
            let color = [
                0.13 + fx * 0.18,
                0.3 + fy * 0.42,
                0.19 + (wave + 1.0) * 0.12,
                1.0,
            ];
            scene
                .add(
                    blr::Object::cube(format!("tile {x}-{y}"), 1.0)
                        .at([x as f64 - 3.5, y as f64 - 3.5, height * 0.5])
                        .scaled([0.47, 0.47, height * 0.5])
                        .colored(color),
                )
                .expect("heightfield fits bridge limits");
        }
    }
    scene.emit().expect("emit scene");
}
