//! Import-free Wasm turns. Only the caller-supplied bytes and the
//! previous checkpoint cross the isolation boundary.

use super::{
    super::{
        export::{decode, encode, valid_name, Operation, Response},
        RemoteMessage, RemoteRequest,
    },
    bytes, digest, DeliveryError,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use wasmi::{
    CompilationMode, Config, EnforcedLimits, Engine, Instance, Memory, Module, Store, StoreLimits,
    StoreLimitsBuilder, TypedFunc,
};

const BUFFER: usize = 65_536;
const MEMORY: usize = 2 * 1024 * 1024;
const FUEL: u64 = 2_000_000;
const MAX_CHECKPOINT: usize = 4096;
type Handler = TypedFunc<(i32, i32, i32, i32), i64>;

/// An import-free WebAssembly actor with a fresh instance per turn.
///
/// Guests export `memory`, `acton_buffer_v1() -> i32` (the base of 64
/// KiB of scratch space), and `acton_handle_v1(i32,i32,i32,i32) -> i64`.
/// The host writes the wire name, JSON input and previous checkpoint
/// contiguously at that base. The handler receives the operation (0 for
/// send, 1 for ask), followed by the three byte lengths. It overwrites
/// the same buffer with the JSON reply (`null` for send) then up to 4096
/// bytes of state. Return the reply length in the low 32 bits and the
/// state length in the high 32 bits. All lengths are unsigned.
///
/// Calls use two million fuel units, one bounded table, a 2 MiB linear
/// memory limit, no imports and no start function. Traps discard the turn.
#[derive(Clone)]
pub struct WasmModule {
    module: Module,
    hash: [u8; 32],
}

impl WasmModule {
    /// Maximum size of a deployable binary.
    pub const MAX_BYTES: usize = 128 * 1024;

    /// Validate and translate the binary, then check its entry points.
    pub fn compile(binary: &[u8]) -> Result<Self, DeliveryError> {
        if binary.len() > Self::MAX_BYTES {
            return Err(DeliveryError::TooLarge);
        }
        if !binary.starts_with(b"\0asm") {
            return Err(DeliveryError::InvalidMessage);
        }
        let mut config = Config::default();
        config
            .consume_fuel(true)
            .allow_start_fn(false)
            .ignore_custom_sections(true)
            .compilation_mode(CompilationMode::Eager)
            .enforced_limits(EnforcedLimits::strict())
            .set_max_recursion_depth(64)
            .set_min_stack_height(1024)
            .set_max_stack_height(128 * 1024)
            .set_max_cached_stacks(0)
            .wasm_multi_memory(false);
        let engine = Engine::new(&config);
        let module = Module::new(&engine, binary).map_err(|_| DeliveryError::InvalidMessage)?;
        if module.imports().next().is_some() {
            return Err(DeliveryError::Denied);
        }
        Turn::open(&module)?;
        Ok(Self {
            module,
            hash: digest(binary),
        })
    }

    /// SHA-256 of the exact binary, including any custom sections.
    pub const fn digest(&self) -> [u8; 32] {
        self.hash
    }

    /// Run one local typed request, returning its reply and next checkpoint.
    /// Pass an empty slice to begin. The module retains no mutable guest state.
    pub fn ask<R>(&self, request: &R, state: &[u8]) -> Result<(R::Response, Vec<u8>), DeliveryError>
    where
        R: RemoteRequest,
        R::Response: DeserializeOwned,
    {
        let (reply, next) = self.turn(Operation::Ask, R::MESSAGE_TYPE, &encode(request)?, state)?;
        Ok((
            decode(reply).map_err(|_| DeliveryError::UnexpectedReply)?,
            next,
        ))
    }

    /// Run a local one-way operation and return its next checkpoint.
    pub fn send<M: RemoteMessage>(
        &self,
        message: &M,
        state: &[u8],
    ) -> Result<Vec<u8>, DeliveryError> {
        let (reply, next) =
            self.turn(Operation::Send, M::MESSAGE_TYPE, &encode(message)?, state)?;
        if !reply.is_null() {
            return Err(DeliveryError::UnexpectedReply);
        }
        Ok(next)
    }

    pub(super) fn turn(
        &self,
        op: Operation,
        name: &str,
        payload: &Value,
        state: &[u8],
    ) -> Result<(Value, Vec<u8>), DeliveryError> {
        if !valid_name(name) {
            return Err(DeliveryError::InvalidMessage);
        }
        let json = bytes(payload)?;
        if state.len() > MAX_CHECKPOINT
            || json.len() > BUFFER
            || name.len() + json.len() + state.len() > BUFFER
        {
            return Err(DeliveryError::TooLarge);
        }
        let mut turn = Turn::open(&self.module)?;
        turn.write(&[name.as_bytes(), &json, state])?;
        let size = |len| i32::try_from(len).map_err(|_| DeliveryError::TooLarge);
        let args = (
            i32::from(op == Operation::Ask),
            size(name.len())?,
            size(json.len())?,
            size(state.len())?,
        );
        let lengths = turn
            .entry
            .call(&mut turn.store, args)
            .map_err(|_| DeliveryError::GuestTrap)?
            .cast_unsigned();
        let reply_len =
            usize::try_from(lengths & u64::from(u32::MAX)).map_err(|_| DeliveryError::TooLarge)?;
        let state_len = usize::try_from(lengths >> 32).map_err(|_| DeliveryError::TooLarge)?;
        if state_len > MAX_CHECKPOINT || reply_len > BUFFER - state_len {
            return Err(DeliveryError::TooLarge);
        }
        let mut output = vec![0; reply_len + state_len];
        turn.memory
            .read(&turn.store, turn.base, &mut output)
            .map_err(|_| DeliveryError::GuestTrap)?;
        let next = output.split_off(reply_len);
        Ok((parse(&output)?, next))
    }
}

fn parse(output: &[u8]) -> Response {
    let value: Value =
        serde_json::from_slice(output).map_err(|_| DeliveryError::UnexpectedReply)?;
    encode(&value)
}

struct Turn {
    store: Store<StoreLimits>,
    entry: Handler,
    memory: Memory,
    base: usize,
}

impl Turn {
    fn open(module: &Module) -> Result<Self, DeliveryError> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(MEMORY)
            .table_elements(1024)
            .instances(1)
            .memories(1)
            .tables(1)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(module.engine(), limits);
        store.limiter(|limits| limits);
        store.set_fuel(FUEL).map_err(|_| DeliveryError::GuestTrap)?;
        let instance =
            Instance::new(&mut store, module, &[]).map_err(|_| DeliveryError::InvalidMessage)?;
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or(DeliveryError::InvalidMessage)?;
        let entry = instance
            .get_typed_func(&store, "acton_handle_v1")
            .map_err(|_| DeliveryError::InvalidMessage)?;
        let buffer = instance
            .get_typed_func::<(), i32>(&store, "acton_buffer_v1")
            .map_err(|_| DeliveryError::InvalidMessage)?;
        let base = usize::try_from(
            buffer
                .call(&mut store, ())
                .map_err(|_| DeliveryError::GuestTrap)?,
        )
        .map_err(|_| DeliveryError::InvalidMessage)?;
        if memory.data_size(&store).saturating_sub(base) < BUFFER {
            return Err(DeliveryError::InvalidMessage);
        }
        Ok(Self {
            store,
            entry,
            memory,
            base,
        })
    }

    fn write(&mut self, parts: &[&[u8]]) -> Result<(), DeliveryError> {
        let mut offset = self.base;
        for bytes in parts {
            self.memory
                .write(&mut self.store, offset, bytes)
                .map_err(|_| DeliveryError::GuestTrap)?;
            offset += bytes.len();
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests;
