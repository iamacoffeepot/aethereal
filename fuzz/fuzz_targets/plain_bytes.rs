#![no_main]

use aethereal_data::{Budget, SchemaNodes, from_bytes, to_bytes};
use aethereal_link::{Down, Up};
use aethereal_render::dispatch::CreateDispatch;
use aethereal_render::font::Metrics;
use aethereal_tools::ToolSheet;
use libfuzzer_sys::fuzz_target;

const BUDGET_BYTES: usize = 64 * 1024;

fuzz_target!(|data: &[u8]| {
    if data.len() > BUDGET_BYTES {
        return;
    }

    if let Ok(nodes) = from_bytes::<SchemaNodes>(data, &mut Budget::new(BUDGET_BYTES)) {
        assert!(nodes.same_layout(&nodes));
        let _ = to_bytes(&nodes);
    }

    let _ = from_bytes::<ToolSheet>(data, &mut Budget::new(BUDGET_BYTES));
    let _ = from_bytes::<CreateDispatch>(data, &mut Budget::new(BUDGET_BYTES));
    let _ = from_bytes::<Up>(data, &mut Budget::new(BUDGET_BYTES));
    let _ = from_bytes::<Down>(data, &mut Budget::new(BUDGET_BYTES));

    if let Ok(metrics) = Metrics::decode(data) {
        let _ = metrics.shape("AV To\n0");
    }
});
