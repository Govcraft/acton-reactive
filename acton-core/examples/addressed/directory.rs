//! The application chooses which actors to export. Matching an address
//! locates a live mailbox. Authorization belongs at the transport boundary.

use acton_core::{
    link::{Binding, Route},
    ActorHandle, Mailbox,
};
use acton_ern::ErnRef;
use agent_uri::InlineAgentUri;

const ERN: &str = "ern:fleet:devices:team:sensor_01h455vb4pex5vsknk084sn02q";
const URI: &str = "agent://govcraft.ai/telemetry/temperature/sensor_01h455vb4pex5vsknk084sn02q";
const INCOMING: &str =
    "AGENT://GOVCRAFT.AI/telemetry/temperature/sensor_01h455vb4pex5vsknk084sn02q?ttl=300#status";

struct Export<'a> {
    public: InlineAgentUri,
    live: ActorHandle<'a, u8, 1>,
}

impl<'a> Export<'a> {
    // This application exports roots using their existing TypeID. A child
    // would need an explicit mapping to distinguish it from its siblings.
    fn root(
        public: InlineAgentUri,
        local: ErnRef<'_>,
        live: ActorHandle<'a, u8, 1>,
    ) -> Option<Self> {
        (local.path().is_empty() && local.root() == public.agent_id())
            .then_some(Self { public, live })
    }

    fn resolve(&self, requested: &InlineAgentUri) -> Option<&ActorHandle<'a, u8, 1>> {
        (self.public == *requested && !self.live.is_closed()).then_some(&self.live)
    }
}

pub fn route_reading() -> Option<u8> {
    let mailbox = Mailbox::new();
    let (handle, inbox) = mailbox.open().ok()?;
    let local = ErnRef::parse(ERN).ok()?;
    let public = InlineAgentUri::parse(URI).ok()?;
    let sensor = Export::root(public, local, handle)?;

    // A matching ID alone would incorrectly route the first two requests.
    for wrong in [
        "agent://elsewhere.example/telemetry/temperature/sensor_01h455vb4pex5vsknk084sn02q",
        "agent://govcraft.ai/telemetry/humidity/sensor_01h455vb4pex5vsknk084sn02q",
        "agent://govcraft.ai/telemetry/temperature/sensor_01h455vb4pex5vsknk084sn02r",
    ] {
        if sensor
            .resolve(&InlineAgentUri::parse(wrong).ok()?)
            .is_some()
        {
            return None;
        }
    }

    let incoming = InlineAgentUri::parse(INCOMING).ok()?;
    let handle = sensor.resolve(&incoming)?;
    let route = Route::new(1, 7, 1).ok()?;
    let binding = Binding::new(route, handle.clone()).ok()?;
    super::admit(&binding, route, 1, 34).ok()?;
    let reading = super::receive(inbox)?;
    let (next, _inbox) = mailbox.open().ok()?;
    // Starting the replacement cannot silently revive an old registration.
    (sensor.resolve(&incoming).is_none() && !next.is_closed()).then_some(reading)
}

#[test]
fn a_root_export_rejects_another_id_and_a_child_of_the_same_root() {
    let mailbox = Mailbox::new();
    let (handle, _inbox) = mailbox.open().unwrap();
    for ern in [
        "ern:fleet:devices:team:sensor_01h455vb4pex5vsknk084sn02r",
        "ern:fleet:devices:team:sensor_01h455vb4pex5vsknk084sn02q/child",
    ] {
        let public = InlineAgentUri::parse(URI).unwrap();
        assert!(Export::root(public, ErnRef::parse(ern).unwrap(), handle.clone()).is_none());
    }
}
