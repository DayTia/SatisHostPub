//! IPv4 UPnP IGD for the user's directly assigned default gateway only.
//! No outside reachability test, firewall changes, or permanent leases.
use super::listeners::Protocol;
use anyhow::{Context, Result, bail, ensure};
use quick_xml::{Reader, events::Event};
use reqwest::{Url, blocking::Client};
use std::collections::BTreeMap;
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

const IO_TIMEOUT: Duration = Duration::from_millis(1400);
const MAX_XML: usize = 128 * 1024;
pub const LEASE_SECS: u32 = 300;
pub const PLAN_LIFETIME: Duration = Duration::from_secs(90);
pub const REFRESH_AFTER: Duration = Duration::from_secs(80);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Port {
    pub protocol: Protocol,
    pub external: u16,
    pub internal: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rule {
    Available,
    AlreadyMatches,
    Conflicting,
    OpenedBySatisHost,
    Unverified,
}

#[derive(Clone, Debug)]
pub struct Status {
    pub plan_id: u64,
    pub router: Ipv4Addr,
    pub local: Ipv4Addr,
    pub wan: Option<Ipv4Addr>,
    pub ports: Vec<(Port, Rule)>,
    pub can_enable: bool,
    pub has_owned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Mapping {
    target: Ipv4Addr,
    internal: u16,
    enabled: bool,
    description: String,
    lease_secs: u32,
}

impl Mapping {
    fn points_to(&self, local: Ipv4Addr, port: Port) -> bool {
        self.target == local && self.internal == port.internal && self.enabled
    }
    fn owned_by(&self, local: Ipv4Addr, port: Port, marker: &str) -> bool {
        self.target == local && self.internal == port.internal && self.description == marker
    }
}

trait Router {
    fn read(&self, port: Port) -> Result<Option<Mapping>>;
    fn add(&self, port: Port, target: Ipv4Addr, description: &str) -> Result<()>;
    fn delete(&self, port: Port) -> Result<()>;
}

pub struct Session {
    gateway: Gateway,
    status: Status,
    marker: String,
    last_checked: Instant,
    renew_after: Instant,
    owned: Vec<Port>,
    enabled: bool,
    known_lease_deadline: Option<Instant>,
}

impl Session {
    pub fn review(id: u64, local: Ipv4Addr, router: Ipv4Addr, ports: Vec<Port>) -> Result<Self> {
        let gateway = Gateway::discover(local, router)?;
        // A random, safe-to-display-neutral marker unique to this app session.
        // Keep it short for router descriptions, not an authentication token.
        let mut marker = [0u8; 12];
        rustls::crypto::ring::default_provider()
            .secure_random
            .fill(&mut marker)
            .map_err(|_| anyhow::anyhow!("Could not generate a forwarding lease identifier"))?;
        let marker = format!(
            "SatisHost-{}",
            marker
                .iter()
                .map(|n| format!("{n:02x}"))
                .collect::<String>()
        );
        let mut session = Self {
            status: Status {
                plan_id: id,
                router,
                local,
                wan: gateway.wan().ok(),
                ports: ports
                    .into_iter()
                    .map(|port| (port, Rule::Unverified))
                    .collect(),
                can_enable: false,
                has_owned: false,
            },
            gateway,
            marker,
            last_checked: Instant::now(),
            renew_after: Instant::now(),
            owned: Vec::new(),
            enabled: false,
            known_lease_deadline: None,
        };
        session.inspect()?;
        Ok(session)
    }

    pub fn status(&self) -> Status {
        let mut status = self.status.clone();
        if self.owned.is_empty() && self.last_checked.elapsed() > PLAN_LIFETIME {
            status.can_enable = false;
        }
        status
    }

    pub fn due(&self) -> bool {
        self.enabled && Instant::now() >= self.renew_after
    }

    pub fn suspend(&mut self) {
        self.enabled = false;
        self.status.can_enable = false;
        self.status.wan = None;
        for (_, state) in &mut self.status.ports {
            *state = Rule::Unverified;
        }
    }

    pub fn forget_expired(&mut self) {
        if self
            .known_lease_deadline
            .is_some_and(|until| Instant::now() > until)
        {
            self.owned.clear();
            self.status.has_owned = false;
        }
    }

    fn inspect(&mut self) -> Result<()> {
        for (port, state) in &mut self.status.ports {
            *state = match self.gateway.read(*port)? {
                None => Rule::Available,
                Some(mapping)
                    if self.owned.contains(port)
                        && mapping.owned_by(self.status.local, *port, &self.marker)
                        && mapping.enabled
                        && mapping.lease_secs > 0 =>
                {
                    Rule::OpenedBySatisHost
                }
                Some(mapping) if mapping.points_to(self.status.local, *port) => {
                    Rule::AlreadyMatches
                }
                Some(_) => Rule::Conflicting,
            };
        }
        self.status.has_owned = !self.owned.is_empty();
        self.status.can_enable = self.owned.is_empty()
            && self
                .status
                .ports
                .iter()
                .any(|(_, status)| *status == Rule::Available)
            && self
                .status
                .ports
                .iter()
                .all(|(_, status)| matches!(status, Rule::Available | Rule::AlreadyMatches));
        self.last_checked = Instant::now();
        Ok(())
    }

    pub fn enable(&mut self, id: u64) -> Result<()> {
        ensure!(
            self.status.plan_id == id && self.last_checked.elapsed() <= PLAN_LIFETIME,
            "Check the router again before opening ports"
        );
        ensure!(
            self.status.can_enable,
            "The router plan is no longer available; check it again"
        );
        let expected = self.status.ports.clone();
        self.inspect()?;
        ensure!(
            self.status.ports == expected,
            "Router rules changed. Check the router again before opening ports."
        );
        let result = open_available(
            &self.gateway,
            self.status.local,
            &self.marker,
            &expected,
            &mut self.owned,
        )
        .and_then(|()| self.inspect());
        if let Err(error) = result {
            return match self.release() {
                Ok(()) => Err(error),
                Err(cleanup) => Err(error.context(format!(
                    "Automatic rollback could not be verified: {cleanup:#}. Check the router."
                ))),
            };
        }
        self.enabled = true;
        self.known_lease_deadline =
            Some(Instant::now() + Duration::from_secs(u64::from(LEASE_SECS)));
        self.renew_after = Instant::now() + REFRESH_AFTER;
        Ok(())
    }

    pub fn refresh_if_due(&mut self, valid: bool) -> Result<()> {
        if !self.enabled {
            return Ok(());
        }
        if !valid {
            return self.release();
        }
        if Instant::now() < self.renew_after {
            return Ok(());
        }
        let result = (|| {
            // Re-check every rule, including rules owned by the user, before extending ours.
            self.inspect()?;
            ensure!(
                self.status.ports.iter().all(|(_, state)| matches!(
                    state,
                    Rule::AlreadyMatches | Rule::OpenedBySatisHost
                )),
                "A router forwarding rule changed"
            );
            self.known_lease_deadline = None;
            for &port in &self.owned {
                ensure!(
                    self.gateway
                        .read(port)?
                        .is_some_and(|mapping| mapping.owned_by(
                            self.status.local,
                            port,
                            &self.marker
                        ) && mapping.enabled
                            && mapping.lease_secs > 0),
                    "An owned lease disappeared or changed"
                );
                self.gateway.add(port, self.status.local, &self.marker)?;
                validate_lease(&self.gateway, port, self.status.local, &self.marker)?;
            }
            self.known_lease_deadline =
                Some(Instant::now() + Duration::from_secs(u64::from(LEASE_SECS)));
            self.status.wan = self.gateway.wan().ok();
            self.renew_after = Instant::now() + REFRESH_AFTER;
            Ok(())
        })();
        if let Err(error) = result {
            let cleanup = self.release();
            return Err(match cleanup {
                Ok(()) => error,
                Err(cleanup) => error.context(format!(
                    "Could not verify removal of all owned leases: {cleanup:#}"
                )),
            });
        }
        Ok(())
    }

    pub fn release(&mut self) -> Result<()> {
        self.enabled = false;
        let result = remove_owned(
            &self.gateway,
            self.status.local,
            &self.marker,
            &mut self.owned,
        );
        self.status.has_owned = !self.owned.is_empty();
        self.status.can_enable = false;
        // Provide fresh evidence if available, otherwise discard stale claims.
        for (_, state) in &mut self.status.ports {
            *state = Rule::Unverified;
        }
        result?;
        self.inspect()?;
        self.status.can_enable = false; // No re-enable without an explicit fresh review.
        Ok(())
    }
}

fn open_available(
    router: &impl Router,
    local: Ipv4Addr,
    marker: &str,
    plan: &[(Port, Rule)],
    owned: &mut Vec<Port>,
) -> Result<()> {
    for (port, state) in plan {
        match state {
            Rule::Available => {
                ensure!(
                    router.read(*port)?.is_none(),
                    "The {} {} router rule is no longer free",
                    port.external,
                    port.protocol
                );
                // Track our candidate even if Add times out; release always re-checks real ownership.
                owned.push(*port);
                router.add(*port, local, marker)?;
                validate_lease(router, *port, local, marker)?;
            }
            Rule::AlreadyMatches => ensure!(
                router
                    .read(*port)?
                    .is_some_and(|mapping| mapping.points_to(local, *port)),
                "A pre-existing router rule no longer points to the game"
            ),
            _ => bail!("The selected router plan has a conflict"),
        }
    }
    Ok(())
}

fn validate_lease(router: &impl Router, port: Port, local: Ipv4Addr, marker: &str) -> Result<()> {
    let mapping = router
        .read(port)?
        .context("The router did not confirm the new forwarding rule")?;
    ensure!(
        mapping.points_to(local, port)
            && mapping.owned_by(local, port, marker)
            && (1..=LEASE_SECS).contains(&mapping.lease_secs),
        "The router did not confirm a bounded, matching lease. Use manual forwarding instead."
    );
    Ok(())
}

fn remove_owned(
    router: &impl Router,
    local: Ipv4Addr,
    marker: &str,
    owned: &mut Vec<Port>,
) -> Result<()> {
    let mut failures = Vec::new();
    owned.retain(|port| {
        let remove = (|| {
            if router
                .read(*port)?
                .is_some_and(|mapping| mapping.owned_by(local, *port, marker))
            {
                router.delete(*port)?;
                ensure!(
                    !router
                        .read(*port)?
                        .is_some_and(|mapping| mapping.owned_by(local, *port, marker)),
                    "The router still reports SatisHost's rule"
                );
            }
            Ok(())
        })();
        if let Err(error) = remove {
            failures.push(format!("{} {}: {error:#}", port.external, port.protocol));
            true
        } else {
            false
        }
    });
    ensure!(failures.is_empty(), "{}", failures.join("; "));
    Ok(())
}

struct Gateway {
    http: Client,
    service: String,
    control: Url,
}

impl Gateway {
    fn discover(local: Ipv4Addr, router: Ipv4Addr) -> Result<Self> {
        ensure!(
            router.is_private() || router.is_link_local(),
            "UPnP requires a directly connected private IPv4 router"
        );
        let socket = UdpSocket::bind((local, 0))?;
        socket.set_multicast_ttl_v4(1)?;
        socket2::SockRef::from(&socket).set_multicast_if_v4(&local)?;
        for target in [
            "urn:schemas-upnp-org:device:InternetGatewayDevice:2",
            "urn:schemas-upnp-org:device:InternetGatewayDevice:1",
            "urn:schemas-upnp-org:service:WANIPConnection:1",
            "upnp:rootdevice",
        ] {
            let query = format!(
                "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: {target}\r\n\r\n"
            );
            socket.send_to(query.as_bytes(), (Ipv4Addr::new(239, 255, 255, 250), 1900))?;
        }
        let until = Instant::now() + Duration::from_millis(1800);
        let mut bytes = [0u8; 8192];
        let http = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(IO_TIMEOUT)
            .timeout(IO_TIMEOUT)
            .local_address(std::net::IpAddr::V4(local))
            .build()?;
        let mut locations = std::collections::HashSet::new();
        while Instant::now() < until && locations.len() < 6 {
            socket.set_read_timeout(Some(
                until
                    .saturating_duration_since(Instant::now())
                    .max(Duration::from_millis(1)),
            ))?;
            let Ok((n, peer)) = socket.recv_from(&mut bytes) else {
                break;
            };
            if !matches!(peer, SocketAddr::V4(peer) if *peer.ip() == router) || n >= bytes.len() {
                continue;
            }
            let Some(location) = std::str::from_utf8(&bytes[..n])
                .ok()
                .and_then(ssdp_location)
                .and_then(|s| safe_url(Url::parse(s).ok()?, router).ok())
            else {
                continue;
            };
            if !locations.insert(location.clone()) {
                continue;
            }
            let Ok(response) = http
                .get(location.clone())
                .send()
                .and_then(|response| response.error_for_status())
            else {
                continue;
            };
            if !response.status().is_success() {
                continue;
            }
            let Ok(xml) = bounded_xml(response) else {
                continue;
            };
            let Ok(services) = services(&xml) else { continue };
            for (service, path) in services {
                let Ok(control) = location.join(&path).map_err(anyhow::Error::from)
                    .and_then(|url| safe_url(url, router)) else { continue };
                let gateway = Self {
                    http: http.clone(),
                    service,
                    control,
                };
                if gateway.wan().is_ok() {
                    return Ok(gateway);
                }
            }
        }
        bail!(
            "No supported UPnP IGD service answered on the default router. Use manual forwarding."
        )
    }

    fn call(&self, action: &str, args: &str) -> Result<BTreeMap<String, String>> {
        let body = format!(
            r#"<?xml version="1.0"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><u:{action} xmlns:u="{}">{args}</u:{action}></s:Body></s:Envelope>"#,
            self.service
        );
        let response = self
            .http
            .post(self.control.clone())
            .header("Content-Type", "text/xml; charset=utf-8")
            .header("SOAPAction", format!("\"{}#{action}\"", self.service))
            .body(body)
            .send()
            .context("Send request to the local router")?;
        let status = response.status();
        let wanted = format!("{action}Response");
        let values = result_fields(&bounded_xml(response)?, &wanted)?;
        if let Some(code) = values.get("errorCode") {
            if code == "714" && action == "GetSpecificPortMappingEntry" && status.is_server_error()
            {
                return Ok(BTreeMap::new());
            }
            bail!("Router rejected {action} with UPnP status {code}");
        }
        ensure!(
            status.is_success() && values.contains_key(&wanted),
            "Router did not acknowledge {action} (HTTP {status})"
        );
        Ok(values)
    }

    fn wan(&self) -> Result<Ipv4Addr> {
        let fields = self.call("GetExternalIPAddress", "")?;
        Ok(field(&fields, "NewExternalIPAddress")?.parse()?)
    }
}

impl Router for Gateway {
    fn read(&self, port: Port) -> Result<Option<Mapping>> {
        let fields = self.call("GetSpecificPortMappingEntry", &port_args(port))?;
        if fields.is_empty() {
            return Ok(None);
        }
        Ok(Some(Mapping {
            target: field(&fields, "NewInternalClient")?.parse()?,
            internal: field(&fields, "NewInternalPort")?.parse()?,
            enabled: matches!(field(&fields, "NewEnabled")?, "1" | "true"),
            description: field(&fields, "NewPortMappingDescription")?.to_owned(),
            lease_secs: field(&fields, "NewLeaseDuration")?.parse()?,
        }))
    }
    fn add(&self, port: Port, target: Ipv4Addr, description: &str) -> Result<()> {
        ensure!(
            description
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'),
            "Invalid lease marker"
        );
        self.call("AddPortMapping", &format!("{}<NewInternalPort>{}</NewInternalPort><NewInternalClient>{target}</NewInternalClient><NewEnabled>1</NewEnabled><NewPortMappingDescription>{description}</NewPortMappingDescription><NewLeaseDuration>{LEASE_SECS}</NewLeaseDuration>", port_args(port), port.internal))?;
        Ok(())
    }
    fn delete(&self, port: Port) -> Result<()> {
        self.call("DeletePortMapping", &port_args(port))?;
        Ok(())
    }
}

fn port_args(port: Port) -> String {
    format!(
        "<NewRemoteHost></NewRemoteHost><NewExternalPort>{}</NewExternalPort><NewProtocol>{}</NewProtocol>",
        port.external, port.protocol
    )
}

fn field<'a>(fields: &'a BTreeMap<String, String>, name: &str) -> Result<&'a str> {
    fields
        .get(name)
        .map(String::as_str)
        .with_context(|| format!("Router omitted {name}"))
}

