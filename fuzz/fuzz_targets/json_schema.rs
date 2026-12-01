#![no_main]

use aethereal_data::{Budget, Plain, Schema, SchemaNodes, from_json, read_json};
use aethereal_link::{Down, Up};
use aethereal_render::draw_list::DrawList;
use aethereal_tools::ToolSheet;
use libfuzzer_sys::fuzz_target;
use std::sync::OnceLock;

const BUDGET_BYTES: usize = 64 * 1024;

#[derive(Plain)]
#[allow(dead_code)]
enum SampleChoice {
    Empty,
    Count(u32),
    Pair { label: String, ratio: f64, flags: Vec<bool> },
}

#[derive(Plain)]
#[allow(dead_code)]
struct SampleRecord {
    id: u64,
    signed: i32,
    note: Option<String>,
    raw: Vec<u8>,
    choice: SampleChoice,
}

fn schemas() -> &'static [SchemaNodes] {
    static SCHEMAS: OnceLock<Vec<SchemaNodes>> = OnceLock::new();
    SCHEMAS.get_or_init(|| {
        vec![
            SchemaNodes::of(&SampleRecord::SHAPE),
            SchemaNodes::of(&ToolSheet::SHAPE),
            SchemaNodes::of(&Up::SHAPE),
            SchemaNodes::of(&Down::SHAPE),
            SchemaNodes::of(&DrawList::SHAPE),
        ]
    })
}

fuzz_target!(|data: &[u8]| {
    if data.len() > BUDGET_BYTES {
        return;
    }

    if let Ok(text) = str::from_utf8(data) {
        let _ = read_json(text, &mut Budget::new(BUDGET_BYTES));
        for schema in schemas() {
            let _ = from_json(schema, text, &mut Budget::new(BUDGET_BYTES));
        }
    }

    if let Some((&selector, rest)) = data.split_first()
        && let Ok(text) = str::from_utf8(rest)
    {
        let all = schemas();
        let schema = &all[usize::from(selector) % all.len()];
        let _ = from_json(schema, text, &mut Budget::new(BUDGET_BYTES));
    }
});
