//! Selective, owned render observations for the current Blender scene.

mod exr;
mod render_observation;

pub use self::render_observation::ObjectIndexMappingEntry;
pub use self::render_observation::ObservationPasses;
pub use self::render_observation::ObservationRenderSettings;
pub use self::render_observation::RenderObservation;
pub use self::render_observation::RenderObservationOptions;
pub(crate) use self::render_observation::capture_scene;
