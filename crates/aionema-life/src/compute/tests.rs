use super::*;

#[test]
fn cpu_is_default_and_enabling_does_not_eagerly_probe() {
    assert_eq!(linear(&[1.], &[2.], 1, 1), None);
    let (value, report) = with_device(false, || {
        assert_eq!(linear(&[1.], &[2.], 1, 1), None);
        42
    });
    assert_eq!(value, 42);
    assert_eq!(report, ComputeReport::default());
    let (_, unused) = with_device(true, || ());
    assert_eq!(
        unused,
        ComputeReport {
            requested: true,
            ..report
        }
    );
}

#[test]
fn scopes_isolate_errors_nested_calls_threads_and_unwinding() {
    let (_, outer) = with_device(true, || {
        let child = std::thread::spawn(|| linear(&[1.], &[2.], 1, 1));
        assert_eq!(child.join().unwrap(), None);
        assert!(std::panic::catch_unwind(|| with_device(false, || panic!("test"))).is_err());
        assert_eq!(linear(&[f32::NAN], &[1.], 1, 1), None);
        let (_, nested) = with_device(true, || linear(&[1.], &[2.], 0, 1));
        assert_eq!(nested.fallback, Some(GpuError::InvalidShape));
        // No driver call after the first failure.
        assert_eq!(linear(&[1.], &[2.], 1, 1), None);
    });
    assert_eq!(outer.fallback, Some(GpuError::NonFinite));
    assert_eq!(outer.gpu_ops, 0);
    assert_eq!(outer.backend, None);
    assert_eq!(with_device(false, || ()).1, ComputeReport::default());
    assert_eq!(with_device(true, || ()).1.fallback, None);
}

#[test]
fn reject_bad_shapes_nonfinite_data_oversized_tensors_and_work() {
    for shape_args in [
        (0, 1, 1, 1),
        (1, 1, 0, 1),
        (1, 1, 1, 0),
        (5, 6, 3, 2),
        (6, 5, 3, 2),
        (usize::MAX, usize::MAX, usize::MAX, usize::MAX),
        (4097, 1, 1, 1),
        (4096, 4096, 1, 4096),
        (4096 * 4096, 4096, 4096, 1),
        (4096, 4096 * 4096, 4096, 4096),
        (2048 * 512, 2048 * 512, 512, 2048),
    ] {
        let (x, w, d, n) = shape_args;
        assert_eq!(shape(x, w, d, n), Err(GpuError::InvalidShape));
    }
    assert_eq!(
        validate(&[1.], &[f32::INFINITY], 1, 1),
        Err(GpuError::NonFinite)
    );
    assert_eq!(shape(256 * 384, 1536 * 384, 384, 1536), Ok(256 * 1536));
}

#[test]
fn diagnostics_have_stable_wire_names() {
    for (backend, name) in [
        (GpuBackend::Auto, "auto"),
        (GpuBackend::OpenCl, "opencl"),
        (GpuBackend::Mps, "mps"),
        (GpuBackend::Cuda, "cuda"),
        (GpuBackend::Rocm, "rocm"),
        (GpuBackend::OneApi, "oneapi"),
    ] {
        assert_eq!(serde_json::to_value(backend).unwrap(), name);
        assert_eq!(GpuBackend::from_setting(name), Some(backend));
    }
    for error in [
        GpuError::Unsupported,
        GpuError::RuntimeUnavailable,
        GpuError::NoGpu,
        GpuError::Initialization,
        GpuError::Build,
        GpuError::Allocation,
        GpuError::Execution,
        GpuError::InvalidShape,
        GpuError::NonFinite,
        GpuError::Verification,
    ] {
        assert_eq!(serde_json::to_value(error).unwrap(), error.code());
    }
}

