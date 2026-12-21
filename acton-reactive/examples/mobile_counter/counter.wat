;; The placement exposes one request, Add(u32), and one message, Reset.
;; Persistent state is a four-byte little-endian unsigned counter.
(module
  (memory (export "memory") 1 1)
  (func (export "acton_buffer_v1") (result i32) i32.const 0)
  (func (export "acton_handle_v1")
    (param $ask i32) (param $name i32) (param $json i32) (param $state i32)
    (result i64)
    (local $end i32) (local $value i32) (local $prior i32)
    (local $digit i32) (local $divisor i32) (local $written i32)

    ;; A send resets the counter and replies with JSON null.
    (if (i32.eqz (local.get $ask)) (then
      (i32.store (i32.const 0) (i32.const 0x6c6c756e))
      (i32.store (i32.const 4) (i32.const 0))
      (return (i64.const 0x0000000400000004))))

    ;; The typed request has already been checked by the host.
    (local.set $end (i32.add (local.get $name) (local.get $json)))
    (if (local.get $state) (then
      (if (i32.ne (local.get $state) (i32.const 4)) (then unreachable))
      (local.set $prior (i32.load (local.get $end)))))
    (loop $parse
      (local.set $digit (i32.sub (i32.load8_u (local.get $name)) (i32.const 48)))
      (if (i32.gt_u (local.get $digit) (i32.const 9)) (then unreachable))
      (local.set $value (i32.add (i32.mul (local.get $value) (i32.const 10)) (local.get $digit)))
      (local.set $name (i32.add (local.get $name) (i32.const 1)))
      (br_if $parse (i32.lt_u (local.get $name) (local.get $end))))
    (local.set $value (i32.add (local.get $value) (local.get $prior)))
    (if (i32.lt_u (local.get $value) (local.get $prior)) (then unreachable))

    ;; Emit the decimal reply without leading zeroes, then the next checkpoint.
    (local.set $divisor (i32.const 1000000000))
    (loop $print
      (local.set $digit (i32.rem_u (i32.div_u (local.get $value) (local.get $divisor)) (i32.const 10)))
      (if (i32.or (i32.or (local.get $digit) (local.get $written)) (i32.eq (local.get $divisor) (i32.const 1)))
        (then
          (i32.store8 (local.get $written) (i32.add (local.get $digit) (i32.const 48)))
          (local.set $written (i32.add (local.get $written) (i32.const 1)))))
      (local.set $divisor (i32.div_u (local.get $divisor) (i32.const 10)))
      (br_if $print (local.get $divisor)))
    (i32.store (local.get $written) (local.get $value))
    (i64.or (i64.const 0x0000000400000000) (i64.extend_i32_u (local.get $written)))))
