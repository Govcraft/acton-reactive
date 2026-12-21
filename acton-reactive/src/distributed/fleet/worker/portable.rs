//! Only the assigned worker can fetch the module. Every invocation gets
//! clean guest memory, even after a trap or a rejected response.
use super::super::{invalid, library, WasmModule};
use super::{
    start, Call, DeliveryError, Factory, Image, Instance, Node, Placement, Plan, Response,
    WorkerHandle,
};
use crate::runtime::task::spawn_blocking;
use base64::prelude::{Engine as _, BASE64_STANDARD_NO_PAD as BASE64};
use serde_json::Value;
use std::io;

impl Node {
    /// Offer an empty Wasm host. An assignment obtains a checked copy of
    /// its installed module and the last committed checkpoint from voters.
    pub fn offer_wasm(&self, placement: &Placement) -> io::Result<WorkerHandle> {
        if !placement.portable {
            return Err(invalid("use offer for a native placement"));
        }
        let plan = placement.bind()?;
        let node = self.clone();
        let source = plan.clone();
        let factory: Factory = Box::new(move |activation| {
            let node = node.clone();
            let source = source.clone();
            Box::pin(async move {
                let hash = activation.code.ok_or(DeliveryError::Unavailable)?;
                let package = library::fetch(&node, &source, hash).await?;
                let module = package.compile().await?;
                let state = activation
                    .restore::<String>()?
                    .map(|blob| BASE64.decode(blob))
                    .transpose()
                    .map_err(|_| DeliveryError::InvalidMessage)?
                    .unwrap_or_default();
                Ok(Instance::Wasm(Box::new(Guest { module, state })))
            })
        });
        start(self, plan, factory)
    }
}

pub(super) struct Guest {
    module: WasmModule,
    state: Vec<u8>,
}

impl Guest {
    pub async fn handle(
        &mut self,
        call: Call,
        plan: &Plan,
    ) -> Result<(Response, Image), DeliveryError> {
        let contract = &plan.contract;
        if !contract.callers.contains(&call.caller) {
            return Err(DeliveryError::Denied);
        }
        let route = contract
            .routes
            .iter()
            .find(|&(&(op, name), _)| op == call.op && name == call.name)
            .map(|(_, route)| route)
            .ok_or(DeliveryError::Denied)?;
        (route.input)(call.payload.clone())?;
        let output = route.output;
        let module = self.module.clone();
        let state = self.state.clone();
        let result = spawn_blocking(move || {
            let (reply, next) = module.turn(call.op, &call.name, &call.payload, &state)?;
            output(reply.clone()).map_err(|_| DeliveryError::UnexpectedReply)?;
            Ok((reply, next))
        })
        .await
        .map_err(|_| DeliveryError::GuestTrap)?;
        let reply = result.map(|(reply, next)| {
            self.state = next;
            reply
        });
        let image = if self.state.is_empty() {
            Image::Empty
        } else {
            Image::Saved(Value::String(BASE64.encode(&self.state)))
        };
        Ok((reply, image))
    }
}
