use std::f64::consts::TAU;

fn main() {
    let mut scene = blr::Scene::new();
    scene
        .add(
            blr::Object::sphere("central star", 0.92)
                .segments(24)
                .rings(12)
                .colored([1.0, 0.48, 0.08, 1.0]),
        )
        .expect("valid star");
    scene
        .add(
            blr::Object::torus("tilted orbit", 2.15, 0.07)
                .rotated([0.28, 0.16, 0.0])
                .major_segments(48)
                .minor_segments(10)
                .colored([0.16, 0.68, 0.88, 1.0]),
        )
        .expect("valid orbit");

    for moon in 0..8 {
        let angle = TAU * moon as f64 / 8.0;
        scene
            .add(
                blr::Object::sphere(format!("moon {moon}"), 0.2 + (moon % 3) as f64 * 0.045)
                    .at([2.15 * angle.cos(), 2.15 * angle.sin(), 0.0])
                    .segments(12)
                    .rings(8)
                    .colored([0.38, 0.78 - moon as f64 * 0.035, 0.42, 1.0]),
            )
            .expect("valid moon");
    }
    scene.emit().expect("emit scene");
}