fn bounded_xml(body: impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    body.take((MAX_XML + 1) as u64).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_XML, "Router XML exceeds 128 KiB");
    Ok(bytes)
}

fn safe_url(url: Url, router: Ipv4Addr) -> Result<Url> {
    ensure!(
        url.scheme() == "http"
            && url.username().is_empty()
            && url.password().is_none()
            && url
                .host_str()
                .is_some_and(|host| host.parse::<Ipv4Addr>() == Ok(router)),
        "UPnP location must belong to the local router"
    );
    ensure!(
        url.fragment().is_none() && url.as_str().len() <= 1024 && url.port() != Some(0),
        "Invalid UPnP control URL"
    );
    Ok(url)
}

fn ssdp_location(message: &str) -> Option<&str> {
    let mut lines = message.lines();
    let status = lines.next()?;
    if !status.starts_with("HTTP/1.1 200 ") && !status.starts_with("HTTP/1.0 200 ") {
        return None;
    }
    let mut locations = lines.filter_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case("LOCATION").then_some(value.trim())
    });
    let location = locations.next()?;
    locations.next().is_none().then_some(location)
}

// Parse only shallow bounded markup. DTDs, references and CDATA are not needed
// for IGD fields and are rejected rather than resolved.
fn visit_xml(xml: &[u8], mut closed: impl FnMut(&[String], String) -> Result<()>) -> Result<()> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut path = Vec::new();
    let mut contents = Vec::<String>::new();
    loop {
        match reader.read_event()? {
            Event::Start(event) => {
                ensure!(path.len() < 32, "Router XML nesting is too deep");
                path.push(std::str::from_utf8(event.local_name().as_ref())?.to_owned());
                contents.push(String::new());
            }
            Event::Empty(event) => {
                ensure!(path.len() < 32, "Router XML nesting is too deep");
                path.push(std::str::from_utf8(event.local_name().as_ref())?.to_owned());
                closed(&path, String::new())?;
                path.pop();
            }
            Event::Text(event) => {
                if let Some(text) = contents.last_mut() {
                    text.push_str(&event.decode()?);
                    ensure!(text.len() <= 2048, "Router XML field is too long");
                }
            }
            Event::End(_) => {
                let value = contents
                    .pop()
                    .context("Unexpected router XML closing element")?;
                closed(&path, value)?;
                path.pop();
            }
            Event::DocType(_) | Event::GeneralRef(_) | Event::CData(_) => {
                bail!("Unsupported router XML markup")
            }
            Event::Eof => {
                ensure!(path.is_empty(), "Incomplete router XML");
                break;
            }
            _ => {}
        }
    }
    Ok(())
}

