---
title: Configuration
nextjs:
  metadata:
    title: Configuration
    description: All configuration options available in acton-reactive, including file locations, TOML format, and runtime customization.
---

This guide covers all configuration options available in `acton-reactive`, including file locations, TOML format, and runtime customization.

---

## Configuration File Locations

`acton-reactive` follows the XDG Base Directory Specification for configuration file locations.

### Search Order

The framework searches for `config.toml` in these locations (in order):

| Platform | Primary Location | Fallback |
|----------|-----------------|----------|
| Linux | `$XDG_CONFIG_HOME/acton/config.toml` | `~/.config/acton/config.toml` |
| macOS | `$XDG_CONFIG_HOME/acton/config.toml` | `~/Library/Application Support/acton/config.toml` |
| Windows | `%APPDATA%/acton/config.toml` | - |

### Behavior

- If no configuration file is found, default values are used
- If a configuration file exists but is malformed, an error is logged and defaults are used
- Configuration is loaded once at startup and cached globally

---

## Configuration Sections

### Timeouts

Control various timeout behaviors (all values in **milliseconds**).

```toml
[timeouts]
# Timeout for individual actor shutdown
actor_shutdown = 10000      # 10 seconds

# Timeout for entire system shutdown
system_shutdown = 30000     # 30 seconds

# Maximum wait before flushing concurrent read-only handlers
read_only_handler_flush = 10  # 10 milliseconds
```

| Option | Type | Default | Description |
|--------|------|---------|-------------|
| `actor_shutdown` | `u64` | `10000` | Maximum time to wait for a single actor to stop gracefully |
| `system_shutdown` | `u64` | `30000` | Maximum time to wait for the entire system to shutdown |
| `read_only_handler_flush` | `u64` | `10` | Timeout before forcing a flush of pending read-only handlers |

---

### Limits

Control capacity and resource limits.

```toml
[limits]
# Maximum concurrent read-only handlers before forced flush
concurrent_handlers_high_water_mark = 100

# MPSC channel buffer size for actor message inboxes
actor_inbox_capacity = 512

# Size for dummy/placeholder channels
dummy_channel_size = 1

# How many levels of supervised children may nest below a root actor
max_supervision_depth = 10
```

| Option | Type | Default | Description |
|--------|------|---------|-------------|
| `concurrent_handlers_high_water_mark` | `usize` | `100` | Maximum number of concurrent `act_on` handlers before they're flushed |
| `actor_inbox_capacity` | `usize` | `512` | Buffer size for actor message queues (backpressure threshold) |
| `dummy_channel_size` | `usize` | `1` | Size for internal placeholder channels |
| `max_supervision_depth` | `usize` | `10` | How many levels of supervised children may nest below a root actor. May be left out of a `[limits]` table |

#### Set the scheduling budget for an actor

A busy actor yields to the Acton scheduler after 64 consecutive ready turns by default.
To change the limit, pass a `TurnBudget` to `ActorConfig` when creating the
actor. This example lets the inbox hold 256 messages and yields after eight
ready turns.

```rust
use acton_reactive::prelude::*;

#[acton_actor]
struct Worker;

fn worker(runtime: &mut ActorRuntime) -> ManagedActor<Idle, Worker> {
    let budget = TurnBudget::new(8).expect("positive turn limit");
    let config = ActorConfig::new_with_name("worker")
        .expect("valid actor name")
        .with_inbox_capacity(256)
        .with_turn_budget(budget);
    runtime.new_actor_with_config(config)
}
```

Every envelope counts, including internal and unhandled messages. Waiting for
mail or suspending inside a handler refreshes the budget. Yielding lets Acton
schedule other work without forcing an early flush of concurrent reads.
A long synchronous handler still runs to completion. `TurnBudget::new(0)`
returns `None`.

#### Configure a portable actor

For a device without an allocator, use `acton-core` directly.
`Mailbox::<Command, 4>::new()` reserves four message slots. Call `open()`
to get one cloneable handle and one inbox. The call
`inbox.with_turn_budget(budget).run(&mut model)` returns an actor future.
The capacity bounds queued messages. The budget limits consecutive ready
turns. Neither setting changes the other.