#[test]
fn unavailable_explicit_backend_does_not_switch_api() {
    #[cfg(target_os = "macos")]
    let unavailable = GpuBackend::Cuda;
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    let unavailable = GpuBackend::Mps;
    #[cfg(all(
        not(target_os = "macos"),
        not(all(target_os = "linux", target_arch = "x86_64"))
    ))]
    let unavailable = GpuBackend::OneApi;
    if backends().any(|b| b == unavailable) {
        return;
    }
    assert_eq!(probe_for(unavailable), Err(GpuError::Unsupported));
    let (out, report) = with_backend(true, unavailable, || linear(&[1.], &[2.], 1, 1));
    assert_eq!(out, None);
    assert_eq!(report.fallback, Some(GpuError::Unsupported));
}

#[test]
fn automatic_selection_preserves_the_most_useful_error() {
    let Some(first) = DRIVERS.iter().find(|d| configured(d)) else {
        return;
    };
    let run = |driver: &Driver| {
        if driver.backend == first.backend {
            Err::<(), _>(GpuError::Verification)
        } else {
            Err(GpuError::RuntimeUnavailable)
        }
    };
    assert_eq!(dispatch(GpuBackend::Auto, run), Err(GpuError::Verification));
    if backends().count() > 1 {
        let next = dispatch(GpuBackend::Auto, |driver| {
            if driver.backend == first.backend {
                Err(GpuError::Initialization)
            } else {
                Ok(())
            }
        });
        assert_eq!(next, Ok((backends().nth(1).unwrap(), ())));
    }
}

fn check_gpu(backend: GpuBackend) {
    let (api, name) = probe_for(backend).expect("a working system GPU is required");
    assert_eq!(api, backend);
    assert!(!name.is_empty());
    eprintln!("Verified {api:?} on {name}");
    let (_, report) = with_backend(true, backend, || {
        for (m, d, n) in [(7, 35, 23), (3, 384, 1536), (2, 1536, 384)] {
            let x: Vec<_> = (0..m * d).map(|i| ((i % 7) as f32 - 3.) / 16.).collect();
            let w: Vec<_> = (0..n * d).map(|i| ((i % 13) as f32 - 6.) / 8.).collect();
            let out = linear(&x, &w, d, n).expect("GPU product required");
            for (i, row) in x.chunks_exact(d).enumerate() {
                for (j, col) in w.chunks_exact(d).enumerate() {
                    let expected: f32 = row.iter().zip(col).map(|(a, b)| a * b).sum();
                    assert_eq!(out[i * n + j], expected);
                }
            }
        }
        let (out, cpu) = with_device(false, || linear(&[1.], &[2.], 1, 1));
        assert_eq!((out, cpu), (None, ComputeReport::default()));
    });
    assert_eq!(report.backend, Some(api));
    assert_eq!(report.gpu_ops, 3);
    assert_eq!(report.fallback, None);
    // Each scope must get its own result, even with concurrent callers.
    std::thread::scope(|scope| {
        for lane in 1..=4 {
            scope.spawn(move || {
                let x = lane as f32;
                let (out, report) = with_backend(true, backend, || {
                    let result = linear(&[x, 1.], &[2., x], 2, 1);
                    assert_eq!(linear(&[], &[], 0, 0), None);
                    result
                });
                assert_eq!(out, Some(vec![3. * x]));
                assert_eq!(report.gpu_ops, 1);
                assert_eq!(report.fallback, Some(GpuError::InvalidShape));
            });
        }
    });
}

#[test]
#[ignore = "requires a system OpenCL GPU"]
fn opencl_fp32() {
    check_gpu(GpuBackend::OpenCl);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires a Metal Performance Shaders GPU"]
fn mps_fp32() {
    check_gpu(GpuBackend::Mps);
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
#[ignore = "requires an Intel oneAPI GPU and the SYCL bridge"]
fn oneapi_fp32() {
    check_gpu(GpuBackend::OneApi);
}

#[cfg(any(
    all(target_arch = "x86_64", windows),
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
#[test]
#[ignore = "requires a CUDA GPU and runtime"]
fn cuda_fp32() {
    check_gpu(GpuBackend::Cuda);
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
#[ignore = "requires a ROCm GPU and runtime"]
fn rocm_fp32() {
    check_gpu(GpuBackend::Rocm);
}
