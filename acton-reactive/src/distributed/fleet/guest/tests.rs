use super::*;
use crate::prelude::{acton_message, Request};
#[acton_message(wire)]
struct Add(u32);
impl Request for Add {
    type Response = u32;
}
impl RemoteRequest for Add {
    const MESSAGE_TYPE: &'static str = "counter.add.v1";
}
#[acton_message(wire)]
struct Reset;
impl RemoteMessage for Reset {
    const MESSAGE_TYPE: &'static str = "counter.reset.v1";
}

fn binary(source: &str) -> Vec<u8> {
    wat::parse_str(source).unwrap()
}

fn program(body: &str) -> String {
    format!(
        r#"(module (memory (export "memory") 1)
    (func (export "acton_buffer_v1") (result i32) i32.const 0)
    (func (export "acton_handle_v1") (param i32 i32 i32 i32) (result i64)
        {body}))"#
    )
}

#[test]
fn typed_turns_can_only_observe_the_provided_checkpoint() {
    let code = binary(include_str!(
        "../../../../examples/mobile_counter/counter.wat"
    ));
    let module = WasmModule::compile(&code).unwrap();
    assert_eq!(module.digest(), digest(&code));
    let (reply, first) = module.ask(&Add(37), &[]).unwrap();
    assert_eq!(reply, 37);
    assert_eq!(module.ask(&Add(5), &first).unwrap().0, 42);
    assert_eq!(module.ask(&Add(5), &first).unwrap().0, 42);
    assert_eq!(
        module.ask(&Add(u32::MAX), &first),
        Err(DeliveryError::GuestTrap)
    );
    let reset = module.send(&Reset, &first).unwrap();
    assert_eq!(module.ask(&Add(0), &reset).unwrap().0, 0);
    assert_eq!(module.ask(&Add(u32::MAX), &[]).unwrap().0, u32::MAX);
    assert_eq!(
        module.ask(&Add(1), &vec![0; MAX_CHECKPOINT + 1]),
        Err(DeliveryError::TooLarge)
    );
}

#[test]
fn validation_rejects_host_access_start_functions_and_excessive_resources() {
    let source = program("i64.const 1");
    for item in [
        r#"(import "wasi_snapshot_preview1" "fd_write" (func))"#,
        "(func $boot) (start $boot)",
        "(table 2000 funcref)",
        "(memory 1)",
    ] {
        let data = binary(&source.replacen("(module", &format!("(module {item}"), 1));
        assert!(WasmModule::compile(&data).is_err(), "{item}");
    }
    for text in [
        source.replace("acton_buffer_v1", "unknown"),
        source.replace("acton_handle_v1", "unknown"),
        source.replace("i32.const 0", "i32.const -1"),
        source.replace("i32.const 0", "i32.const 1"),
        source.replace(r#""memory") 1"#, r#""memory") 33"#),
    ] {
        assert!(WasmModule::compile(&binary(&text)).is_err());
    }
    assert!(WasmModule::compile(b"bad wasm").is_err());
    assert!(matches!(
        WasmModule::compile(&vec![0; WasmModule::MAX_BYTES + 1]),
        Err(DeliveryError::TooLarge)
    ));
}

#[test]
fn traps_bad_lengths_and_invalid_replies_discard_the_turn() {
    for (body, reason) in [
        ("(loop br 0) unreachable", DeliveryError::GuestTrap),
        (
            "i32.const 33 memory.grow drop i64.const 1",
            DeliveryError::GuestTrap,
        ),
        ("unreachable", DeliveryError::GuestTrap),
        ("i64.const -1", DeliveryError::TooLarge),
        ("i64.const 0x0000100100000001", DeliveryError::TooLarge),
        ("i64.const 0", DeliveryError::UnexpectedReply),
        (
            "i32.const 0 i32.const 0x6c6c756e i32.store i64.const 4",
            DeliveryError::UnexpectedReply,
        ),
    ] {
        let module = WasmModule::compile(&binary(&program(body))).unwrap();
        assert_eq!(module.ask(&Add(1), &[]), Err(reason), "{body}");
    }
}
