use rbitcoin_query::confirm_run::phases::*;

#[test]
fn mtp_window_keeps_the_last_eleven_times() {
    let mut window: Vec<u32> = (1..=11).collect();
    trim_mtp_window(&mut window);
    assert_eq!(window, (1..=11).collect::<Vec<_>>());
    window.push(12);
    trim_mtp_window(&mut window);
    assert_eq!(window, (2..=12).collect::<Vec<_>>());
    window.push(13);
    window.push(14);
    trim_mtp_window(&mut window);
    assert_eq!(window, (4..=14).collect::<Vec<_>>());
}
