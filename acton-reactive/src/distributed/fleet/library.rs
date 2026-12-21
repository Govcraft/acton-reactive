//! Immutable modules have a separate journal. An upgrade first orders a
//! staging digest, then persists the bytes on a majority, then switches
//! the active digest. A slow or cancelled upload cannot evict active code.
use super::{
    super::Registration, bytes, contract::Plan, digest, invalid, protocol::wire, state::Directory,
    DeliveryError, Export, Node, PeerId, WasmModule, POLL, RPC,
};
use crate::{
    durable::{journal::Journal, ReplicaHandle},
    prelude::{RemoteRequest, Request},
    runtime::task::spawn_blocking,
};
use base64::prelude::{Engine as _, BASE64_STANDARD_NO_PAD as BASE64};
use futures_util::{stream::FuturesUnordered, StreamExt};
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::Path,
    sync::{Arc, Mutex},
};

pub(super) type Key = [u8; 32];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Package {
    pub hash: Key,
    data: String,
}

impl Package {
    pub fn new(binary: &[u8]) -> Result<Self, DeliveryError> {
        if binary.len() > WasmModule::MAX_BYTES {
            return Err(DeliveryError::TooLarge);
        }
        Ok(Self {
            hash: digest(binary),
            data: BASE64.encode(binary),
        })
    }

    fn decode(&self) -> Result<Vec<u8>, DeliveryError> {
        if self.data.len() > WasmModule::MAX_BYTES.div_ceil(3) * 4 {
            return Err(DeliveryError::TooLarge);
        }
        let bytes = BASE64
            .decode(&self.data)
            .map_err(|_| DeliveryError::InvalidMessage)?;
        if bytes.len() > WasmModule::MAX_BYTES || digest(&bytes) != self.hash {
            return Err(DeliveryError::InvalidMessage);
        }
        Ok(bytes)
    }

