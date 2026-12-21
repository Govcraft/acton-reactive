# Cross-process actors (the `ipc` feature)

Enable IPC on Unix targets. Add a direct dependency on Serde with
`derive` for messages declared with `#[acton_message(ipc)]`.

```toml
[dependencies]
serde = { version = "1", features = ["derive"] }
acton-reactive = { version = "11", features = ["ipc"] }
# Use "ipc-messagepack" for MessagePack framing.
```

Acton schedules the Unix listener and client tasks. Use
`acton_reactive::ipc::transport` for the lower-level stream types.
For a different machine, use [authenticated nodes](distributed.md).

## Server side

```rust
#[acton_message(ipc)]
struct GetStock { sku: String }

#[acton_message(ipc)]
struct Stock { units: u32 }

impl Request for GetStock { type Response = Stock; }
impl RemoteRequest for GetStock {
    const MESSAGE_TYPE: &'static str = "GetStock";
}

let registry = app.ipc_registry();
registry.register::<GetStock>(GetStock::MESSAGE_TYPE);
registry.register::<Stock>("Stock");
let handle = builder.start().await;
app.ipc_expose("inventory", handle)?;          // Result<(), IpcNameInUse>
let mut config = IpcConfig::default();
config.socket.app_name = Some("inventory-service".into());
let listener = app.start_ipc_listener_with_config(config).await?;
```

`ipc_expose` returns an error when the name is already taken. The remote
name is independent of the actor's `Ern`. Register both request and reply
types before serving. The request name must match
`RemoteRequest::MESSAGE_TYPE`. An unregistered reply can fall back to a
debug representation, exposing fields and breaking typed deserialization.

`start_ipc_listener_with_config` takes an `IpcConfig` for the socket path,
connection limit (default 1024), timeouts and other settings.
`start_ipc_listener()` loads `ipc.toml` instead. For a coordinated stop,
await `listener.shutdown_gracefully()` before `app.shutdown_all()`.

## Client side

```rust
let mut config = IpcConfig::default();
config.socket.app_name = Some("inventory-service".into());
let client = IpcClient::connect(config.socket_path()).await?;
```

Set the same application name on both sides when their executable names
differ. Both processes must resolve the same runtime directory. An explicit
`socket.path` overrides the generated path.

| Method | Use for |
|---|---|
| `connect` / `connect_with_config` | opening the connection |
| `request` / `request_with_timeout` | one request, one response |
| `request_stream` / `request_stream_with_timeout` | one request, many responses |

In 11.1.0, `IpcClient::request_with_timeout` awaits admission to a bounded
writer queue (64 slots by default) before starting the reply timer. A stalled
peer can fill the queue. To bound caller latency, apply one outer deadline
to the whole call, including any application queue. Expiry cannot recall an
already queued write. Treat the result as unknown and consider duplicate
effects before retrying. Local `ask_with_timeout` includes mailbox admission.

## Typed remote requests

When the response type is known, request it through a remote actor handle.

```rust
let stock: Stock = client.actor("inventory")
    .ask(GetStock { sku: "book".into() })
    .await?;
```

Typed remote requests return `AskError`, including `PeerRejected` and
`TransportFailed`. Low-level client operations return `IpcError`.

## Push to the client

Remote peers can subscribe to broker broadcasts, so the server can push without
the client polling. This is the right shape for status feeds and progress
updates; polling over IPC is the same anti-pattern as polling in-process.

In 11.1.0 both `SubscriptionManager::forward_to_subscribers` and the Rust
client use bounded push queues with `try_send`. A full queue can drop a
notification. Local broker flushes and request acknowledgments cannot prove
remote consumption. Use sequence numbers to detect gaps when needed.
`request_stream` sends frames back to one requester. For pub/sub streams
use ordinary indexed events with explicit completion and idle expiry.

## Configuration

`IpcConfig::load()` selects the first existing file in this order.

1. `$XDG_CONFIG_HOME/acton/<binary-stem>/ipc.toml`
2. `$XDG_CONFIG_HOME/acton/ipc.toml`

The executable's file stem chooses the per-application path. See
[configuration.md](configuration.md) for the independent server deadlines.

`PeerCredentials` provides peer identity where supported. For privileged
operations check credentials and restrict access to the socket.

## Design note

Use a separate process when you need independent failure or resource
boundaries. Supervised restarts inside a running peer rebind exposed
actor names. Process termination breaks the connection. Let an external
supervisor restart the process, and give one local actor responsibility
for observing disconnection and reconnecting. Avoid assuming a `RemoteActorRef` stays valid.
