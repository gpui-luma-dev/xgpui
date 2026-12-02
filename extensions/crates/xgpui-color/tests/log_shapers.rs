//! ACEScct and the ACES log2 shaper: published values, continuity, exact
//! inverses, and agreement between the CPU functions and their WGSL versions.
use xgpui_color::WGSL_COLOR_MATH;
use xgpui_color::log::{
    ACESCCT_ENCODED_BREAK, ACESCCT_LINEAR_BREAK, Log2Shaper, acescct_decode, acescct_encode,
};

fn next_up(x: f64) -> f64 {
    x.next_up()
}
fn next_down(x: f64) -> f64 {
    x.next_down()
}

#[test]
fn acescct_matches_published_values() {
    // S-2016-001 and the aces-dev CTL: the toe offset, and the usual quoted
    // values for middle grey and the half-float maximum.
    assert!((acescct_encode(0.) - 0.0729055341958355).abs() < 1e-15);
    assert!((acescct_encode(0.18) - 0.413_588_4).abs() < 1e-7);
    assert!((acescct_encode(1.) - 9.72 / 17.52).abs() < 1e-15);
    // Half-float max, the top of the ACEScg range.
    assert!((acescct_encode(65504.) - 1.468).abs() < 1e-3);
    assert!((acescct_decode(0.554_794_520_547_945) - 1.).abs() < 1e-14);
}

#[test]
fn acescct_toe_meets_the_log_segment_in_value_and_slope() {
    let x = ACESCCT_LINEAR_BREAK;
    let log_at_break = (x.log2() + 9.72) / 17.52;
    assert_eq!(acescct_encode(x), ACESCCT_ENCODED_BREAK);
    assert_eq!(acescct_decode(ACESCCT_ENCODED_BREAK), x);
    assert!((log_at_break - ACESCCT_ENCODED_BREAK).abs() < 1e-15);
    // The toe slope is the log segment's derivative at the break.
    let slope = (acescct_encode(x) - acescct_encode(0.)) / x;
    let log_slope = 1. / (x * std::f64::consts::LN_2 * 17.52);
    assert!((slope - log_slope).abs() < 1e-10, "{slope} {log_slope}");
    // Monotonic across both breaks.
    let around = [next_down(x), x, next_up(x)];
    assert!(
        around
            .windows(2)
            .all(|w| acescct_encode(w[0]) <= acescct_encode(w[1]))
    );
    let y = ACESCCT_ENCODED_BREAK;
    let around = [next_down(y), y, next_up(y)];
    assert!(
        around
            .windows(2)
            .all(|w| acescct_decode(w[0]) <= acescct_decode(w[1]))
    );
}

#[test]
fn acescct_inverts_exactly_including_negative_values() {
    let x = ACESCCT_LINEAR_BREAK;
    let mut linear = vec![
        -1.,
        -0.25,
        -0.01,
        -1e-6,
        0.,
        1e-9,
        0.001,
        next_down(x),
        x,
        next_up(x),
        0.01,
        0.18,
        1.,
        16.,
        222.86,
        65504.,
    ];
    linear.extend((0..200).map(|i| -0.05 + i as f64 * 0.0005));
    for v in linear {
        let encoded = acescct_encode(v);
        let back = acescct_decode(encoded);
        assert!(
            (back - v).abs() <= 1e-14 * v.abs().max(1e-3),
            "{v}: {encoded} -> {back}"
        );
    }
    for i in 0..=400 {
        let y = -0.5 + i as f64 * 0.005;
        assert!((acescct_encode(acescct_decode(y)) - y).abs() < 1e-14, "{y}");
    }
    assert!(acescct_encode(-0.01) < acescct_encode(0.));
    assert!(acescct_encode(f64::NAN).is_nan() && acescct_decode(f64::NAN).is_nan());
}

