use liucast_blood::{roundtrip, roundtrip_with_capacity, take_callback_snapshot, ProbeError};

fn expected_callback_calls() -> usize {
    if cfg!(target_os = "windows") {
        0
    } else {
        1
    }
}

#[test]
fn rust_to_blood_and_blood_to_rust() {
    let payload = b"LiuCast\0Blood<->Rust\0\x01\x02\xff";
    let _ = take_callback_snapshot();

    let response = roundtrip(payload).expect("round trip should succeed");

    let expected: Vec<u8> = payload.iter().rev().copied().collect();
    assert_eq!(response, expected);

    let callback = take_callback_snapshot();
    assert_eq!(callback.calls, expected_callback_calls());
    #[cfg(not(target_os = "windows"))]
    assert_eq!(callback.bytes, payload);
}

#[test]
fn empty_payload_crosses_in_both_directions() {
    let _ = take_callback_snapshot();

    let response = roundtrip(&[]).expect("empty round trip should succeed");

    assert!(response.is_empty());
    let callback = take_callback_snapshot();
    assert_eq!(callback.calls, expected_callback_calls());
    assert!(callback.bytes.is_empty());
}

#[test]
fn short_output_buffer_is_reported_without_calling_rust() {
    let _ = take_callback_snapshot();

    let result = roundtrip_with_capacity(b"abc", 2);

    assert_eq!(result, Err(ProbeError::OutputTooSmall));
    assert_eq!(take_callback_snapshot().calls, 0);
}

#[test]
fn repeated_calls_do_not_corrupt_data() {
    for i in 0..1_000_u32 {
        let payload = format!("frame-{i:04}-{}", "x".repeat((i as usize) % 31));
        let response = roundtrip(payload.as_bytes()).expect("round trip should succeed");
        let expected: Vec<u8> = payload.bytes().rev().collect();
        assert_eq!(response, expected, "iteration {i}");
    }
}

#[test]
fn large_binary_payload_crosses_intact() {
    let payload: Vec<u8> = (0..65_536).map(|index| (index % 251) as u8).collect();
    let _ = take_callback_snapshot();

    let response = roundtrip(&payload).expect("large round trip should succeed");

    let expected: Vec<u8> = payload.iter().rev().copied().collect();
    assert_eq!(response, expected);
    assert_eq!(take_callback_snapshot().bytes, payload);
}

#[test]
fn worker_thread_can_call_blood_and_receive_callbacks() {
    let handle = std::thread::spawn(|| {
        let payload = b"worker-thread";
        let _ = take_callback_snapshot();
        let response = roundtrip(payload).expect("worker round trip should succeed");
        assert_eq!(response, b"daerht-rekrow");
        let callback = take_callback_snapshot();
        assert_eq!(callback.calls, expected_callback_calls());
        #[cfg(not(target_os = "windows"))]
        assert_eq!(callback.bytes, payload);
    });

    handle.join().expect("worker thread should not panic");
}
