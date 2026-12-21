#![no_std]
#![no_main]
#![forbid(unsafe_code)]

mod radio;
mod setup;

use acton_core::{executor::Scheduler, link::datagram::MAX_PACKET_LEN};
use acton_monitor::{Backlog, Execution, RadioCalls, Response, Tick, Transport, drive_routed};
use esp_hal::{
    clock::CpuClock,
    main,
    rng::Rng,
    time::Duration,
    timer::timg::TimerGroup,
    uart::{Config, Uart},
};
use esp_radio::wifi::{Interface as Station, WifiController};
use esp_rtos::CurrentThreadHandle;
use radio::{Ethernet, Radio, now};
use setup::{Serial, note, provision};
use smoltcp::{
    iface::{Config as NetConfig, Interface, SocketSet, SocketStorage},
    socket::{dhcpv4, udp},
    time::Instant,
    wire::{EthernetAddress, IpCidr, IpEndpoint},
};

esp_bootloader_esp_idf::esp_app_desc!();

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

#[main]
fn main() -> ! {
    let p = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    esp_alloc::heap_allocator!(size: 96*1024);
    let uart = Uart::new(p.UART0, Config::default()).unwrap();
    #[cfg(feature = "esp32")]
    let mut uart = uart.with_rx(p.GPIO3).with_tx(p.GPIO1);
    #[cfg(feature = "esp32c6")]
    let mut uart = uart.with_rx(p.GPIO17).with_tx(p.GPIO16);
    let Some(setup) = provision(&mut uart) else {
        note(&mut uart, b"ACTON BAD CONFIG\n");
        panic!();
    };
    note(&mut uart, b"ACTON START\n");
    esp_rtos::start(TimerGroup::new(p.TIMG0).timer0);
    let Ok(wifi) = WifiController::new(p.WIFI, setup.wifi) else {
        note(&mut uart, b"ACTON RADIO ERROR\n");
        panic!();
    };
    let mut net = Network {
        channel: setup.channel,
        host: setup.host,
        retry: 0,
        session: None,
    };
    let radio = Radio::default();
    // Only drive an LED when the board's wiring is known.
    #[cfg(feature = "led-gpio2")]
    let indicate = {
        use esp_hal::gpio::{Level, Output, OutputConfig};
        let mut led = Output::new(p.GPIO2, Level::Low, OutputConfig::default());
        move |hot: bool| led.set_level(Level::from(hot))
    };
    #[cfg(not(feature = "led-gpio2"))]
    let indicate = |_: bool| {};
    run(&mut uart, wifi, &mut net, &radio, indicate);
    panic!()
}

struct Network {
    channel: Transport,
    host: IpEndpoint,
    retry: u64,
    session: Option<u32>,
}

impl Network {
    fn exchange(
        &mut self,
        socket: &mut udp::Socket<'_>,
        radio: &Radio,
        calls: &RadioCalls,
        backlog: &mut Backlog,
        time: u64,
        uart: &mut Serial,
    ) {
        let mut packet = [0; MAX_PACKET_LEN];
        if let Ok((size, source)) = socket.recv_slice(&mut packet)
            && source.endpoint == self.host
            && let Ok(response) = self.channel.accept_packet(&mut packet[..size], backlog)
        {
            match response {
                Response::Rpc(reply) => {
                    let _ = calls.reply(reply);
                }
                Response::Recorded(ack) => {
                    self.retry = 0;
                    if ack.disconnect {
                        note(uart, b"ACTON PAUSE\n");
                        radio.pause.set(true);
                        calls.advance(time, None);
                        return;
                    }
                }
            }
        }
        if socket.can_send()
            && let Ok(Some(data)) = calls.next_packet(&mut self.channel, &mut packet)
        {
            let _ = socket.send_slice(data, self.host);
        }
        if time >= self.retry
            && socket.can_send()
            && let Some(head) = backlog.front()
        {
            let data = self.channel.send(head, &mut packet).unwrap();
            if socket.send_slice(data, self.host).is_ok() {
                self.retry = time + 400;
            }
        }
    }

