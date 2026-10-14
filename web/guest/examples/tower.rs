
fn main() {
    let mut scene = blr::Scene::new();
    scene
        .add(
            blr::Object::cube("foundation", 3.4)
                .at([0.0, 0.0, 0.35])
                .scaled([1.0, 1.0, 0.2])
                .colored([0.22, 0.28, 0.38, 1.0]),
        )
        .expect("valid foundation");

    for floor in 0..7 {
        let height = 0.8 + floor as f64 * 0.72;
        let width = 2.7 - floor as f64 * 0.24;
        scene
            .add(
                blr::Object::cube(format!("tower floor {floor}"), 1.0)
                    .at([0.0, 0.0, height])
                    .scaled([width, width, 0.34])
                    .colored([
                        0.32 + floor as f64 * 0.045,
                        0.48 + floor as f64 * 0.025,
                        0.78 - floor as f64 * 0.055,
                        1.0,
                    ]),
            )
            .expect("valid tower floor");
    }

    scene
        .add(
            blr::Object::cone("roof", 1.05, 1.5)
                .at([0.0, 0.0, 6.7])
                .segments(8)
                .colored([0.92, 0.37, 0.12, 1.0]),
        )
        .expect("valid roof");
    scene.emit().expect("emit scene");
}
