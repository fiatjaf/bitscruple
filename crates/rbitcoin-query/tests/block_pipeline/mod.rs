mod run_create_height_tests;

use rbitcoin_primitives::Fk;
use rbitcoin_query::block_pipeline::contiguous_create_spans;

/// Overlapping create spans are not a run. `>` inverted would keep them.
#[test]
fn contiguous_create_spans_rejects_overlap() {
    let a = [Fk(1), Fk(2)];
    let b = [Fk(2), Fk(3)];
    assert!(contiguous_create_spans(&[(1u32, a.as_slice()), (2, b.as_slice())]).is_none());
    let c = [Fk(3), Fk(4)];
    assert!(contiguous_create_spans(&[(1u32, a.as_slice()), (2, c.as_slice())]).is_some());
}
