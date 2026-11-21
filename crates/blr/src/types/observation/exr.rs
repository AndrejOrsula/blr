//! Bounded decoding for the single-layer `OpenEXR` pass files emitted by Blender.

use std::fs::File;
use std::io::SeekFrom;
use std::path::Path;

use exr::block::reader::Reader;
use exr::image::{AnyChannels, FlatImage, FlatSamples};
use exr::math::Vec2;
use exr::meta::attribute::SampleType;
use exr::meta::{BlockDescription, MetaData};

use crate::BlError;
use crate::result::Result;
use exr::image::read;
use std::result;

const MAX_HEADER_BYTES: u64 = 16 * 1024 * 1024;
const MAX_FILE_OVERHEAD: u64 = 16 * 1024 * 1024;
const COLOR_CHANNELS: [&str; 4] = ["Image.A", "Image.B", "Image.G", "Image.R"];
const DEPTH_CHANNELS: [&str; 1] = ["Depth.V"];
const NORMAL_CHANNELS: [&str; 3] = ["Normal.X", "Normal.Y", "Normal.Z"];
const OBJECT_INDEX_CHANNELS: [&str; 1] = ["Object Index.V"];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Pass {
    Color,
    Depth,
    Normal,
    ObjectIndex,
}

impl Pass {
    pub(super) const fn component_count(self) -> usize {
        match self {
            Self::Color => 4,
            Self::Normal => 3,
            Self::Depth | Self::ObjectIndex => 1,
        }
    }

    const fn layer_name(self) -> &'static str {
        match self {
            Self::Color => "Image",
            Self::Depth => "Depth",
            Self::Normal => "Normal",
            Self::ObjectIndex => "Object Index",
        }
    }

    const fn channel_names(self) -> &'static [&'static str] {
        match self {
            Self::Color => &COLOR_CHANNELS,
            Self::Depth => &DEPTH_CHANNELS,
            Self::Normal => &NORMAL_CHANNELS,
            Self::ObjectIndex => &OBJECT_INDEX_CHANNELS,
        }
    }

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Color => "color",
            Self::Depth => "depth",
            Self::Normal => "normal",
            Self::ObjectIndex => "object index",
        }
    }

    pub(super) const fn channels(self) -> usize {
        self.component_count()
    }

    pub(super) const fn file_stem(self) -> &'static str {
        match self {
            Self::Color => "Image",
            Self::Depth => "Depth",
            Self::Normal => "Normal",
            Self::ObjectIndex => "Object_Index",
        }
    }
}

