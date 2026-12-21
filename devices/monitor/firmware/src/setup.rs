use acton_monitor::Transport;
use embedded_io::{Read, Write};
use esp_hal::{Blocking, uart::Uart};
use esp_radio::wifi::{AuthenticationMethodConfig, Config, ControllerConfig, sta::StationConfig};
use smoltcp::wire::{IpEndpoint, Ipv4Address};
use zeroize::Zeroizing;

pub type Serial = Uart<'static, Blocking>;

pub fn note(uart: &mut Serial, text: &'static [u8]) {
    let _ = uart.write_all(text);
}

pub struct Setup {
    pub wifi: ControllerConfig,
    pub host: IpEndpoint,
    pub channel: Transport,
}

pub fn provision(uart: &mut Serial) -> Option<Setup> {
    note(uart, b"ACTON READY 1\n");
    let mut hello = [0; 8];
    uart.read_exact(&mut hello).ok()?;
    if &hello != b"ACTON11\n" {
        return None;
    }
    note(uart, b"ACTON CONFIG 1\n");
    let mut header = [0; 8];
    uart.read_exact(&mut header).ok()?;
    let [name, pass, a, b, c, d, hi, lo] = header;
    let port = u16::from_be_bytes([hi, lo]);
    if !(1..=32).contains(&name) || !(8..=63).contains(&pass) || port == 0 {
        return None;
    }
    let mut key = Zeroizing::new([0; 32]);
    let mut name_buf = Zeroizing::new([0; 32]);
    let mut pass_buf = Zeroizing::new([0; 63]);
    let ssid = &mut name_buf[..usize::from(name)];
    let password = &mut pass_buf[..usize::from(pass)];
    uart.read_exact(&mut key[..]).ok()?;
    uart.read_exact(ssid).ok()?;
    uart.read_exact(password).ok()?;
    let station = StationConfig::default()
        .with_ssid((&*ssid).try_into().ok()?)
        .with_authentication(AuthenticationMethodConfig::Wpa2Personal(
            (&*password).try_into().ok()?,
        ));
    Some(Setup {
        wifi: ControllerConfig::default().with_initial_config(Config::Station(station)),
        host: IpEndpoint::new(Ipv4Address::new(a, b, c, d).into(), port),
        channel: Transport::device(&key),
    })
}
