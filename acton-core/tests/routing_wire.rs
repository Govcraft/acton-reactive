use acton_core::{
    link::MAX_PAYLOAD_LEN,
    routing::{
        wire::{read_selector, selector, Fragment, Part, CHUNK, MAX_SELECTOR, MAX_URI},
        Error, Payload,
    },
};

const URI: &str = "agent://lab.example/controls/fan_01h455vb4pex5vsknk084sn02q";

#[test]
fn a_selector_names_the_actor_and_the_exact_operation() {
    let mut bytes = [0; MAX_SELECTOR];
    let name = "fan.set.v1";
    let n = selector(URI, name, &mut bytes).unwrap();
    assert_eq!(read_selector(&bytes[..n]), Ok((URI, name)));
    assert_eq!(
        selector(URI, name, &mut bytes[..n - 1]),
        Err(Error::TooLarge)
    );
    assert_eq!(selector(URI, " ", &mut bytes), Err(Error::Invalid));
    assert_eq!(
        selector(URI, &"a".repeat(129), &mut bytes),
        Err(Error::TooLarge)
    );
    assert_eq!(
        selector(&"x".repeat(MAX_URI + 1), name, &mut bytes),
        Err(Error::TooLarge)
    );
    for bad in [
        format!("{URI}?debug"),
        format!("{URI}#read"),
        "file:///tmp".to_owned(),
    ] {
        assert_eq!(selector(&bad, name, &mut bytes), Err(Error::Invalid));
    }
    assert_eq!(read_selector(&[10, 1, 2]), Err(Error::Invalid));
    assert_eq!(read_selector(&[1, 0xff, 2]), Err(Error::Invalid));
}

#[test]
fn fragments_reconstruct_every_boundary_including_a_full_u16() {
    for n in [
        0,
        1,
        CHUNK - 1,
        CHUNK,
        CHUNK + 1,
        CHUNK * 2,
        usize::from(u16::MAX),
    ] {
        let message: Vec<_> = (0u8..=u8::MAX).cycle().take(n).collect();
        let mut offset = 0;
        let mut body = Vec::new();
        loop {
            let f = Fragment::at(&message, offset).unwrap();
            let mut buf = [0; MAX_PAYLOAD_LEN];
            for p in [
                Part::Resolve(f),
                Part::Invoke(f),
                Part::Deliver(f),
                Part::Output(f),
            ] {
                let bytes = p.encode(&mut buf);
                assert!(bytes.len() <= MAX_PAYLOAD_LEN);
                assert_eq!(Part::decode(bytes), Ok(p));
                assert_eq!(Part::decode(&bytes[..bytes.len() - 1]), Err(Error::Invalid));
            }
            body.extend_from_slice(f.bytes());
            offset = f.end();
            if f.is_last() {
                break;
            }
        }
        assert_eq!(body, message);
    }
    assert_eq!(Fragment::at(&vec![1; 65536], 0), Err(Error::TooLarge));
}

#[test]
fn invalid_offsets_padding_and_unknown_codes_are_rejected() {
    for b in [
        &[0xa2, 1, 0, 2, 0, 9][..],
        &[0xa1, 0, 0, 0, 0, 1],
        &[0xa3, 0, 0, 60, 0, 1],
        &[0xff],
        &[0xb3, 0],
        &[0xb3, 13],
        &[0xb4, 5],
        &[0xb2, 59, 0, 59, 0],
    ] {
        assert_eq!(Part::decode(b), Err(Error::Invalid));
    }
    let mut buf = [0; MAX_PAYLOAD_LEN];
    for part in [Part::Fetch(59), Part::Continue(118), Part::Expired] {
        assert_eq!(Part::decode(part.encode(&mut buf)), Ok(part));
    }
    for code in 1..=12 {
        let bytes = [0xb3, code];
        let decoded = Part::decode(&bytes).unwrap();
        assert_eq!(decoded.encode(&mut buf), &bytes);
        assert_ne!(decoded, Part::Expired);
    }
}

#[test]
fn scalar_codecs_are_strict_and_endian_independent() {
    let mut out = [0; 4];
    assert_eq!(0x1234_u16.encode(&mut out), Ok(2));
    assert_eq!(out, [0x34, 0x12, 0, 0]);
    assert_eq!(u16::decode(&out), Err(Error::Invalid));
    assert_eq!(u16::decode(&out[..2]), Ok(0x1234));
    assert_eq!(bool::decode(&[2]), Err(Error::Invalid));
    assert_eq!(bool::decode(&[1]), Ok(true));
    assert_eq!(u64::MAX.encode(&mut out), Err(Error::TooLarge));
    assert_eq!(<()>::decode(&[0]), Err(Error::Invalid));
}
