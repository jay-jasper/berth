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

#[test]
fn readback_sink_delivers_presented_frames() {
    use berth_render::readback::ReadbackSink;
    use berth_render::sink::FrameSink;
    let Some(gpu) = gpu() else { return };
    let gpu = std::rc::Rc::new(gpu);
    let mut sink = ReadbackSink::new(gpu.clone());
    let frame = sink.acquire((40, 30), 1.0).expect("frame");
    let enc = encode_clear(
        &gpu,
        &frame.view,
        Rgba {
            r: 0.0,
            g: 0.0,
            b: 1.0,
            a: 1.0,
        },
    );
    gpu.queue.submit([enc.finish()]);
    sink.present(frame);
    assert!(sink.pending());
    let mut got = None;
    for _ in 0..200 {
        if let Some(f) = sink.take_frame() {
            got = Some(f);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let f = got.expect("a frame within 1 s");
    assert_eq!((f.width, f.height), (40, 30));
    assert_eq!(f.pixel(39, 29), [0, 0, 255, 255]);
    assert_eq!(sink.presented(), 1);
}

#[test]
fn busy_present_asks_for_another_redraw() {
    use berth_render::readback::ReadbackSink;
    use berth_render::sink::FrameSink;
    let Some(gpu) = gpu() else { return };
    let gpu = std::rc::Rc::new(gpu);
    let mut sink = ReadbackSink::new(gpu.clone());
    for _ in 0..3 {
        let frame = sink.acquire((8, 8), 1.0).expect("frame");
        let enc = encode_clear(
            &gpu,
            &frame.view,
            Rgba {
                r: 1.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            },
        );
        gpu.queue.submit([enc.finish()]);
        sink.present(frame);
    }
    assert!(sink.needs_redraw(), "third present found both buffers busy");
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    assert!(sink.take_frame().is_some());
    assert!(
        !sink.pending(),
        "both buffers released after the newest frame"
    );
}
