//! The original Tokio instance owns drivers. Acton continues to own tasks.

use std::{net::Ipv4Addr, thread, time::Duration};

use acton_executor::runtime::{self, time::timeout, Builder};
use acton_tokio::TokioContext;
use tokio::{
    net::{TcpListener, TcpStream},
    runtime::{Builder as TokioBuilder, Handle},
};

const LIMIT: Duration = Duration::from_secs(5);

#[test]
fn acton_root_and_worker_use_the_same_tokio_driver_and_keep_their_scheduler() {
    let io = TokioBuilder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let expected = io.handle().id();
    let root_thread = thread::current().id();
    let acton = Builder::new_multi_thread()
        .worker_threads(1)
        .thread_context(TokioContext::new(io.handle().clone()))
        .build()
        .unwrap();

    acton.block_on(async {
        assert_eq!(Handle::current().id(), expected);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let worker = runtime::spawn(async move {
            assert_ne!(thread::current().id(), root_thread);
            assert!(runtime::Handle::try_current().is_some());
            assert_eq!(Handle::current().id(), expected);
            tokio::time::sleep(Duration::from_millis(1)).await;
            let socket = TcpStream::connect(address).await.unwrap();
            socket.local_addr().unwrap()
        });
        let local = timeout(LIMIT, worker).await.unwrap().unwrap();
        let (_, peer) = timeout(LIMIT, listener.accept()).await.unwrap().unwrap();
        assert_eq!(local, peer);
    });
    assert!(Handle::try_current().is_err());
    drop(acton);
    // The host remains usable after Acton drops its workers and context.
    assert_eq!(io.block_on(async { Handle::current().id() }), expected);
}

#[test]
fn current_thread_runtime_restores_an_outer_context_after_each_call() {
    let outer = TokioBuilder::new_current_thread().build().unwrap();
    let io = TokioBuilder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .unwrap();
    let _guard = outer.enter();
    let acton = Builder::new_current_thread()
        .thread_context(TokioContext::new(io.handle().clone()))
        .build()
        .unwrap();
    for _ in 0..2 {
        acton.block_on(async {
            assert_eq!(Handle::current().id(), io.handle().id());
            let task = runtime::spawn(async {
                tokio::time::sleep(Duration::from_millis(1)).await;
                Handle::current().id()
            });
            let actual = timeout(LIMIT, task).await.unwrap().unwrap();
            assert_eq!(actual, io.handle().id());
        });
        assert_eq!(Handle::current().id(), outer.handle().id());
    }
}