fn services(xml: &[u8]) -> Result<Vec<(String, String)>> {
    let mut list = Vec::new();
    let mut kind = None;
    let mut path = None;
    visit_xml(xml, |tags, text| {
        if tags.ends_with(&["serviceList".into(), "service".into(), "serviceType".into()]) {
            kind = Some(text);
        } else if tags.ends_with(&["serviceList".into(), "service".into(), "controlURL".into()]) {
            path = Some(text);
        } else if tags.ends_with(&["serviceList".into(), "service".into()]) {
            let kind = kind.take();
            let path = path.take();
            if let (Some(kind), Some(path)) = (kind, path)
                && matches!(
                    kind.as_str(),
                    "urn:schemas-upnp-org:service:WANIPConnection:1"
                        | "urn:schemas-upnp-org:service:WANIPConnection:2"
                        | "urn:schemas-upnp-org:service:WANPPPConnection:1"
                        | "urn:schemas-upnp-org:service:WANPPPConnection:2"
                )
            {
                ensure!(list.len() < 8, "Too many forwarding services on the router");
                list.push((kind, path));
            }
        }
        Ok(())
    })?;
    Ok(list)
}

fn result_fields(xml: &[u8], wanted: &str) -> Result<BTreeMap<String, String>> {
    let mut values = BTreeMap::new();
    visit_xml(xml, |tags, text| {
        let record = tags.len() == 4
            && tags[0] == "Envelope"
            && tags[1] == "Body"
            && tags[2] == wanted
            || tags.len() == 6
                && tags[0] == "Envelope"
                && tags[1] == "Body"
                && tags[2] == "Fault"
                && tags[3] == "detail"
                && tags[4] == "UPnPError"
                && tags[5] == "errorCode"
            || tags.len() == 3 && tags[0] == "Envelope" && tags[1] == "Body" && tags[2] == wanted;
        if record {
            ensure!(
                values.insert(tags.last().unwrap().clone(), text).is_none(),
                "Ambiguous router reply"
            );
        }
        Ok(())
    })?;
    Ok(values)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wan {
    Unknown,
    Shared,
    Private,
    Public(SocketAddrV4),
}

pub fn wan_address(wan: Option<Ipv4Addr>, port: u16) -> Wan {
    let Some(ip) = wan else { return Wan::Unknown };
    let [a, b, c, _] = ip.octets();
    if a == 100 && (64..=127).contains(&b) {
        return Wan::Shared;
    }
    if ip.is_private() || ip.is_link_local() {
        return Wan::Private;
    }
    if matches!(a, 0 | 127 | 224..=255)
        || matches!((a, b, c), (192, 0, 0 | 2) | (198, 51, 100) | (203, 0, 113))
        || a == 198 && matches!(b, 18 | 19)
    {
        return Wan::Unknown;
    }
    Wan::Public(SocketAddrV4::new(ip, port))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const LOCAL: Ipv4Addr = Ipv4Addr::new(192, 168, 7, 20);
    const ROUTER: Ipv4Addr = Ipv4Addr::new(192, 168, 7, 1);
    const UDP: Port = Port {
        protocol: Protocol::Udp,
        external: 7777,
        internal: 7777,
    };
    const TCP: Port = Port {
        protocol: Protocol::Tcp,
        external: 7777,
        internal: 7777,
    };
    const RELIABLE: Port = Port {
        protocol: Protocol::Tcp,
        external: 8888,
        internal: 8888,
    };
    const MARKER: &str = "SatisHost-test-fresh";

    struct Mock {
        rules: RefCell<BTreeMap<(u16, Protocol), Mapping>>,
        mutations: RefCell<Vec<(&'static str, Port)>>,
        permanent: bool,
    }

    impl Mock {
        fn new(permanent: bool) -> Self {
            Self {
                rules: RefCell::default(),
                mutations: RefCell::default(),
                permanent,
            }
        }

        fn place(&self, port: Port, description: &str, lease_secs: u32) {
            self.rules.borrow_mut().insert(
                (port.external, port.protocol),
                Mapping {
                    target: LOCAL,
                    internal: port.internal,
                    enabled: true,
                    description: description.to_owned(),
                    lease_secs,
                },
            );
        }
    }

    impl Router for Mock {
        fn read(&self, port: Port) -> Result<Option<Mapping>> {
            Ok(self
                .rules
                .borrow()
                .get(&(port.external, port.protocol))
                .cloned())
        }
        fn add(&self, port: Port, target: Ipv4Addr, description: &str) -> Result<()> {
            assert_eq!(target, LOCAL);
            self.mutations.borrow_mut().push(("add", port));
            self.place(
                port,
                description,
                if self.permanent { 0 } else { LEASE_SECS },
            );
            Ok(())
        }
        fn delete(&self, port: Port) -> Result<()> {
            self.mutations.borrow_mut().push(("delete", port));
            self.rules
                .borrow_mut()
                .remove(&(port.external, port.protocol));
            Ok(())
        }
    }

    #[test]
    fn only_free_rules_are_opened_and_foreign_same_target_is_never_deleted() -> Result<()> {
        let mock = Mock::new(false);
        mock.place(TCP, "user-created", 0);
        let plan = [
            (TCP, Rule::AlreadyMatches),
            (UDP, Rule::Available),
            (RELIABLE, Rule::Available),
        ];
        let mut owned = Vec::new();
        open_available(&mock, LOCAL, MARKER, &plan, &mut owned)?;
        assert_eq!(owned, [UDP, RELIABLE]);
        // Another control point replaced our UDP rule with its own.
        mock.place(UDP, "other-software", 0);
        remove_owned(&mock, LOCAL, MARKER, &mut owned)?;
        assert_eq!(
            mock.mutations.into_inner(),
            [("add", UDP), ("add", RELIABLE), ("delete", RELIABLE)]
        );
        let rules = mock.rules.into_inner();
        assert_eq!(rules[&(7777, Protocol::Udp)].description, "other-software");
        assert_eq!(rules[&(7777, Protocol::Tcp)].description, "user-created");
        assert!(owned.is_empty());
        Ok(())
    }

    #[test]
    fn conflict_race_and_permanent_lease_cannot_silently_succeed() -> Result<()> {
        let mock = Mock::new(true);
        mock.place(TCP, "inserted-after-plan", 1);
        let mut owned = Vec::new();
        assert!(
            open_available(&mock, LOCAL, MARKER, &[(TCP, Rule::Available)], &mut owned).is_err()
        );
        assert!(mock.mutations.borrow().is_empty());
        assert!(
            open_available(&mock, LOCAL, MARKER, &[(UDP, Rule::Available)], &mut owned).is_err()
        );
        assert_eq!(owned, [UDP]);
        remove_owned(&mock, LOCAL, MARKER, &mut owned)?;
        assert_eq!(mock.mutations.into_inner(), [("add", UDP), ("delete", UDP)]);
        Ok(())
    }

    #[test]
    fn descriptor_does_not_follow_other_host_and_remote_wan_is_not_reachability_proof() -> Result<()>
    {
        let origin = safe_url(Url::parse("http://192.168.7.1:5000/device.xml")?, ROUTER)?;
        let xml = br#"<root><device><serviceList><service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:2</serviceType><controlURL>/control/wan</controlURL></service></serviceList></device></root>"#;
        let services = services(xml)?;
        assert_eq!(services.len(), 1);
        assert_eq!(
            safe_url(origin.join(&services[0].1)?, ROUTER)?.path(),
            "/control/wan"
        );
        for path in [
            "//192.168.7.2/control",
            "http://example.com/control",
            "https://192.168.7.1/control",
            "http://u@192.168.7.1/control",
        ] {
            assert!(safe_url(origin.join(path)?, ROUTER).is_err());
        }
        assert_eq!(
            ssdp_location(
                "HTTP/1.1 200 OK\r\nLOCATION: http://192.168.7.1:5000/device.xml\r\n\r\n"
            ),
            Some("http://192.168.7.1:5000/device.xml")
        );
        assert!(ssdp_location("HTTP/1.1 200 OK\r\nLOCATION: a\r\nLOCATION: b\r\n").is_none());
        assert_eq!(
            wan_address(Some(Ipv4Addr::new(100, 64, 2, 3)), 7777),
            Wan::Shared
        );
        assert_eq!(wan_address(Some(LOCAL), 7777), Wan::Private);
        assert_eq!(wan_address(Some(Ipv4Addr::UNSPECIFIED), 7777), Wan::Unknown);
        assert_eq!(
            wan_address(Some(Ipv4Addr::new(203, 0, 113, 1)), 7777),
            Wan::Unknown
        );
        assert!(matches!(
            wan_address(Some(Ipv4Addr::new(93, 184, 215, 14)), 7777),
            Wan::Public(_)
        ));
        Ok(())
    }

    #[test]
    fn soap_response_requires_expected_envelope_boundedness_and_unique_fields() -> Result<()> {
        let xml = br#"<s:Envelope><s:Body><u:GetExternalIPAddressResponse><NewExternalIPAddress>192.168.0.4</NewExternalIPAddress></u:GetExternalIPAddressResponse></s:Body></s:Envelope>"#;
        let value = result_fields(xml, "GetExternalIPAddressResponse")?;
        assert_eq!(field(&value, "NewExternalIPAddress")?, "192.168.0.4");
        assert!(result_fields(xml, "AddPortMappingResponse")?.is_empty());
        let bad =
            br#"<!DOCTYPE data [<!ENTITY attack SYSTEM "file:///ignore">]><data>&attack;</data>"#;
        assert!(result_fields(bad, "data").is_err());
        let duplicate = br#"<Envelope><Body><AddPortMappingResponse/><AddPortMappingResponse/></Body></Envelope>"#;
        assert!(result_fields(duplicate, "AddPortMappingResponse").is_err());
        assert!(bounded_xml(&vec![b'x'; MAX_XML + 1][..]).is_err());
        Ok(())
    }
}
