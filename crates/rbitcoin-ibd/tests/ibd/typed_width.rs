use rbitcoin_ibd::ibd::header_walk::*;

fn empty_adopt(base_height: u32) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(ADOPT_MAGIC);
    buf.extend_from_slice(&1u32.to_le_bytes());
    buf.extend_from_slice(&[0x11; 32]);
    buf.extend_from_slice(&42u32.to_le_bytes());
    buf.extend_from_slice(&[0u8; 32]);
    write_header(&mut buf, None);
    write_times(&mut buf, &[]);
    buf.extend_from_slice(&[0u8; 32]);
    buf.extend_from_slice(&[0u8; 32]);
    buf.extend_from_slice(&base_height.to_le_bytes());
    buf.extend_from_slice(&[0u8; 32]);
    write_header(&mut buf, None);
    buf
}

#[test]
fn adopt_and_times_roundtrip_and_reject_short() {
    let bytes = empty_adopt(7);
    let walk = parse_adopt(&bytes).expect("adopt");
    assert_eq!(walk.base_height, 7);
    assert_eq!(walk.checkpoints[0].height, 42);
    assert!(parse_adopt(ADOPT_MAGIC).is_none());
    assert!(parse_adopt(&bytes[..20]).is_none());

    let mut times = Vec::new();
    write_times(&mut times, &[11, 22]);
    assert_eq!(read_times(&times), Some(vec![11, 22]));
    assert!(read_times(&[1]).is_none());
    // One byte under the median-time window. Adopt resume reads this.
    assert!(read_times(&times[..44]).is_none());
}
