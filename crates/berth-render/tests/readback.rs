use berth_render::clear::{Rgba, encode_clear};
use berth_render::gpu::{GpuContext, GpuError, GpuOptions};
use berth_render::readback::{Readback, padded_stride};

/// CI 的 macOS runner 若没有 Metal，可设 BERTH_ALLOW_NO_GPU=1 让 GPU 测试跳过（结论写进 spike-report）。
fn gpu() -> Option<GpuContext> {
    match GpuContext::new(&GpuOptions::platform_default()) {
        Ok(gpu) => {
            eprintln!(
                "gpu: {:?} {} software={}",
                gpu.info.backend, gpu.info.name, gpu.info.software
            );
            Some(gpu)
        }
        Err(e) if std::env::var_os("BERTH_ALLOW_NO_GPU").is_some() => {
            eprintln!("SKIP: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn stride_is_padded_to_256() {
    assert_eq!(padded_stride(1), 256);
    assert_eq!(padded_stride(64), 256);
    assert_eq!(padded_stride(65), 512);
    assert_eq!(padded_stride(333), 1536);
}

#[test]
fn clear_reads_back_exact_color_with_odd_width() {
    let Some(gpu) = gpu() else { return };
    let mut rb = Readback::new(&gpu, (333, 7));
    let enc = encode_clear(
        &gpu,
        rb.view(),
        Rgba {
            r: 1.0,
            g: 0.0,
            b: 1.0,
            a: 1.0,
        },
    );
    let frame = rb.read_blocking(&gpu, enc);
    assert_eq!((frame.width, frame.height, frame.stride), (333, 7, 1536));
    assert_eq!(frame.pixel(0, 0), [255, 0, 255, 255]);
    assert_eq!(frame.pixel(332, 6), [255, 0, 255, 255]);
}

#[test]
fn second_frame_replaces_first() {
    let Some(gpu) = gpu() else { return };
    let mut rb = Readback::new(&gpu, (16, 16));
    let first = encode_clear(
        &gpu,
        rb.view(),
        Rgba {
            r: 0.0,
            g: 0.0,
            b: 1.0,
            a: 1.0,
        },
    );
    assert_eq!(rb.read_blocking(&gpu, first).pixel(5, 5), [0, 0, 255, 255]);
    let second = encode_clear(
        &gpu,
        rb.view(),
        Rgba {
            r: 0.0,
            g: 1.0,
            b: 0.0,
            a: 1.0,
        },
    );
    assert_eq!(rb.read_blocking(&gpu, second).pixel(5, 5), [0, 255, 0, 255]);
}

#[test]
fn no_backends_reports_what_was_tried() {
    let opts = GpuOptions {
        backend_order: vec![],
        allow_software: false,
    };
    match GpuContext::new(&opts) {
        Err(GpuError::NoAdapter {
            tried,
            allow_software,
        }) => {
            assert!(tried.is_empty());
            assert!(!allow_software);
        }
        Err(other) => panic!("unexpected error {other}"),
        Ok(_) => panic!("an adapter with no backends"),
    }
}
