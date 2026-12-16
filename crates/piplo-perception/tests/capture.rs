use piplo_perception::{Rect, capture::*};

#[test]
fn crop_uses_window_relative_pixels_ignores_padding_and_deduplicates() {
    let mapping = Provenance {
        window_points: Rect {
            x: -10.,
            y: -8.,
            width: 4.,
            height: 2.,
        },
        width_pixels: 5,
        height_pixels: 3,
    };
    let area = Rect {
        x: -9.,
        y: -7.5,
        width: 1.5,
        height: 1.,
    };
    let crop = PixelRect {
        x: 1,
        y: 0,
        width: 3,
        height: 3,
    };
    let mut pixels = [255; 72];
    let mut buffer = CropBuffer::default();
    assert_eq!(
        buffer.observe(mapping, area, 24, &pixels),
        Some(CropResult::Changed(crop))
    );
    assert_eq!(buffer.queued_bytes(), 36);
    pixels[23] = 0;
    assert_eq!(
        buffer.observe(mapping, area, 24, &pixels),
        Some(CropResult::Unchanged(crop))
    );
    pixels[28] = 0;
    assert_eq!(
        buffer.observe(mapping, area, 24, &pixels),
        Some(CropResult::Changed(crop))
    );
    assert_eq!(
        buffer.observe(mapping, area, 24, &[0; 72]),
        Some(CropResult::EmptyOrProtected)
    );
    assert_eq!(buffer.queued_bytes(), 0);
    assert_eq!(buffer.observe(mapping, area, 18, &pixels), None);
}
