# Runtime configuration in Acton Reactive 11.1.0

## Where the file lives

Runtime launch loads `acton/config.toml`. A separate lazy process-wide
configuration supplies mailbox and handler settings. Set paths and
configuration before starting any actors.

- On Unix, including macOS, Acton uses the XDG search path. It checks
  `$XDG_CONFIG_HOME/acton/config.toml` (default `~/.config/acton/config.toml`)
  followed by the directories in `$XDG_CONFIG_DIRS`.
- On non-Unix platforms, Acton looks under `%APPDATA%/acton/config.toml`.

Top-level tables may be omitted. **Include every field in any table you
supply.** A partial `[limits]` or `[timeouts]` table causes a parse error
and the loader falls back to defaults for the entire file. Check startup
logs if settings appear to have no effect.

Keep restart policy, supervision strategy, escalation, limiter thresholds
and actor wiring in code. Configure IPC separately in `ipc.toml`.

## Different settings per environment

On Unix, set `XDG_CONFIG_HOME` to a different directory per deployment.
A systemd drop-in can set it for a single service.

```ini
# /etc/systemd/system/ingest.service.d/override.conf
[Service]
Environment=XDG_CONFIG_HOME=/etc/ingest-service/prod
```

with the file at `/etc/ingest-service/prod/acton/config.toml`. Staging points
at its own directory with its own copy. This keeps one binary and one code
path, which is the thing ops actually asked for.

Note that `XDG_CONFIG_HOME` is process-wide, so it also relocates any *other*
XDG-aware config your program reads. That is usually what you want, but it is
worth knowing before you set it.

## Mailbox capacity precedence

```
ActorConfig::with_inbox_capacity(..) (per actor, wins)
        ↓
config.toml                          (process-wide default)
        ↓
built-in defaults                    (compiled in)
```

## Runtime settings and defaults

The following example includes the two tables the runtime uses for deadlines and limits.

```toml
[timeouts]                       # milliseconds
actor_shutdown = 10000
system_shutdown = 30000
read_only_handler_flush = 10

[limits]
concurrent_handlers_high_water_mark = 100   # concurrent act_on futures
actor_inbox_capacity = 512                  # default mailbox depth
dummy_channel_size = 1
max_supervision_depth = 10                  # may be left out
```

- `actor_inbox_capacity` bounds a mailbox. Sends can wait for space.
  `ActorConfig::with_inbox_capacity` overrides it per actor.
- `max_supervision_depth` is how many levels of supervised children may
  nest below a root actor. A child beyond it is refused with an error.
- `read_only_handler_flush` and `concurrent_handlers_high_water_mark`
  trigger a batch drain. The actor waits for the batch before receiving
  later messages. These settings do not limit tracked or detached tasks.
- `actor_shutdown` bounds child shutdown and related supervision waits.
  `system_shutdown` bounds the wait for roots during `shutdown_all` and
  applies separately when stopping the broker.

The `[defaults]`, `[tracing]`, `[paths]` and `[behavior]` tables deserialize
in 11.1.0 but have no runtime consumers. Configure tracing and filesystem
paths in the application.

Set `ActorConfig::with_turn_budget(TurnBudget::new(32).unwrap())`
on a particular actor to let other ready tasks run after 32 turns.
The default is 64. This is a code setting, separate from the batch flush
threshold and inbox depth.

## Application settings

`ActonConfig` and the loaded `CONFIG` singleton live in the private
`common` module. Load application-specific settings separately and pass them
to the actors at construction. Check startup logs for parse errors.
Configure peer identity, authorization and journal paths through the
[network](distributed.md) and [replication](durability.md) APIs.
Declare discovery with `NodeConfig`. Keep each journal path private to
one writer. Put the worker set, operations and administrator grants on a
[placement](placement.md) and keep the contract identical across peers.

## IPC configuration is separate

On Unix the `ipc` feature looks up `ipc.toml` in two tiers using the XDG search path for each.

1. `$XDG_CONFIG_HOME/acton/<binary-stem>/ipc.toml` for the executable
2. `$XDG_CONFIG_HOME/acton/ipc.toml` for the shared configuration

The first file found wins. The IPC loader supplies defaults for missing
fields in individual tables. A parse failure selects built-in defaults.
The executable name controls lookup even if the file sets `socket.app_name`. The shared tier is for things that are genuinely
machine-wide, like a socket directory convention. Put the socket path outside
`/tmp` for anything that should outlive a login session.

### Independent IPC deadlines in 11.x

```toml
# ipc.toml, default values in milliseconds
[timeouts]
admission_timeout_ms = 60000
request_timeout_ms = 30000
read_timeout_ms = 60000
write_timeout_ms = 30000
subscription_read_timeout_ms = 0
```

Policy admission uses `admission_timeout_ms`. After admission, connections
without subscriptions use `read_timeout_ms`, and subscribers use
`subscription_read_timeout_ms`. Zero independently disables any of those three
deadlines. For a publish-only source that may remain idle indefinitely, set
`read_timeout_ms = 0` while keeping a finite admission timeout. This does not
add reconnection or delivery acknowledgement to a client.

In 9.x the read timeout also bounded admission. To preserve a customized
admission deadline when upgrading, set the new admission field explicitly.

## What to tell users of your program

If your program ships with tuned defaults, say so in its README: which file it
reads, which keys it cares about, and what the values mean operationally.
A config system nobody documents is a config system nobody uses, and the
defaults become the only configuration that exists.
