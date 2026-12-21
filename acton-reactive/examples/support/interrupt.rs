//! Each server installs a single process-wide signal handler.

use acton_reactive::runtime::sync::SetOnce;
use std::sync::Arc;

pub async fn ctrl_c() -> Result<(), ctrlc::Error> {
    let interrupted = Arc::new(SetOnce::new());
    let signal = Arc::clone(&interrupted);
    ctrlc::set_handler(move || {
        let _ = signal.set(());
    })?;
    interrupted.wait().await;
    Ok(())
}