Use `try_send` when a producer cannot wait. A full mailbox returns the
message so the producer can retry it. The asynchronous `send` waits for
space. Closing a handle stops new admissions and lets the actor process
accepted messages. Old handles remain closed when the mailbox is reused.

On a desktop, enable the `portable` feature of `acton-reactive` to access
the same types under `acton_reactive::portable`. This feature enables
owned handles and reply slots. Managed actors always require
`std`. The [temperature example](https://github.com/Govcraft/acton-reactive/tree/main/acton-core/examples/temperature)
shows both actors and the host startup code.

The [addressing example](https://github.com/Govcraft/acton-reactive/tree/main/acton-core/examples/addressed)
uses `InlineAgentUri` from `agent-uri` 0.7 and `ErnRef` from `acton-ern` 4
to resolve a public address to an open mailbox without a heap. A gateway can
instead send a short alias and generation to a memory-constrained device.
Reopening a mailbox requires a new binding. The scheduler only needs a task
slot. Applications choose which actors to export and authorize access.

#### Run portable actors without a host runtime

Import `Scheduler` and `Task` from `acton_core::executor`. Reserve one slot
for each actor or producer you want to run concurrently. The wake signals
need static storage. Each pinned task can borrow local data.

```rust
use acton_core::{Actor, Mailbox, executor::{Scheduler, Task}};
use core::pin::pin;

fn run_once(model: &mut impl Actor<Message = u32>, command: u32) {
    static SCHEDULER: Scheduler<2> = Scheduler::new();
    let mailbox = Mailbox::<u32, 4>::new();
    let (handle, inbox) = mailbox.open().unwrap();
    let mut actor = pin!(Task::new(inbox.run(model)));
    let mut producer = pin!(Task::new(async move {
        handle.send(command).await.unwrap();
        handle.close();
    }));
    let mut runner = SCHEDULER.try_start().unwrap();
    runner.spawn(actor.as_mut()).unwrap();
    runner.spawn(producer.as_mut()).unwrap();
    runner.run().unwrap();
}
```

This producer sends one command and closes the mailbox. The example assumes
the handler needs no external events. Use `runner.tick()` to poll at most
one ready task per iteration of a device loop. If all remaining tasks
are waiting, `runner.run()` returns `Err(Idle)` unless you provide a
`Parker` with `Scheduler::with_parker`. The parker must remember a wake
that arrives just before the device sleeps.

Run the [complete example](https://github.com/Govcraft/acton-reactive/tree/main/acton-core/examples/standalone)
from the workspace root with
`cargo run --locked -p acton-core --no-default-features --example standalone`.

For a trusted device connection, [Device links](/docs/distributed/device-links)
shows the frame codec, alias generation and gateway export. Configure a
network listener explicitly with `ActorRuntime::start_node` and `NodeConfig`.
Use [ReplicaConfig or MergeConfig](/docs/distributed/durable-actors) for
each participating durable actor. Configure the voter roster, eligible
workers, grants and checkpoint in a shared [placement contract](/docs/distributed/placement).
For [transactional delivery](/docs/distributed/transactions), configure
both ends of an outbox route before opening the journals. Choose seeds,
introductions or multicast on [NodeConfig](/docs/distributed/connecting-nodes#discover-a-peer-when-its-address-changes).
IPC socket settings do not set peer permissions or membership.

#### Understanding Handler Limits

Read-only handlers (`act_on`) can execute concurrently. The `concurrent_handlers_high_water_mark` prevents unbounded concurrency:

```mermaid
flowchart TD
    A["Messages arrive: M1, M2, M3, ... M100"]
    A --> B["Handler for M1 spawned"]
    A --> C["Handler for M2 spawned"]
    A --> D["..."]
    A --> E["Handler for M100 spawned"]
    E --> F["HWM reached: Wait for all 100<br/>to complete before processing more"]
```

---

### Defaults

Default values used when creating actors.

```toml
[defaults]
# Default actor name when none provided
actor_name = "actor"

# Default root ERN identifier
root_ern = "default"
```

| Option | Type | Default | Description |
|--------|------|---------|-------------|
| `actor_name` | `String` | `"actor"` | Name assigned when `new_actor()` is called without a name |
| `root_ern` | `String` | `"default"` | Base identifier for the root namespace |

---

### Tracing

Configure logging and tracing levels.

```toml
[tracing]
# Verbosity settings (used by tracing-subscriber)
debug = "debug"
trace = "trace"
info = "info"
```

| Option | Type | Default | Description |
|--------|------|---------|-------------|
| `debug` | `String` | `"debug"` | Debug level filter string |
| `trace` | `String` | `"trace"` | Trace level filter string |
| `info` | `String` | `"info"` | Info level filter string |

---

### Paths

Directory paths for various file storage needs.

```toml
[paths]
# Log file directory
logs = "~/.local/share/acton/logs"

# Cache directory
cache = "~/.cache/acton"

# Data storage directory
data = "~/.local/share/acton"

# Configuration directory
config = "~/.config/acton"
```

| Option | Type | Default | Description |
|--------|------|---------|-------------|
| `logs` | `String` | `~/.local/share/acton/logs` | Directory for log files |
| `cache` | `String` | `~/.cache/acton` | Directory for cached data |
| `data` | `String` | `~/.local/share/acton` | Directory for persistent data |
| `config` | `String` | `~/.config/acton` | Directory for configuration |

---

### Behavior

Toggle behavioral features on/off.

```toml
[behavior]
# Enable structured tracing output
enable_tracing = true

# Enable metrics collection
enable_metrics = false
```

| Option | Type | Default | Description |
|--------|------|---------|-------------|
| `enable_tracing` | `bool` | `true` | Enable structured logging via `tracing` |
| `enable_metrics` | `bool` | `false` | Enable metrics collection (when implemented) |

---

## Complete Reference

### All Configuration Options

```toml
# acton-reactive Configuration
# Place this file at: ~/.config/acton/config.toml

[timeouts]
actor_shutdown = 10000           # ms - Individual actor shutdown timeout
system_shutdown = 30000          # ms - System-wide shutdown timeout
read_only_handler_flush = 10     # ms - Read-only handler flush timeout

[limits]
concurrent_handlers_high_water_mark = 100  # Max concurrent act_on handlers
actor_inbox_capacity = 512                  # Actor message queue size
dummy_channel_size = 1                      # Placeholder channel size
max_supervision_depth = 10                  # Levels of supervised children

[defaults]
actor_name = "actor"             # Default actor name
root_ern = "default"             # Default root ERN

[tracing]
debug = "debug"
trace = "trace"
info = "info"

[paths]
logs = "~/.local/share/acton/logs"
cache = "~/.cache/acton"
data = "~/.local/share/acton"
config = "~/.config/acton"

[behavior]
enable_tracing = true
enable_metrics = false
```

---

## Example Configurations

### Development Configuration

Optimized for development with more verbose logging and shorter timeouts:

```toml
# ~/.config/acton/config.toml (Development)

[timeouts]
actor_shutdown = 5000            # 5 seconds - fail fast
system_shutdown = 10000          # 10 seconds
read_only_handler_flush = 5      # Faster flush

[limits]
concurrent_handlers_high_water_mark = 50   # Lower for debugging
actor_inbox_capacity = 100                  # Smaller queues
dummy_channel_size = 1

[tracing]
debug = "debug"
trace = "trace"
info = "info"

[behavior]
enable_tracing = true
enable_metrics = true            # Enable for development insights
```

### Production Configuration

Optimized for production with higher capacity and longer timeouts:

```toml
# ~/.config/acton/config.toml (Production)
# (or set XDG_CONFIG_HOME to point elsewhere, e.g. /etc/acton)

[timeouts]
actor_shutdown = 30000           # 30 seconds - graceful shutdown
system_shutdown = 60000          # 60 seconds
read_only_handler_flush = 50     # More batching

[limits]
concurrent_handlers_high_water_mark = 500  # Higher throughput
actor_inbox_capacity = 1000                 # Larger buffers
dummy_channel_size = 1

[tracing]
debug = "warn"                   # Less verbose
trace = "error"
info = "info"

[paths]
logs = "/var/log/acton"
cache = "/var/cache/acton"
data = "/var/lib/acton"
config = "/etc/acton"

[behavior]
enable_tracing = true
enable_metrics = true
```

---

## Programmatic Access

### Accessing Configuration

Configuration is available via the global `CONFIG` static:

```rust
use acton_reactive::common::config::CONFIG;

fn example() {
    // Access timeout settings
    let shutdown_timeout = CONFIG.timeouts.system_shutdown;

    // Access limits
    let inbox_size = CONFIG.limits.actor_inbox_capacity;

    // Access as Duration
    let duration = CONFIG.system_shutdown_timeout();
}
```

### Configuration Loading

The configuration is loaded lazily on first access:

```rust
use acton_reactive::common::config::ActonConfig;

fn custom_load() {
    // Load manually (usually not needed)
    let config = ActonConfig::load();

    // Or use the global instance
    use acton_reactive::common::config::CONFIG;
    let _ = &*CONFIG; // Force load
}
```

---

## IPC Configuration

When the `ipc` feature is enabled, the IPC listener reads its own configuration from a **separate file**. `IpcConfig::load()` searches two locations in order:

1. `$XDG_CONFIG_HOME/acton/<app_name>/ipc.toml` — per-application
2. `$XDG_CONFIG_HOME/acton/ipc.toml` — shared by every acton IPC server on the machine

The first one found wins, and which was used is logged at startup and reported by `ConfigSource`. If neither exists, defaults are used.

{% callout type="note" title="Changed in 9.0.0" %}
Only the shared path used to be read, while the documentation promised the per-application one, so a file placed where the docs said produced default settings with no warning. The shared location still loads, so no action is required. Move a file to the per-application path only if you want that application's settings to stop being shared.
{% /callout %}

### ipc.toml Structure

```toml
[socket]
# Override the default socket path (optional).
# Default: $XDG_RUNTIME_DIR/acton/<app_name>/ipc.sock
# path = "/run/user/1000/acton/my_app/ipc.sock"
mode = 0o660             # Socket file permissions (Unix)
# app_name = "my_app"    # Defaults to the binary name

[limits]
max_connections = 1024
max_message_size = 1048576   # 1 MiB
push_buffer_size = 100       # Buffered push notifications per connection

[rate_limit]
enabled = true               # Rate limiting is ON by default
requests_per_second = 100    # Token bucket refill rate, per connection
burst_size = 50              # Token bucket capacity

[timeouts]
request_timeout_ms = 30000
admission_timeout_ms = 60000         # 0 = no policy admission deadline
read_timeout_ms = 60000              # 0 = no idle timeout
write_timeout_ms = 30000
subscription_read_timeout_ms = 0     # 0 = no timeout (default for subscribers)

[shutdown]
drain_timeout_ms = 5000      # Max wait for in-flight requests on shutdown
```

Each section maps to a nested field of `IpcConfig` (`socket`, `limits`, `rate_limit`, `timeouts`, `shutdown`), and each nested type (`SocketConfig`, `IpcLimitsConfig`, `RateLimitConfig`, `IpcTimeoutsConfig`, `ShutdownConfig`) is importable from `acton_reactive::ipc`.

### Default IPC Values

| Option | Default | Description |
|--------|---------|-------------|
| `socket.path` | `$XDG_RUNTIME_DIR/acton/<app_name>/ipc.sock` (falls back to `/tmp/acton/<app_name>/ipc.sock`) | Unix socket file path |
| `socket.mode` | `0o660` | Socket file permissions |
| `limits.max_connections` | `1024` | Maximum simultaneous connections |
| `limits.max_message_size` | `1048576` (1 MiB) | Maximum message size in bytes |
| `limits.push_buffer_size` | `100` | Push notifications buffered per connection; overflow is dropped |
| `rate_limit.enabled` | `true` | Per-connection token-bucket rate limiting |
| `rate_limit.requests_per_second` | `100` | Sustained request rate |
| `rate_limit.burst_size` | `50` | Maximum burst above the sustained rate |
| `timeouts.request_timeout_ms` | `30000` | Per-request timeout |
| `timeouts.admission_timeout_ms` | `60000` | Security policy admission deadline; `0` disables only admission timeout |
| `timeouts.read_timeout_ms` | `60000` | Idle read timeout for connections without subscriptions; `0` disables it |
| `timeouts.write_timeout_ms` | `30000` | Write timeout |
| `timeouts.subscription_read_timeout_ms` | `0` | Read timeout for connections with active subscriptions; `0` (default) lets subscribers stay connected indefinitely |
| `shutdown.drain_timeout_ms` | `5000` | Time to wait for in-flight requests during shutdown |

{% callout type="note" title="Zero means no timeout" %}
For `admission_timeout_ms`, `read_timeout_ms`, and `subscription_read_timeout_ms`, a value of `0` disables only that timeout. Admission is bounded independently before any client frames are processed. Subscription connections use `subscription_read_timeout_ms`; all other connections use `read_timeout_ms`.
{% /callout %}

### Configuring IPC Programmatically

Pass a custom `IpcConfig` to `start_ipc_listener_with_config`. Calling `start_ipc_listener()` instead loads `ipc.toml` (or defaults) automatically.

```rust
use acton_reactive::prelude::*;
use std::path::PathBuf;

#[cfg(feature = "ipc")]
async fn setup_ipc(runtime: &ActorRuntime) {
    let mut config = IpcConfig::load();  // start from ipc.toml / defaults
    config.socket.path = Some(PathBuf::from("/run/user/1000/myapp/acton.sock"));
    config.limits.max_connections = 50;
    config.timeouts.read = 0;  // no idle timeout

    let listener = runtime
        .start_ipc_listener_with_config(config)
        .await
        .expect("Failed to start IPC");
}
```

The nested config types are exported from `acton_reactive::ipc`, so you can also construct an `IpcConfig` directly instead of mutating a loaded one:

```rust
use acton_reactive::prelude::*;
use acton_reactive::ipc::{IpcConfig, IpcLimitsConfig, RateLimitConfig, ShutdownConfig};

#[cfg(feature = "ipc")]
async fn setup_ipc(runtime: &ActorRuntime) {
    let ipc_config = IpcConfig {
        limits: IpcLimitsConfig {
            max_connections: 50,
            ..IpcLimitsConfig::default()
        },
        rate_limit: RateLimitConfig {
            enabled: true,
            requests_per_second: 250,
            burst_size: 25,
        },
        shutdown: ShutdownConfig { drain_timeout: 1_000 },
        ..IpcConfig::default()
    };

    let listener = runtime
        .start_ipc_listener_with_config(ipc_config)
        .await
        .expect("Failed to start IPC");
}
```

---

## Best Practices

### 1. Use Sensible Defaults

The default configuration works well for most use cases. Only override values when you have specific requirements.

### 2. Adjust Inbox Capacity Based on Load

```toml
# High-throughput scenarios
[limits]
actor_inbox_capacity = 1000

# Memory-constrained scenarios
[limits]
actor_inbox_capacity = 50
```

### 3. Set Appropriate Shutdown Timeouts

Consider your application's cleanup requirements:

```toml
[timeouts]
# Simple apps: shorter timeouts
actor_shutdown = 5000

# Complex apps with DB connections, file I/O: longer timeouts
actor_shutdown = 30000
```

### 4. Monitor High Water Mark

If you see frequent handler flushes in logs, consider increasing the limit:

```toml
[limits]
concurrent_handlers_high_water_mark = 200
```

### 5. Use Different Configs Per Environment

```shell
# Development
export XDG_CONFIG_HOME=./config/dev
cargo run

# Production
export XDG_CONFIG_HOME=/etc/myapp
./my-acton-app
```
