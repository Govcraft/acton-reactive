//! Exercise the report command from a fresh process for each measurement.
//! Only the client credentials and the public server certificate go on disk.

use std::{env, fs, process::Command};

use acton_reactive::{
    distributed::{AgentUri, NodeConfig},
    prelude::{runtime, ActonApp},
};

use super::{peers, publish, roles, ADDRESS};

const DESTINATION: &str = "ACTON_TEST_REMOTE_COUNTER";
const TEST: &str = "tests::reporter_reaches_a_counter_in_another_process";

#[acton_test::prelude::acton_test]
async fn reporter_reaches_a_counter_in_another_process() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    if let Ok(address) = env::var(DESTINATION) {
        let args = [
            "report".into(),
            address,
            "localhost".into(),
            ".".into(),
            "21".into(),
        ];
        roles::run(&mut app, &args).await?;
        return app.shutdown_all().await;
    }

    let [server, sender] = peers::credentials();
    let caller = sender.identity().id();
    let host =
        app.start_node(NodeConfig::new(peers::loopback(), server.identity()).allow(caller))?;
    publish(&mut app, &host, caller, &AgentUri::parse(ADDRESS)?).await?;

    let mut directory = tempfile::Builder::new();
    directory.prefix("acton-reporter-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        directory.permissions(fs::Permissions::from_mode(0o700));
    }
    let dir = directory.tempdir()?;
    fs::write(dir.path().join("ca.der"), sender.ca)?;
    fs::write(dir.path().join("cert.der"), sender.leaf)?;
    fs::write(dir.path().join("key.der"), sender.key)?;
    fs::write(dir.path().join("peer.der"), server.leaf)?;

    // A new sender connects each time. The receiving actor retains the total.
    for expected in [21, 42] {
        let mut command = Command::new(env::current_exe()?);
        command
            .current_dir(dir.path())
            .args(["--exact", TEST, "--nocapture"])
            .env(DESTINATION, host.local_addr().to_string());
        let output = runtime::task::spawn_blocking(move || command.output()).await??;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stdout}\n{stderr}");
        assert!(
            stdout.contains(&format!("The remote counter returned {expected}.")),
            "{stdout}"
        );
    }
    app.shutdown_all().await
}
