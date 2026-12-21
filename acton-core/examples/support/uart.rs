//! `ATmega328P` at 16 MHz. Only USART0 TX is used, at 9600 baud, 8N1.

use avr_device::atmega328p::{Peripherals, USART0};
use panic_halt as _;

pub fn open() -> USART0 {
    let uart = Peripherals::take().expect("first peripheral access").USART0;
    // Normal speed. 16 MHz / (16 * (103 + 1)) gives 9615 baud.
    uart.ucsr0a().write(|w| w.u2x0().clear_bit());
    uart.ubrr0().write(|w| w.set(103));
    uart.ucsr0c().write(|w| w.ucsz0().chr8());
    uart.ucsr0b().write(|w| w.txen0().set_bit());
    uart
}

pub fn write(uart: &USART0, bytes: &[u8]) {
    for &byte in bytes {
        while uart.ucsr0a().read().udre0().bit_is_clear() {
            core::hint::spin_loop();
        }
        uart.udr0().write(|w| w.set(byte));
    }
}
