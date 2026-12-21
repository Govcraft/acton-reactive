//! Exact allowlist of portable actor operations for one authenticated device.

use acton_core::{
    link::Route,
    routing::{
        wire::{self, DIRECTORY},
        Error, Payload,
    },
};
use futures_util::future::BoxFuture;

use super::{AgentUri, Verb};

pub(super) type Response = Result<BoxFuture<'static, Result<Vec<u8>, Error>>, Error>;
pub(super) type Handler = Box<dyn Fn(&[u8]) -> Response + Send + Sync>;

pub(super) fn encode<const MAX: usize>(value: &impl Payload) -> Result<Vec<u8>, Error> {
    let mut output = vec![0; MAX];
    let n = value.encode(&mut output)?;
    if n > output.len() {
        return Err(Error::TooLarge);
    }
    output.truncate(n);
    Ok(output)
}

pub(super) struct Grant {
    uri: String,
    name: &'static str,
    session: u32,
    pub verb: Verb,
    pub handler: Handler,
}

impl Grant {
    fn matches(&self, uri: &str, name: &str) -> bool {
        self.uri == uri && self.name == name
    }
}

struct Entry {
    alias: u8,
    generation: u16,
    grant: Option<Grant>,
}

#[derive(Default)]
pub(super) struct Directory(Vec<Entry>);

impl Directory {
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    pub fn insert(
        &mut self,
        uri: &str,
        name: &'static str,
        verb: Verb,
        handler: Handler,
    ) -> Result<(), Error> {
        wire::validate(uri, name)?;
        if AgentUri::parse(uri)
            .map_err(|_| Error::Invalid)?
            .canonical()
            != uri
        {
            return Err(Error::Invalid);
        }
        if self.find(uri, name).is_some() {
            return Err(Error::Conflict);
        }
        let grant = Some(Grant {
            uri: uri.to_owned(),
            name,
            session: 0,
            verb,
            handler,
        });
        if let Some(entry) = self
            .0
            .iter_mut()
            .find(|e| e.grant.is_none() && e.generation < u16::MAX)
        {
            entry.generation += 1;
            entry.grant = grant;
        } else {
            let alias = u8::try_from(self.0.len() + 1).map_err(|_| Error::Exhausted)?;
            if alias >= DIRECTORY - 1 {
                return Err(Error::Exhausted);
            }
            self.0.push(Entry {
                alias,
                generation: 1,
                grant,
            });
        }
        Ok(())
    }

    fn find(&mut self, uri: &str, name: &str) -> Option<&mut Entry> {
        self.0
            .iter_mut()
            .find(|e| e.grant.as_ref().is_some_and(|g| g.matches(uri, name)))
    }

    pub fn withdraw(&mut self, uri: &str, name: &str) -> Result<u8, Error> {
        let entry = self.find(uri, name).ok_or(Error::Denied)?;
        entry.grant = None;
        Ok(entry.alias)
    }

    pub fn resolve(&mut self, session: u32, selector: &[u8]) -> Result<Vec<u8>, Error> {
        let (uri, name) = wire::read_selector(selector)?;
        let entry = self.find(uri, name).ok_or(Error::Denied)?;
        entry.grant.as_mut().ok_or(Error::Denied)?.session = session;
        let [lo, hi] = entry.generation.to_le_bytes();
        Ok(vec![entry.alias, lo, hi])
    }

    pub fn granted(&self, route: Route) -> Option<&Grant> {
        let entry = self.0.get(usize::from(route.alias()) - 1)?;
        let grant = entry.grant.as_ref()?;
        (grant.session == route.session() && entry.generation == route.generation())
            .then_some(grant)
    }
}