#[test]
fn log2_shaper_follows_the_aces_reference() {
    let shaper = Log2Shaper::ACES_48_NITS;
    assert_eq!(
        (
            shaper.middle_grey(),
            shaper.min_exposure(),
            shaper.max_exposure()
        ),
        (0.18, -6.5, 6.5)
    );
    assert_eq!(shaper.encode(0.18), 0.5);
    let top = 0.18 * 6.5f64.exp2();
    let floor = 0.18 * (-6.5f64).exp2();
    assert!((shaper.encode(top) - 1.).abs() < 1e-15);
    assert!(shaper.encode(floor).abs() < 1e-15);
    // Below the floor, at zero and below zero: clamped to 0.
    for v in [floor / 2., 1e-30, 0., -0.5, f64::NEG_INFINITY] {
        assert_eq!(shaper.encode(v), 0., "{v}");
    }
    // Above the top: not clamped.
    assert!((shaper.encode(top * 2.) - (1. + 1. / 13.)).abs() < 1e-15);
    assert_eq!(shaper.decode(-0.01), 0.);
    assert!((shaper.decode(0.) - floor).abs() < 1e-18);
    assert!((shaper.decode(0.5) - 0.18).abs() < 1e-16);
    for i in 0..=300 {
        let v = floor * (i as f64 * 0.05).exp2();
        let back = shaper.decode(shaper.encode(v));
        assert!((back - v).abs() <= 1e-14 * v, "{v} -> {back}");
    }
    assert!(shaper.encode(f64::NAN).is_nan() && shaper.decode(f64::NAN).is_nan());
}

#[test]
fn log2_shaper_parameters_are_validated() {
    let custom = Log2Shaper::new(0.18, -12., 10.).unwrap();
    assert!((custom.encode(0.18) - 12. / 22.).abs() < 1e-15);
    for (grey, lo, hi) in [
        (0., -6.5, 6.5),
        (-0.18, -6.5, 6.5),
        (0.18, 6.5, 6.5),
        (0.18, 7., 6.5),
        (f64::NAN, -6.5, 6.5),
        (0.18, f64::NEG_INFINITY, 6.5),
        (0.18, -6.5, f64::INFINITY),
    ] {
        assert!(Log2Shaper::new(grey, lo, hi).is_err(), "{grey} {lo} {hi}");
    }
}

// ---- WGSL ----

/// One GPU case: an operation on one f32 input, with the f64 CPU result.
struct Case {
    op: u32,
    input: f32,
    expected: f64,
}

const OPS: [&str; 8] = [
    "acescct_encode_channel(x)",
    "acescct_decode_channel(x)",
    "log2_shaper_encode_channel(x, 0.18, -6.5, 6.5)",
    "log2_shaper_decode_channel(x, 0.18, -6.5, 6.5)",
    "acescct_encode(vec3(1.0, x, 0.5)).y",
    "acescct_decode(vec3(0.5, 1.0, x)).z",
    "log2_shaper_encode(vec3(x, 1.0, 0.5), 0.18, -6.5, 6.5).x",
    "log2_shaper_decode(vec3(0.5, x, 1.0), 0.18, -6.5, 6.5).y",
];

fn f32_neighbours(x: f32) -> [f32; 3] {
    [x.next_down(), x, x.next_up()]
}

fn cases() -> Vec<Case> {
    let shaper = Log2Shaper::ACES_48_NITS;
    let mut linear: Vec<f32> = vec![
        -1., -0.25, -0.01, -1e-6, 0., 1e-6, 0.001, 0.01, 0.18, 1., 16., 222.86, 65504.,
    ];
    linear.extend(f32_neighbours(ACESCCT_LINEAR_BREAK as f32));
    linear.extend((0..64).map(|i| -0.02 + i as f32 * 0.001));
    linear.extend((0..48).map(|i| 0.18 * (i as f32 * 0.5 - 12.).exp2()));
    let mut encoded: Vec<f32> = vec![-0.5, -0.01, 0., 0.0729, 0.25, 0.4135884, 0.5, 1., 1.2];
    encoded.extend(f32_neighbours(ACESCCT_ENCODED_BREAK as f32));
    encoded.extend((0..64).map(|i| -0.1 + i as f32 * 0.025));
    let mut cases = Vec::new();
    for vector in [0, 4] {
        for &x in &linear {
            let v = x as f64;
            cases.push(Case {
                op: vector,
                input: x,
                expected: acescct_encode(v),
            });
            cases.push(Case {
                op: vector + 2,
                input: x,
                expected: shaper.encode(v),
            });
        }
        for &y in &encoded {
            let v = y as f64;
            cases.push(Case {
                op: vector + 1,
                input: y,
                expected: acescct_decode(v),
            });
            cases.push(Case {
                op: vector + 3,
                input: y,
                expected: shaper.decode(v),
            });
        }
    }
    cases
}

