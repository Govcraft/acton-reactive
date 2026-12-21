//! Wire compatibility, strictly bounded decoding and device route lifetimes.

use acton_core::link::{
    frame_len, Error, Frame, Kind, Route, HEADER_LEN, MAX_FRAME_LEN, MAX_PAYLOAD_LEN, VERSION,
};

const REQUEST: [u8; 16] = [
    1, 2, 2, 7, 0x04, 0x03, 0x02, 0x01, 0x06, 0x05, 0x0a, 0x09, 0x08, 0x07, 21, 34,
];

#[test]
fn version_one_decodes_without_copying_and_encodes_to_a_fixed_vector() {
    let route = Route::new(0x0102_0304, 7, 0x0506).unwrap();
    let request = Frame::request(route, 0x0708_090a, &[21, 34]).unwrap();
    let mut buffer = [0xff; MAX_FRAME_LEN];
    let size = request.encode(&mut buffer).unwrap();
    assert_eq!(buffer[..size], REQUEST);
    assert_eq!(buffer[size], 0xff);
    assert_eq!(frame_len(&buffer[..3]), Ok(size));

    let bytes = REQUEST;
    let decoded = Frame::decode(&bytes).unwrap();
    assert_eq!(decoded, request);
    assert_eq!(decoded.kind(), Kind::Request);
    assert_eq!(decoded.route(), route);
    assert_eq!(decoded.correlation(), 0x0708_090a);
    assert!(std::ptr::eq(decoded.payload(), &bytes[HEADER_LEN..]));
}

#[test]
fn rejects_truncation_trailing_bytes_oversize_and_short_output() {
    for len in 0..REQUEST.len() {
        assert_eq!(Frame::decode(&REQUEST[..len]), Err(Error::Length));
    }
    let mut packet = REQUEST;
    packet[2] -= 1;
    assert_eq!(Frame::decode(&packet), Err(Error::Length));
    packet[2] = u8::MAX;
    assert_eq!(Frame::decode(&packet), Err(Error::TooLarge));

    let route = Route::new(1, 7, 1).unwrap();
    assert_eq!(
        Frame::tell(route, 1, &[0; MAX_PAYLOAD_LEN + 1]),
        Err(Error::TooLarge)
    );
    let largest = Frame::tell(route, 1, &[0x55; MAX_PAYLOAD_LEN]).unwrap();
    let mut output = [0x77; MAX_FRAME_LEN];
    assert_eq!(largest.encode(&mut output[1..]), Err(Error::Length));
    assert_eq!(output, [0x77; MAX_FRAME_LEN]);
    assert_eq!(largest.encode(&mut output), Ok(MAX_FRAME_LEN));
    assert_eq!(Frame::decode(&output), Ok(largest));
}

#[test]
fn rejects_unrecognized_headers_and_payloads_on_empty_responses() {
    let mut packet = REQUEST;
    packet[0] = VERSION + 1;
    assert_eq!(Frame::decode(&packet), Err(Error::Version));
    packet[0] = VERSION;
    for unknown in [0, 6, 255] {
        packet[1] = unknown;
        assert_eq!(Frame::decode(&packet), Err(Error::Kind));
    }
    for kind in [Kind::Accepted, Kind::Rejected] {
        packet[1] = kind as u8;
        assert_eq!(Frame::decode(&packet), Err(Error::Payload));
    }
    for field in [3..4, 4..8, 8..10, 10..14] {
        let mut invalid = REQUEST;
        invalid[field].fill(0);
        assert_eq!(Frame::decode(&invalid), Err(Error::InvalidId));
    }
}

#[test]
fn response_must_match_operation_route_and_correlation() {
    let request = Frame::decode(&REQUEST).unwrap();
    let reply = request.reply(&[42]).unwrap();
    let id = request.correlation();
    let route = request.route();
    assert!(reply.is_response_to(request));
    assert!(request.reject().unwrap().is_response_to(request));
    assert!(!request.is_response_to(request));
    assert!(!reply.is_response_to(Frame::tell(route, id, &[]).unwrap()));
    assert!(!reply.is_response_to(Frame::request(route, id + 1, &[]).unwrap()));
    for newer in [
        route.next_generation().unwrap(),
        route.next_session(7).unwrap(),
    ] {
        assert!(!reply.is_response_to(Frame::request(newer, id, &[]).unwrap()));
    }
    assert_eq!(reply.reply(&[]), Err(Error::Kind));
    assert_eq!(reply.reject(), Err(Error::Kind));
}

#[test]
fn counters_retire_before_repeating_a_route() {
    let route = Route::new(u32::MAX, u8::MAX, u16::MAX).unwrap();
    assert_eq!(route.next_generation(), Err(Error::Exhausted));
    assert_eq!(route.next_session(7), Err(Error::Exhausted));
    assert_eq!(Frame::request(route, 0, &[]), Err(Error::InvalidId));
    let next = Route::new(7, 3, u16::MAX).unwrap().next_session(9).unwrap();
    assert_eq!((next.session(), next.alias(), next.generation()), (8, 9, 1));
}