/// Read one Blender File Output EXR into top-origin, row-major component data.
pub(super) fn read_pass(
    path: &Path,
    pass: Pass,
    width: u32,
    height: u32,
    max_pixels: usize,
) -> Result<Vec<f32>> {
    use exr::prelude::{ReadChannels, ReadLayers};
    use std::io::{Read, Seek};

    let invalid =
        |message: String| BlError::ValueError(format!("invalid {} EXR: {message}", pass.name()));
    let width_usize =
        usize::try_from(width).map_err(|_| invalid("width does not fit memory size".into()))?;
    let height_usize =
        usize::try_from(height).map_err(|_| invalid("height does not fit memory size".into()))?;
    if width_usize == 0 || height_usize == 0 {
        return Err(invalid("dimensions must be nonzero".into()));
    }
    let pixels = width_usize
        .checked_mul(height_usize)
        .ok_or_else(|| invalid("pixel count overflow".into()))?;
    if pixels > max_pixels {
        return Err(invalid(format!(
            "{pixels} pixels exceeds the limit of {max_pixels}"
        )));
    }
    let output_len = pixels
        .checked_mul(pass.component_count())
        .ok_or_else(|| invalid("output sample count overflow".into()))?;
    let output_bytes = output_len
        .checked_mul(size_of::<f32>())
        .ok_or_else(|| invalid("output byte count overflow".into()))?;
    let max_file_bytes = u64::try_from(output_bytes)
        .ok()
        .and_then(|size| size.checked_mul(4))
        .and_then(|size| size.checked_add(MAX_FILE_OVERHEAD))
        .ok_or_else(|| invalid("file size limit overflow".into()))?;

    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len > max_file_bytes {
        return Err(invalid(format!(
            "file size {file_len} exceeds the limit of {max_file_bytes} bytes"
        )));
    }

    // Bound header-driven allocations before the decoder parses any metadata. Seeking back and
    // decoding through this same opened file avoids a path replacement race between validation
    // and sample reading.
    let metadata = MetaData::read_from_buffered(file.by_ref().take(MAX_HEADER_BYTES), true)
        .map_err(|error| invalid(format!("could not read bounded metadata: {error}")))?;
    validate_metadata(&metadata, pass, width_usize, height_usize).map_err(invalid)?;
    file.seek(SeekFrom::Start(0))?;

    let reader = Reader::read_from_buffered(file, true)
        .map_err(|error| invalid(format!("could not initialize decoder: {error}")))?;
    // Reader reparses metadata from the same file descriptor. Verify it again before decoding.
    validate_metadata(reader.meta_data(), pass, width_usize, height_usize).map_err(invalid)?;

    let image: FlatImage = read::read()
        .no_deep_data()
        .largest_resolution_level()
        .all_channels()
        .all_layers()
        .all_attributes()
        .pedantic()
        .non_parallel()
        .from_chunks(reader)
        .map_err(|error| invalid(format!("could not decode samples: {error}")))?;

    // Metadata validation requires exactly one layer, so decoding cannot select a different one.
    let [layer] = image.layer_data.as_slice() else {
        return Err(invalid("decoder returned an unexpected layer count".into()));
    };
    if layer.size != Vec2(width_usize, height_usize) {
        return Err(invalid(format!(
            "decoded dimensions {:?} differ from {width}x{height}",
            layer.size
        )));
    }
    validate_decoded_channels(&layer.channel_data, pass, pixels).map_err(invalid)?;

    let mut output = Vec::new();
    output.try_reserve_exact(output_len).map_err(|error| {
        invalid(format!(
            "cannot allocate {output_len} output samples: {error}"
        ))
    })?;

    match pass {
        Pass::Color => {
            let [alpha, blue, green, red] =
                channel_arrays(&layer.channel_data, COLOR_CHANNELS).map_err(invalid)?;
            for ((red, green), (blue, alpha)) in red.iter().zip(green).zip(blue.iter().zip(alpha)) {
                output.extend([*red, *green, *blue, *alpha]);
            }
        }
        Pass::Normal => {
            let [x, y, z] =
                channel_arrays(&layer.channel_data, NORMAL_CHANNELS).map_err(invalid)?;
            for ((x, y), z) in x.iter().zip(y).zip(z) {
                output.extend([*x, *y, *z]);
            }
        }
        Pass::Depth => {
            let [values] = channel_arrays(&layer.channel_data, DEPTH_CHANNELS).map_err(invalid)?;
            output.extend_from_slice(values);
        }
        Pass::ObjectIndex => {
            let [values] =
                channel_arrays(&layer.channel_data, OBJECT_INDEX_CHANNELS).map_err(invalid)?;
            output.extend_from_slice(values);
        }
    }
    debug_assert_eq!(output.len(), output_len, "pass must fill its output");
    Ok(output)
}

fn validate_metadata(
    metadata: &MetaData,
    pass: Pass,
    width: usize,
    height: usize,
) -> result::Result<(), String> {
    if metadata.headers.len() != 1 {
        return Err(format!(
            "expected one flat layer, found {}",
            metadata.headers.len()
        ));
    }
    let header = &metadata.headers[0];
    if header.deep {
        return Err("deep data is unsupported".into());
    }
    if header.blocks != BlockDescription::ScanLines {
        return Err("tiled or multiresolution data is unsupported".into());
    }
    if header.layer_size != Vec2(width, height) {
        return Err(format!(
            "data window dimensions {:?} differ from {width}x{height}",
            header.layer_size
        ));
    }
    if header.own_attributes.layer_position != Vec2(0, 0) {
        return Err(format!(
            "data window origin {:?} is not (0, 0)",
            header.own_attributes.layer_position
        ));
    }
    let display = header.shared_attributes.display_window;
    if display.position != Vec2(0, 0) || display.size != Vec2(width, height) {
        return Err(format!(
            "display window {display:?} differs from origin (0, 0), size {width}x{height}"
        ));
    }
    if header
        .own_attributes
        .layer_name
        .as_ref()
        .is_none_or(|name| name != pass.layer_name())
    {
        return Err(format!("expected layer {:?}", pass.layer_name()));
    }
    if header.channels.list.len() != pass.channel_names().len() {
        return Err(format!(
            "expected channels {:?}, found {}",
            pass.channel_names(),
            header.channels.list.len()
        ));
    }
    for channel in &header.channels.list {
        if !pass
            .channel_names()
            .iter()
            .any(|expected| channel.name == **expected)
        {
            return Err(format!("unexpected channel {:?}", channel.name));
        }
        if channel.sample_type != SampleType::F32 {
            return Err(format!(
                "channel {:?} is {:?}, expected FLOAT",
                channel.name, channel.sample_type
            ));
        }
        if channel.sampling != Vec2(1, 1) {
            return Err(format!(
                "channel {:?} has non-unit sampling {:?}",
                channel.name, channel.sampling
            ));
        }
    }
    Ok(())
}

