mod fixture;

use dyno_analysis::Limits;
use dyno_measure::{Request, compact, measure};
use fixture::{RATE, load, verdict};

/// Each kind on a plugin it suits, with its compact form's size in bytes.
fn sizes() -> Vec<(&'static str, usize)> {
    [
        ("step", "DynoComp"),
        ("curve", "DynoComp"),
        ("timing", "DynoComp"),
        ("response", "DynoFilter"),
        ("harmonics", "DynoSaturator"),
        ("aliasing", "DynoSaturator"),
        ("scope", "DynoSaturator"),
        ("decay", "DynoReverb"),
        ("latency", "DynoDelay"),
        ("null", "DynoGain"),
        ("speed", "DynoGain"),
    ]
    .into_iter()
    .map(|(kind, plugin)| {
        let request: Request = serde_json::from_value(serde_json::json!({ "kind": kind })).unwrap();
        let mut loaded = load(plugin);
        let measured = measure(&mut loaded, plugin, &request, RATE, &Limits::new()).unwrap();
        let small = compact(&measured);
        // Every number and verdict kept, to four figures.
        assert_eq!(small.metrics.len(), measured.metrics.len(), "{kind}");
        for m in &small.metrics {
            let (value, judged) = verdict(&measured, &m.id);
            assert_eq!(m.verdict, judged, "{kind}: {}", m.id);
            assert!(
                (m.value - value).abs() <= 1e-3 * value.abs() || (m.value.is_nan() && value.is_nan()),
                "{kind}: {} {} against {value}",
                m.id,
                m.value
            );
        }
        (kind, serde_json::to_string(&small).unwrap().len())
    })
    .collect()
}

#[test]
fn every_kind_keeps_its_numbers_and_is_small_enough_to_read_whole() {
    for (kind, bytes) in sizes() {
        let most = if kind == "response" { 4000 } else { 8000 };
        assert!(bytes < most, "{kind}: {bytes} bytes");
    }
}