fn shader() -> String {
    let arms: String = OPS
        .iter()
        .enumerate()
        .map(|(i, op)| format!("case {i}u: {{ output[i] = {op}; }}\n"))
        .collect();
    format!(
        "{WGSL_COLOR_MATH}
@group(0) @binding(0) var<storage, read> input: array<vec2<f32>>;
@group(0) @binding(1) var<storage, read_write> output: array<f32>;
@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
    let i = id.x;
    if i >= arrayLength(&output) {{ return; }}
    let x = input[i].y;
    switch u32(input[i].x) {{
{arms}        default: {{}}
    }}
}}"
    )
}

#[test]
fn wgsl_shapers_validate() {
    let source = shader();
    let module = naga::front::wgsl::parse_str(&source)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .unwrap();
}

/// Run every case on the default GPU adapter, or `None` without one.
fn gpu_outputs(cases: &[Case]) -> Option<(String, Vec<f32>)> {
    use wgpu::util::DeviceExt;
    // WGPU_BACKEND (for example `dx12`, `vulkan`, `metal`) picks the backend.
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .ok()?;
    let name = format!(
        "{:?} {}",
        adapter.get_info().backend,
        adapter.get_info().name
    );
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("log shapers"),
        source: wgpu::ShaderSource::Wgsl(shader().into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let input: Vec<f32> = cases.iter().flat_map(|c| [c.op as f32, c.input]).collect();
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck_cast(&input),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let size = (cases.len() * 4) as u64;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: input.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: output.as_entire_binding(),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(cases.len().div_ceil(64) as u32, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, size);
    queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| result.unwrap());
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(30)),
        })
        .unwrap();
    let bytes = slice.get_mapped_range().unwrap();
    let values = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    Some((name, values))
}

fn bytemuck_cast(values: &[f32]) -> &[u8] {
    // SAFETY: f32 has no padding or invalid bit patterns, and u8 has alignment 1.
    unsafe { std::slice::from_raw_parts(values.as_ptr().cast(), std::mem::size_of_val(values)) }
}

#[test]
fn wgsl_shapers_match_the_cpu_on_the_gpu() {
    let cases = cases();
    let Some((adapter, output)) = gpu_outputs(&cases) else {
        eprintln!("skipped: no wgpu adapter");
        return;
    };
    let mut worst = 0_f64;
    for (case, actual) in cases.iter().zip(&output) {
        let expected = case.expected;
        // f32 rounding of the input and result, plus the WGSL accuracy of
        // log2/exp2 (a few ulp, or 2^-21 absolute near log2(1)), scaled by
        // the shapers' slopes (at most 13 stops × ln 2 in the log2 decode).
        let budget = 2e-6 * expected.abs() + 2e-6;
        let error = (*actual as f64 - expected).abs();
        worst = worst.max(error / expected.abs().max(1.));
        assert!(
            actual.is_finite() && error <= budget,
            "{adapter}: {} at {:e}: {actual} != {expected} (error {error:e})",
            OPS[case.op as usize],
            case.input
        );
    }
    // f32 continuity: the two ACEScct branches meet within a few ulp.
    let at = |op: u32, input: f32| {
        cases
            .iter()
            .position(|c| c.op == op && c.input == input)
            .map(|i| output[i])
            .unwrap()
    };
    for (op, brk) in [
        (0, ACESCCT_LINEAR_BREAK as f32),
        (1, ACESCCT_ENCODED_BREAK as f32),
    ] {
        let [below, on, above] = f32_neighbours(brk).map(|x| at(op, x));
        assert!(below <= on && on <= above, "{op}: {below} {on} {above}");
        let ulp = f32::EPSILON * on.abs();
        assert!(above - below <= 8. * ulp, "{op}: jump {}", above - below);
    }
    eprintln!(
        "{adapter}: {} cases, worst relative error {worst:e}",
        cases.len()
    );
}
