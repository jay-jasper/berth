use berth_render::sink::{FrameError, SkipReason, SurfaceStatus, map_surface_status, surface_size};

#[test]
fn surface_size_rejects_zero() {
    assert_eq!(surface_size((0, 10), 8192), None);
    assert_eq!(surface_size((10, 0), 8192), None);
    assert_eq!(surface_size((0, 0), 8192), None);
}

#[test]
fn surface_size_clamps_to_device_limit() {
    assert_eq!(surface_size((9000, 100), 8192), Some((8192, 100)));
    assert_eq!(surface_size((640, 480), 8192), Some((640, 480)));
}

#[test]
fn surface_status_maps_to_frame_result() {
    assert!(map_surface_status(SurfaceStatus::Success).is_ok());
    assert!(map_surface_status(SurfaceStatus::Suboptimal).is_ok());
    for (status, reason) in [
        (SurfaceStatus::Occluded, SkipReason::Occluded),
        (SurfaceStatus::Timeout, SkipReason::Timeout),
        (SurfaceStatus::Outdated, SkipReason::Outdated),
    ] {
        match map_surface_status(status) {
            Err(FrameError::Skipped(r)) => assert_eq!(r, reason),
            other => panic!("{status:?} -> {other:?}"),
        }
    }
    assert!(matches!(
        map_surface_status(SurfaceStatus::Lost),
        Err(FrameError::Lost)
    ));
    assert!(matches!(
        map_surface_status(SurfaceStatus::Validation),
        Err(FrameError::Gpu(_))
    ));
}
