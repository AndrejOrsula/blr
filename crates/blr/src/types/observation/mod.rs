//! Render-observation capture behind the public [`crate::observation`] facade.
//!
//! Capture reads scenes, view layers and camera calibration from this hand layer, so it lives
//! here and [`crate::observation`] re-exports its public items.

mod exr;
mod render_observation;

pub use self::render_observation::ObjectIndexMappingEntry;
pub use self::render_observation::ObservationPasses;
pub use self::render_observation::ObservationRenderSettings;
pub use self::render_observation::RenderObservation;
pub use self::render_observation::RenderObservationOptions;
pub(crate) use self::render_observation::capture_scene;
