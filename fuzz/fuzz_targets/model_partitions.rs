#![no_main]

use interlock::{
    DeparturePartition, End, Interval, ModelSpan, SpanKind, StationaryPartition, Tick,
    certified_windows, validate_departure_partition, validate_stationary_partition,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let bounds = Interval::finite(Tick::new(0), Tick::new(64)).expect("fixed bounds");
    let mut spans = Vec::new();
    let mut cursor = 0_u64;
    for (index, byte) in data.iter().take(64).enumerate() {
        if cursor >= 64 { break; }
        let length = 1 + u64::from(byte & 7);
        let end = cursor.saturating_add(length).min(64);
        let kind = match (byte >> 3) & 3 {
            0 => SpanKind::CertifiedClear,
            1 => SpanKind::Conflict,
            2 => SpanKind::ConservativeBlock,
            _ => SpanKind::Undetermined,
        };
        let start = if index > 0 && byte & 0x80 != 0 { cursor.saturating_sub(1) } else { cursor };
        spans.push(ModelSpan { start: Tick::new(start), end: End::Finite(Tick::new(end)), kind });
        cursor = end;
        if byte & 0x40 != 0 { break; }
    }
    let stationary = StationaryPartition { bounds, spans: spans.clone() };
    let departures = DeparturePartition { bounds, spans };
    let _ = validate_stationary_partition(&stationary);
    let _ = validate_departure_partition(&departures);
    let _ = certified_windows(&stationary.spans);
});
