use core::{cell::Cell, future::poll_fn, task::Poll};
use esp_hal::time::Instant;
use esp_radio::wifi::{Interface, WifiController, WifiRxToken, WifiTxToken};
use smoltcp::{
    phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken},
    time::Instant as NetTime,
};

pub fn now() -> u64 {
    Instant::now().duration_since_epoch().as_millis()
}

#[derive(Default)]
pub struct Radio {
    pub signal: Cell<Option<i8>>,
    pub pause: Cell<bool>,
}

async fn wait_until(mut condition: impl FnMut() -> bool) {
    poll_fn(|cx| {
        if condition() {
            return Poll::Ready(());
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    })
    .await;
}

impl Radio {
    pub async fn manage(&self, mut wifi: WifiController<'_>) {
        loop {
            if wifi.connect_async().await.is_err() {
                let backoff = now() + 1000;
                wait_until(|| now() >= backoff).await;
                continue;
            }
            while wifi.is_connected() && !self.pause.get() {
                self.signal
                    .set(wifi.rssi().ok().and_then(|x| i8::try_from(x).ok()));
                let poll = now() + 200;
                wait_until(|| self.pause.get() || now() >= poll).await;
            }
            self.signal.set(None);
            if self.pause.replace(false) {
                if wifi.is_connected() {
                    let _ = wifi.disconnect_async().await;
                }
                let resume = now() + 3000;
                wait_until(|| now() >= resume).await;
            }
        }
    }
}

// Hand Wi-Fi buffers directly to smoltcp without another network executor.
pub struct Ethernet(pub Interface);
pub struct Rx(WifiRxToken);
pub struct Tx(WifiTxToken);

impl Device for Ethernet {
    type RxToken<'a> = Rx;
    type TxToken<'a> = Tx;
    fn receive(&mut self, _: NetTime) -> Option<(Rx, Tx)> {
        self.0.receive().map(|(rx, tx)| (Rx(rx), Tx(tx)))
    }
    fn transmit(&mut self, _: NetTime) -> Option<Tx> {
        self.0.transmit().map(Tx)
    }
    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = 1514;
        caps.max_burst_size = Some(1);
        caps
    }
}

impl RxToken for Rx {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        self.0.consume_token(|packet| f(packet))
    }
}
impl TxToken for Tx {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        self.0.consume_token(len, f)
    }
}
