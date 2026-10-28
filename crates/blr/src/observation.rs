//! Selective, owned render observations for the current Blender scene.
//!
//! Capture is implemented beside the scene types it reads and starts from
//! [`SceneExt::render_observation`](crate::types::SceneExt::render_observation).

pub use crate::types::observation::ObjectIndexMappingEntry;
pub use crate::types::observation::ObservationPasses;
pub use crate::types::observation::ObservationRenderSettings;
pub use crate::types::observation::RenderObservation;
pub use crate::types::observation::RenderObservationOptions;
