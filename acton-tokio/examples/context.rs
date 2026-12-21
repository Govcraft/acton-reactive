//! Tokio drives local socket readiness while Acton polls both futures.
#![forbid(unsafe_code)]

use std::{error::Error, net::Ipv4Addr, time::Duration};

use acton_executor::runtime::{self, Builder};
use acton_tokio::TokioContext;
use tokio::net::UdpSocket;

fn main() -> Result<(), Box<dyn Error>> {
    let io = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_io()
        .build()?;
    let acton = Builder::new_multi_thread()
        .worker_threads(1)
        .thread_context(TokioContext::new(io.handle().clone()))
        .build()?;

    acton.block_on(async {
        let server = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = server.local_addr()?;
        let client = runtime::spawn(async move {
            let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
            socket.send_to(b"Acton", address).await
        });
        let mut buffer = [0; 32];
        let (received, _) =
            runtime::time::timeout(Duration::from_secs(5), server.recv_from(&mut buffer)).await??;
        assert_eq!(client.await??, received);
        assert_eq!(&buffer[..received], b"Acton");
        println!("Acton received {received} bytes through Tokio I/O");
        Ok(())
    })
}