    pub async fn compile(&self) -> Result<WasmModule, DeliveryError> {
        let package = self.clone();
        spawn_blocking(move || WasmModule::compile(&package.decode()?))
            .await
            .map_err(|_| DeliveryError::InvalidMessage)?
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Transfer {
    Fetch(Key),
    Store {
        view: u64,
        position: u64,
        package: Package,
    },
}
wire!(Transfer, Option<Package>, "module");

#[derive(Serialize, Deserialize)]
struct Files {
    group: String,
    packages: Vec<Package>,
}
struct Disk {
    journal: Journal,
    files: Files,
}

impl Disk {
    fn open(path: &Path, group: String) -> io::Result<Self> {
        let (journal, previous) = Journal::open(path)?;
        let files = if let Some(bytes) = previous {
            let files: Files = serde_json::from_slice(&bytes).map_err(invalid)?;
            if files.group != group || files.packages.len() > 2 {
                return Err(invalid("wrong module journal"));
            }
            for package in &files.packages {
                package.decode().map_err(invalid)?;
            }
            files
        } else {
            Files {
                group,
                packages: Vec::new(),
            }
        };
        Ok(Self { journal, files })
    }

    fn get(&self, hash: Key) -> Option<&Package> {
        self.files
            .packages
            .iter()
            .find(|package| package.hash == hash)
    }

    fn save(&mut self, state: &Directory, package: Package) -> Result<(), DeliveryError> {
        if ![state.code, state.staged].contains(&Some(package.hash)) {
            return Err(DeliveryError::StaleRoute);
        }
        package.decode()?;
        if self.get(package.hash).is_some() {
            return Ok(());
        }
        let mut packages = self
            .files
            .packages
            .iter()
            .filter(|stored| [state.code, state.staged].contains(&Some(stored.hash)))
            .cloned()
            .collect::<Vec<_>>();
        packages.push(package);
        let next = Files {
            group: self.files.group.clone(),
            packages,
        };
        self.journal
            .commit(&bytes(&next)?)
            .map_err(|_| DeliveryError::Unavailable)?;
        self.files = next;
        Ok(())
    }
}

#[derive(Clone)]
struct Cache {
    disk: Arc<Mutex<Disk>>,
    replica: ReplicaHandle<Directory>,
}

impl Cache {
    async fn serve(
        &self,
        from: PeerId,
        voter: bool,
        transfer: Transfer,
    ) -> Result<Option<Package>, DeliveryError> {
        if let Transfer::Store { view, position, .. } = &transfer {
            if !voter {
                return Err(DeliveryError::Denied);
            }
            self.replica
                .wait_for(RPC / 2, |s| s.view != *view || s.committed >= *position)
                .await?;
        }
        let cache = self.clone();
        spawn_blocking(move || {
            let mut disk = cache.disk.lock().map_err(|_| DeliveryError::Unavailable)?;
            let point = cache.replica.checkpoint()?;
            match transfer {
                Transfer::Fetch(hash) => {
                    if point.state.code != Some(hash)
                        || (!voter
                            && point
                                .state
                                .owner
                                .as_ref()
                                .is_none_or(|owner| owner.worker != from))
                    {
                        return Err(DeliveryError::Denied);
                    }
                    disk.get(hash)
                        .cloned()
                        .map(Some)
                        .ok_or(DeliveryError::Unavailable)
                }
                Transfer::Store {
                    view,
                    position,
                    package,
                } => {
                    if point.status.primary != Some(from)
                        || point.status.view != view
                        || point.status.committed != position
                        || point.state.staged != Some(package.hash)
                    {
                        return Err(DeliveryError::StaleRoute);
                    }
                    disk.save(&point.state, package)?;
                    drop(disk);
                    Ok(None)
                }
            }
        })
        .await
        .map_err(|_| DeliveryError::Unavailable)?
    }
}

pub(super) struct Library {
    cache: Cache,
    _registration: Registration,
}

impl Library {
    pub async fn open(
        node: &Node,
        plan: &Plan,
        path: &Path,
        replica: ReplicaHandle<Directory>,
    ) -> io::Result<Option<Self>> {
        if !plan.contract.portable {
            return Ok(None);
        }
        let mut registration = node.reserve(&plan.library).map_err(invalid)?;
        let path = path.with_added_extension("modules");
        let group = plan.log.canonical();
        let disk = spawn_blocking(move || Disk::open(&path, group))
            .await
            .map_err(io::Error::other)??;
        let cache = Cache {
            disk: Arc::new(Mutex::new(disk)),
            replica,
        };
        let mut export = Export::gateway(&plan.library);
        let voters = plan.contract.voters.clone();
        for &id in voters.iter().chain(&plan.contract.workers) {
            export = export.allow(id);
        }
        let service = cache.clone();
        let export = export
            .forward::<Transfer, _, _>(move |from, transfer| {
                let cache = service.clone();
                let voter = voters.contains(&from);
                async move { cache.serve(from, voter, transfer).await }
            })
            .map_err(invalid)?;
        registration.publish(export).map_err(invalid)?;
        Ok(Some(Self {
            cache,
            _registration: registration,
        }))
    }

    pub async fn repair(&self, node: &Node, plan: &Plan) -> Result<(), DeliveryError> {
        let Some(hash) = self.cache.replica.checkpoint()?.state.code else {
            return Ok(());
        };
        if self
            .cache
            .disk
            .try_lock()
            .is_ok_and(|disk| disk.get(hash).is_some())
        {
            return Ok(());
        }
        let package = fetch(node, plan, hash).await?;
        let cache = self.cache.clone();
        spawn_blocking(move || {
            let mut disk = cache.disk.lock().map_err(|_| DeliveryError::Unavailable)?;
            let point = cache.replica.checkpoint()?;
            disk.save(&point.state, package)
        })
        .await
        .map_err(|_| DeliveryError::Unavailable)?
    }
}

pub(super) async fn fetch(node: &Node, plan: &Plan, hash: Key) -> Result<Package, DeliveryError> {
    let mut calls = FuturesUnordered::new();
    for &id in &plan.contract.voters {
        let actor = node.actor_at(id, &plan.library);
        calls.push(async move {
            actor
                .ask_with_timeout(Transfer::Fetch(hash), POLL * 2)
                .await
        });
    }
    while let Some(result) = calls.next().await {
        if let Ok(Some(package)) = result {
            if package.hash == hash && package.decode().is_ok() {
                return Ok(package);
            }
        }
    }
    Err(DeliveryError::Unavailable)
}

pub(super) async fn distribute(
    node: &Node,
    plan: &Plan,
    view: u64,
    position: u64,
    package: Package,
) -> Result<(), DeliveryError> {
    let mut calls = FuturesUnordered::new();
    for &id in &plan.contract.voters {
        let actor = node.actor_at(id, &plan.library);
        let request = Transfer::Store {
            view,
            position,
            package: package.clone(),
        };
        calls.push(async move { actor.ask_with_timeout(request, RPC).await });
    }
    let mut written = 0;
    while let Some(result) = calls.next().await {
        if matches!(result, Ok(None)) {
            written += 1;
        }
        if written > plan.contract.voters.len() / 2 {
            return Ok(());
        }
    }
    Err(DeliveryError::Unavailable)
}
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn partial_and_stale_upgrades_cannot_replace_the_active_binary() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("code");
        let open = || Disk::open(&path, "contract".into());
        let active = Package::new(b"original").unwrap();
        let mut state = Directory {
            code: Some(active.hash),
            ..Directory::default()
        };
        let mut disk = open()?;
        disk.save(&state, active.clone()).unwrap();
        let delayed = Package::new(b"stale").unwrap();
        state.staged = Some(delayed.hash);
        disk.save(&state, delayed.clone()).unwrap();
        for version in 0..8 {
            let package = Package::new(&[version]).unwrap();
            state.staged = Some(package.hash);
            let mut altered = package.clone();
            altered.data.push('A');
            assert_eq!(
                disk.save(&state, altered),
                Err(DeliveryError::InvalidMessage)
            );
            disk.save(&state, package).unwrap();
            assert_eq!(disk.files.packages.len(), 2);
            assert_eq!(
                disk.save(&state, delayed.clone()),
                Err(DeliveryError::StaleRoute)
            );
        }
        drop(disk);
        assert!(Disk::open(&path, "wrong".into()).is_err());
        let recovered = open()?;
        assert_eq!(
            recovered.get(active.hash).unwrap().decode().unwrap(),
            b"original"
        );
        assert!(recovered.get(delayed.hash).is_none());
        Ok(())
    }
}