    fn address(&mut self, iface: &mut Interface, dhcp: &mut dhcpv4::Socket<'_>, uart: &mut Serial) {
        match dhcp.poll() {
            Some(dhcpv4::Event::Configured(config)) => {
                iface.update_ip_addrs(|addrs| {
                    addrs.clear();
                    addrs.push(IpCidr::Ipv4(config.address)).unwrap();
                });
                iface.routes_mut().remove_default_ipv4_route();
                if let Some(router) = config.router {
                    iface.routes_mut().add_default_ipv4_route(router).unwrap();
                }
                if self.session.is_none() {
                    self.session = Some(self.channel.connected().unwrap());
                    note(uart, b"ACTON DHCP\n");
                }
            }
            Some(dhcpv4::Event::Deconfigured) => {
                self.session = None;
                iface.update_ip_addrs(|addrs| addrs.clear());
                iface.routes_mut().remove_default_ipv4_route();
            }
            None => {}
        }
    }
}

fn run(
    uart: &mut Serial,
    wifi: WifiController<'_>,
    net: &mut Network,
    radio: &Radio,
    mut indicate: impl FnMut(bool),
) {
    static SCHEDULER: Scheduler<4> = Scheduler::new();
    let mut ethernet = Ethernet(Station::station());
    let mut config = NetConfig::new(EthernetAddress(ethernet.0.mac_address()).into());
    let rng = Rng::new();
    config.random_seed = u64::from(rng.random()) << 32 | u64::from(rng.random());
    let mut iface = Interface::new(config, &mut ethernet, Instant::from_millis(0));
    let mut space = [SocketStorage::EMPTY; 2];
    let mut sockets = SocketSet::new(&mut space[..]);
    let dhcp = sockets.add(dhcpv4::Socket::new());
    let mut incoming = [udp::PacketMetadata::EMPTY; 4];
    let mut outgoing = [udp::PacketMetadata::EMPTY; 2];
    let mut rx = [0; 4 * MAX_PACKET_LEN];
    let mut tx = [0; 2 * MAX_PACKET_LEN];
    let mut socket = udp::Socket::new(
        udp::PacketBuffer::new(&mut incoming[..], &mut rx[..]),
        udp::PacketBuffer::new(&mut outgoing[..], &mut tx[..]),
    );
    socket.bind(49011).unwrap();
    let udp = sockets.add(socket);
    let mut online = false;
    let mut next = now();
    let thread = CurrentThreadHandle::get();
    let terminal = core::cell::RefCell::new(uart);
    drive_routed(
        &SCHEDULER,
        radio.manage(wifi),
        |backlog, calls| {
            thread.delay(Duration::from_millis(4));
            let time = now();
            let mut serial = terminal.borrow_mut();
            let signal = radio.signal.get();
            if signal.is_some() {
                if !online {
                    note(&mut serial, b"ACTON ASSOCIATED\n");
                }
                online = true;
                iface.poll(
                    Instant::from_millis(time as i64),
                    &mut ethernet,
                    &mut sockets,
                );
                net.address(&mut iface, sockets.get_mut(dhcp), &mut serial);
            } else if online {
                note(&mut serial, b"ACTON OFFLINE\n");
                online = false;
                net.session = None;
                sockets.get_mut::<dhcpv4::Socket>(dhcp).reset();
                iface.update_ip_addrs(|addrs| addrs.clear());
                iface.routes_mut().remove_default_ipv4_route();
            }
            calls.advance(time, net.session);
            if net.session.is_some() {
                net.exchange(
                    sockets.get_mut(udp),
                    radio,
                    calls,
                    backlog,
                    time,
                    &mut serial,
                );
            }
            if time < next {
                return Tick::Idle;
            }
            next = time + 500;
            Tick::Sample(signal)
        },
        |reading, execution| {
            indicate(reading.alarm);
            let mut serial = terminal.borrow_mut();
            note(
                &mut serial,
                match execution {
                    Execution::Board => b"ACTON BOARD\n",
                    Execution::Gateway => b"ACTON GATEWAY\n",
                },
            );
            note(
                &mut serial,
                if reading.alarm {
                    b"ACTON HOT\n"
                } else {
                    b"ACTON COOL\n"
                },
            );
        },
    );
}