fn validate_decoded_channels(
    channels: &AnyChannels<FlatSamples>,
    pass: Pass,
    pixels: usize,
) -> result::Result<(), String> {
    if channels.list.len() != pass.channel_names().len() {
        return Err(format!(
            "decoded {} channels, expected {}",
            channels.list.len(),
            pass.channel_names().len()
        ));
    }
    for channel in &channels.list {
        if !pass
            .channel_names()
            .iter()
            .any(|expected| channel.name == **expected)
        {
            return Err(format!("decoded unexpected channel {:?}", channel.name));
        }
        if channel.sampling != Vec2(1, 1) {
            return Err(format!(
                "decoded channel {:?} has non-unit sampling",
                channel.name
            ));
        }
        let FlatSamples::F32(samples) = &channel.sample_data else {
            return Err(format!("decoded channel {:?} is not FLOAT", channel.name));
        };
        if samples.len() != pixels {
            return Err(format!(
                "decoded channel {:?} has {} samples, expected {pixels}",
                channel.name,
                samples.len()
            ));
        }
    }
    Ok(())
}

fn channel_arrays<'a, const N: usize>(
    channels: &'a AnyChannels<FlatSamples>,
    expected_names: [&str; N],
) -> result::Result<[&'a [f32]; N], String> {
    let mut slots = [None; N];
    for channel in &channels.list {
        let FlatSamples::F32(samples) = &channel.sample_data else {
            return Err(format!("decoded channel {:?} is not FLOAT", channel.name));
        };
        if let Some(index) = expected_names
            .iter()
            .position(|expected| channel.name == **expected)
        {
            // Replacing an occupied slot preserves the former map's last-duplicate-wins rule.
            slots[index] = Some(samples.as_slice());
        }
    }
    let mut arrays: [&'a [f32]; N] = [&[]; N];
    for (index, expected) in expected_names.iter().enumerate() {
        let Some(samples) = slots[index] else {
            return Err(format!("decoded channel {expected:?} is missing"));
        };
        arrays[index] = samples;
    }
    Ok(arrays)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use exr::image::{AnyChannel, AnyChannels, Encoding, FlatSamples, Image, Layer};
    use exr::math::Vec2;
    use exr::meta::attribute::IntegerBounds;
    use exr::prelude::{ImageAttributes, LayerAttributes, SmallVec, f16};

    use super::Pass;
    use std::env;

    fn write_fixture(
        path: &Path,
        layer_name: &str,
        width: usize,
        height: usize,
        channels: Vec<(&str, FlatSamples)>,
    ) {
        use exr::prelude::WritableImage;

        let channels = channels
            .into_iter()
            .map(|(name, data)| AnyChannel::new(name, data))
            .collect::<SmallVec<[_; 4]>>();
        let layer = Layer::new(
            Vec2(width, height),
            LayerAttributes::named(layer_name),
            Encoding::UNCOMPRESSED,
            AnyChannels::sort(channels),
        );
        Image::from_layer(layer)
            .write()
            .to_file(path)
            .expect("write OpenEXR fixture");
    }

    fn float_channel(name: &'static str, values: &[f32]) -> (&'static str, FlatSamples) {
        (name, FlatSamples::F32(values.to_vec()))
    }

    fn fixture_path(directory: &Path, name: &str) -> PathBuf {
        directory.join(name)
    }

    #[test]
    fn decodes_channels_in_top_origin_row_major_order() {
        let directory = tempfile::tempdir().expect("create EXR fixture directory");
        let path = fixture_path(directory.path(), "normal.exr");
        write_fixture(
            &path,
            "Normal",
            2,
            2,
            vec![
                float_channel("Normal.X", &[10.0, 11.0, 20.0, 21.0]),
                float_channel("Normal.Y", &[30.0, 31.0, 40.0, 41.0]),
                float_channel("Normal.Z", &[50.0, 51.0, 60.0, 61.0]),
            ],
        );

        let values = super::read_pass(&path, Pass::Normal, 2, 2, 4).expect("decode normal fixture");
        assert_eq!(
            values,
            [
                10.0, 30.0, 50.0, 11.0, 31.0, 51.0, 20.0, 40.0, 60.0, 21.0, 41.0, 61.0
            ]
        );
    }

    #[test]
    fn decodes_color_and_scalar_pass_shapes_in_expected_channel_order() {
        let directory = tempfile::tempdir().expect("create EXR fixture directory");

        let color_path = fixture_path(directory.path(), "color.exr");
        write_fixture(
            &color_path,
            "Image",
            2,
            1,
            vec![
                float_channel("Image.R", &[1.0, 2.0]),
                float_channel("Image.G", &[3.0, 4.0]),
                float_channel("Image.B", &[5.0, 6.0]),
                float_channel("Image.A", &[7.0, 8.0]),
            ],
        );
        assert_eq!(
            super::read_pass(&color_path, Pass::Color, 2, 1, 2).expect("decode color fixture"),
            [1.0, 3.0, 5.0, 7.0, 2.0, 4.0, 6.0, 8.0]
        );

        let depth_path = fixture_path(directory.path(), "depth.exr");
        write_fixture(
            &depth_path,
            "Depth",
            2,
            1,
            vec![float_channel("Depth.V", &[9.0, 10.0])],
        );
        assert_eq!(
            super::read_pass(&depth_path, Pass::Depth, 2, 1, 2).expect("decode depth fixture"),
            [9.0, 10.0]
        );

        let object_index_path = fixture_path(directory.path(), "object-index.exr");
        write_fixture(
            &object_index_path,
            "Object Index",
            2,
            1,
            vec![float_channel("Object Index.V", &[11.0, 12.0])],
        );
        assert_eq!(
            super::read_pass(&object_index_path, Pass::ObjectIndex, 2, 1, 2)
                .expect("decode object-index fixture"),
            [11.0, 12.0]
        );
    }

    #[test]
    fn rejects_wrong_layer_channels_storage_dimensions_and_extra_layer() {
        use exr::prelude::WritableImage;

        let directory = tempfile::tempdir().expect("create EXR fixture directory");
        let f32s = || vec![float_channel("Depth.V", &[1.0, 2.0, 3.0, 4.0])];

        let wrong_layer = fixture_path(directory.path(), "wrong-layer.exr");
        write_fixture(&wrong_layer, "Other", 2, 2, f32s());
        assert!(
            super::read_pass(&wrong_layer, Pass::Depth, 2, 2, 4).is_err(),
            "wrong layer exr must be rejected"
        );

        let wrong_channel = fixture_path(directory.path(), "wrong-channel.exr");
        write_fixture(
            &wrong_channel,
            "Depth",
            2,
            2,
            vec![float_channel("Depth.Other", &[1.0, 2.0, 3.0, 4.0])],
        );
        assert!(
            super::read_pass(&wrong_channel, Pass::Depth, 2, 2, 4).is_err(),
            "wrong channel exr must be rejected"
        );

        let wrong_storage = fixture_path(directory.path(), "wrong-storage.exr");
        write_fixture(
            &wrong_storage,
            "Depth",
            2,
            2,
            vec![("Depth.V", FlatSamples::F16(vec![f16::from_f32(0.0); 4]))],
        );
        assert!(
            super::read_pass(&wrong_storage, Pass::Depth, 2, 2, 4).is_err(),
            "wrong sample storage exr must be rejected"
        );

        let wrong_dimensions = fixture_path(directory.path(), "wrong-dimensions.exr");
        write_fixture(&wrong_dimensions, "Depth", 1, 4, f32s());
        assert!(
            super::read_pass(&wrong_dimensions, Pass::Depth, 2, 2, 4).is_err(),
            "wrong dimension exr must be rejected"
        );

        let extra_channel = fixture_path(directory.path(), "extra-channel.exr");
        write_fixture(
            &extra_channel,
            "Depth",
            2,
            2,
            vec![
                float_channel("Depth.V", &[1.0, 2.0, 3.0, 4.0]),
                float_channel("Depth.X", &[1.0, 2.0, 3.0, 4.0]),
            ],
        );
        assert!(
            super::read_pass(&extra_channel, Pass::Depth, 2, 2, 4).is_err(),
            "extra channel exr must be rejected"
        );

        let extra_layer = fixture_path(directory.path(), "extra-layer.exr");
        let size = Vec2(2, 2);
        let layer = || {
            Layer::new(
                size,
                LayerAttributes::named("Depth"),
                Encoding::UNCOMPRESSED,
                AnyChannels::sort(SmallVec::from_vec(
                    f32s()
                        .into_iter()
                        .map(|(name, data)| AnyChannel::new(name, data))
                        .collect(),
                )),
            )
        };
        let image = Image::empty(ImageAttributes::new(IntegerBounds::from_dimensions(size)))
            .with_layer(layer())
            .with_layer({
                let mut duplicate = layer();
                duplicate.attributes = LayerAttributes::named("Second");
                duplicate
            });
        image
            .write()
            .to_file(&extra_layer)
            .expect("write extra-layer fixture");
        assert!(
            super::read_pass(&extra_layer, Pass::Depth, 2, 2, 4).is_err(),
            "extra layer exr must be rejected"
        );
    }

    #[test]
    fn rejects_deep_marker_truncation_and_pixel_limit_before_decode() {
        let directory = tempfile::tempdir().expect("create EXR fixture directory");
        let path = fixture_path(directory.path(), "depth.exr");
        write_fixture(
            &path,
            "Depth",
            2,
            2,
            vec![float_channel("Depth.V", &[1.0, 2.0, 3.0, 4.0])],
        );

        let mut deep = fs::read(&path).expect("read EXR fixture before marking it deep");
        // OpenEXR version flag 0x800 declares a non-image (deep) file.
        deep[7] |= 0x08;
        fs::write(&path, deep).expect("write deep EXR fixture");
        assert!(
            super::read_pass(&path, Pass::Depth, 2, 2, 4).is_err(),
            "deep exr must be rejected"
        );

        fs::write(&path, b"truncated EXR").expect("write truncated EXR fixture");
        assert!(
            super::read_pass(&path, Pass::Depth, 2, 2, 4).is_err(),
            "truncated exr must be rejected"
        );

        assert!(
            super::read_pass(&path, Pass::Depth, 2, 2, 3).is_err(),
            "pixel limit must be enforced"
        );
        assert!(
            super::read_pass(&path, Pass::Depth, 0, 2, 4).is_err(),
            "zero width must be rejected"
        );
    }

    #[test]
    fn borrowed_channel_slots_preserve_duplicate_and_error_order() {
        let channels = AnyChannels {
            list: SmallVec::from_vec(vec![
                AnyChannel::new("Image.R", FlatSamples::F32(vec![1.0])),
                AnyChannel::new("Image.R", FlatSamples::F32(vec![2.0])),
                AnyChannel::new("Image.G", FlatSamples::F32(vec![3.0])),
                AnyChannel::new("Image.B", FlatSamples::F32(vec![4.0])),
                AnyChannel::new("Image.A", FlatSamples::F32(vec![5.0])),
            ]),
        };
        let [alpha, blue, green, red] = super::channel_arrays(&channels, super::COLOR_CHANNELS)
            .expect("decode channels with a duplicate red sample");
        assert_eq!(red, [2.0]);
        assert_eq!(green, [3.0]);
        assert_eq!(blue, [4.0]);
        assert_eq!(alpha, [5.0]);

        let missing = AnyChannels {
            list: SmallVec::new(),
        };
        assert_eq!(
            super::channel_arrays(&missing, super::COLOR_CHANNELS)
                .expect_err("missing channels must be rejected"),
            "decoded channel \"Image.A\" is missing"
        );

        let wrong_type = AnyChannels {
            list: SmallVec::from_vec(vec![AnyChannel::new(
                "Other",
                FlatSamples::F16(vec![f16::from_f32(1.0)]),
            )]),
        };
        assert_eq!(
            super::channel_arrays(&wrong_type, super::COLOR_CHANNELS)
                .expect_err("non-FLOAT channels must be rejected"),
            "decoded channel exr::Text(\"Other\") is not FLOAT"
        );
    }

    #[test]
    #[allow(
        clippy::float_cmp,
        reason = "decoded EXR samples must equal the independently inspected native values exactly"
    )]
    fn reads_retained_blender_exrs_against_native_samples_when_configured() {
        let Ok(directory) = env::var("BLR_E08_EXR_FIXTURES") else {
            return;
        };
        let directory = Path::new(&directory);
        let color = super::read_pass(&directory.join("Image.exr"), Pass::Color, 64, 48, 4096)
            .expect("decode retained color EXR");
        let depth = super::read_pass(&directory.join("Depth.exr"), Pass::Depth, 64, 48, 4096)
            .expect("decode retained depth EXR");
        let normal = super::read_pass(&directory.join("Normal.exr"), Pass::Normal, 64, 48, 4096)
            .expect("decode retained normal EXR");
        let object = super::read_pass(
            &directory.join("Object_Index.exr"),
            Pass::ObjectIndex,
            64,
            48,
            4096,
        )
        .expect("decode retained object-index EXR");

        let center = 24 * 64 + 32;
        let background = 2 * 64 + 2;
        assert!(
            (color[center * 4] - 0.296_614_7).abs() < 1e-6,
            "retained center color must match native samples"
        );
        assert_eq!(
            &color[center * 4..center * 4 + 4],
            &[0.296_614_7, 0.296_614_7, 0.296_614_7, 1.0]
        );
        assert_eq!(
            &color[background * 4..background * 4 + 4],
            &[0.0, 0.0, 0.0, 0.0]
        );
        // Independent EXR scanline inspection found this asymmetric translucent marker at
        // (38, 12); the corresponding lower-row sample is transparent. This fixes row origin.
        let top_marker = (12 * 64 + 38) * 4;
        let lower_mirror = (35 * 64 + 38) * 4;
        assert_eq!(
            &color[top_marker..top_marker + 4],
            &[0.064_743_795, 0.064_743_795, 0.064_743_795, 0.25]
        );
        assert_eq!(
            &color[lower_mirror..lower_mirror + 4],
            &[0.0, 0.0, 0.0, 0.0]
        );
        assert_eq!(depth[center], 5.0);
        assert!(
            depth[background] > 1.0e9,
            "retained background depth must be far away"
        );
        assert_eq!(&normal[center * 3..center * 3 + 3], &[0.0, -1.0, 0.0]);
        assert_eq!(
            &normal[background * 3..background * 3 + 3],
            &[0.0, 0.0, 0.0]
        );
        assert_eq!(object[center], 7.0);
        assert_eq!(object[background], 0.0);
    }

    #[test]
    fn places_camera_up_and_down_markers_at_projected_top_origin_rows() {
        let Ok(path) = env::var("BLR_E08_EXR_MARKER") else {
            return;
        };
        let image = super::read_pass(Path::new(&path), Pass::Color, 64, 64, 4096)
            .expect("decode marker EXR");
        // The native Blender marker scene projected camera-up to (32, 5) and camera-down
        // to (32, 58) with world_to_camera_view and floor((1-v) * height).
        let camera_up = (5 * 64 + 32) * 4;
        let camera_down = (58 * 64 + 32) * 4;
        assert!(
            image[camera_up] > 4.0,
            "camera-up marker missing at projected top-origin pixel"
        );
        assert!(
            image[camera_up + 2] < 0.2,
            "camera-up marker has wrong color at projected pixel"
        );
        assert!(
            image[camera_down + 2] > 4.0,
            "camera-down marker missing at projected top-origin pixel"
        );
        assert!(
            image[camera_down] < 0.2,
            "camera-down marker has wrong color at projected pixel"
        );
    }
}
