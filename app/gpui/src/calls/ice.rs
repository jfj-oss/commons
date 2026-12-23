//! Which ICE servers a call may use (patch L1, CALLS-PLAN.md section 3). The same rule as `fixIce` in call.js: Google's
//! and Twilio's public STUN servers are never contacted (they would learn who is calling), and TURN over TLS is moved
//! from the port 443 LiveKit tells everyone to the port the relay says it really listens on.
use livekit::rtc_engine::IceServersFilter;
use livekit::webrtc::prelude::IceServer;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use tokio_rustls::rustls::{crypto::ring, pki_types::ServerName, ClientConfig, RootCertStore};
use tokio_rustls::TlsConnector;

/// `stun:` or `stuns:` on a host under google.com or twilio.com (case does not matter), like call.js's
/// `/^stuns?:.*(google|twilio)\.com/i`.
fn banned(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    (u.starts_with("stun:") || u.starts_with("stuns:")) && (u.contains("google.com") || u.contains("twilio.com"))
}

/// `turns:host:443...` becomes `turns:host:<port>...`, like call.js's `/^(turns:[^:?]+):443\b/i`.
fn move_turns(url: &str, port: u16) -> String {
    if !url.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("turns:")) { return url.to_string(); }
    let rest = &url[6..];
    let host_end = rest.find([':', '?']).unwrap_or(rest.len());
    let after = &rest[host_end..];
    if host_end == 0 || !after.starts_with(":443") { return url.to_string(); }
    let tail = &after[4..];
    // `\b` after 443: the port must end there (not :4430)
    if tail.chars().next().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') { return url.to_string(); }
    format!("{}{}:{}{}", &url[..6], &rest[..host_end], port, tail)
}

pub fn fix_ice(servers: Vec<IceServer>, turn_port: Option<u16>) -> Vec<IceServer> {
    servers.into_iter().filter_map(|mut s| {
        s.urls = s.urls.into_iter().filter(|u| !banned(u)).map(|u| match turn_port { Some(p) => move_turns(&u, p), None => u }).collect();
        (!s.urls.is_empty()).then_some(s)
    }).collect()
}

/// libwebrtc checks `turns:` servers against a root list built into it, which refuses the certificate Tailscale Funnel
/// serves, so the TLS is done here with the system's roots and libwebrtc speaks plain TURN to a port on loopback.
/// `turns:host:port?transport=tcp` in, `(host, port)` out.
fn turns_target(url: &str) -> Option<(&str, u16)> {
    let rest = url.strip_prefix("turns:")?;
    let (addr, query) = rest.split_once('?').unwrap_or((rest, "transport=tcp"));
    if query != "transport=tcp" { return None; }
    let (host, port) = addr.rsplit_once(':')?;
    Some((host, port.parse().ok()?))
}

fn through_loopback(url: String) -> String {
    let Some((host, port)) = turns_target(&url) else { return url };
    match tls_front(host, port) {
        Ok(local) => format!("turn:127.0.0.1:{local}?transport=tcp"),
        Err(e) => { log::warn!("call: no local TLS front for {host}:{port}: {e}"); url }
    }
}

/// A loopback port that carries each connection to `host:port` over TLS. One per server, for as long as the app runs.
fn tls_front(host: &str, port: u16) -> std::io::Result<u16> {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    static FRONTS: Mutex<BTreeMap<(String, u16), u16>> = Mutex::new(BTreeMap::new());
    let mut fronts = FRONTS.lock().unwrap();
    if let Some(local) = fronts.get(&(host.to_string(), port)) { return Ok(*local); }
    let rt = match RT.get() {
        Some(rt) => rt,
        None => { let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).thread_name("mega-turn-tls").enable_all().build()?; RT.get_or_init(|| rt) }
    };
    let name = ServerName::try_from(host.to_string()).map_err(std::io::Error::other)?;
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    let config = ClientConfig::builder_with_provider(Arc::new(ring::default_provider())).with_safe_default_protocol_versions().map_err(std::io::Error::other)?.with_root_certificates(roots).with_no_client_auth();
    let tls = TlsConnector::from(Arc::new(config));
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let local = listener.local_addr()?.port();
    let server = (host.to_string(), port);
    rt.spawn(async move {
        let Ok(listener) = tokio::net::TcpListener::from_std(listener) else { return };
        while let Ok((mut inside, _)) = listener.accept().await {
            let (tls, name, server) = (tls.clone(), name.clone(), server.clone());
            tokio::spawn(async move {
                let carried = async {
                    let outside = tokio::net::TcpStream::connect((server.0.as_str(), server.1)).await?;
                    outside.set_nodelay(true)?;
                    inside.set_nodelay(true)?;
                    let mut outside = tls.connect(name, outside).await?;
                    tokio::io::copy_bidirectional(&mut inside, &mut outside).await
                };
                if let Err(e) = carried.await { log::info!("call: TURN connection to {}:{}: {e}", server.0, server.1); }
            });
        }
    });
    fronts.insert((host.to_string(), port), local);
    Ok(local)
}

/// The hook handed to `RoomOptions::ice_servers_filter`. `seen` (tests only) receives the server's list as it arrived,
/// with credentials left out.
pub fn filter(turn_port: Option<u16>, seen: Option<Arc<dyn Fn(Vec<String>) + Send + Sync>>) -> IceServersFilter {
    IceServersFilter(Arc::new(move |servers: Vec<IceServer>| {
        if let Some(f) = &seen { f(servers.iter().flat_map(|s| s.urls.clone()).collect()); }
        let mut fixed = fix_ice(servers, turn_port);
        for s in &mut fixed { s.urls = std::mem::take(&mut s.urls).into_iter().map(through_loopback).collect(); }
        fixed
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(urls: &[&str]) -> IceServer { IceServer { urls: urls.iter().map(|u| u.to_string()).collect(), username: "u".into(), password: "p".into() } }

    #[test]
    fn google_and_twilio_stun_are_removed_and_empty_entries_go() {
        let out = fix_ice(vec![s(&["stun:stun.l.google.com:19302", "stun:global.stun.twilio.com:3478"]), s(&["STUNS:Stun1.L.Google.com:443", "stun:stun.example.org:3478"])], None);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].urls, vec!["stun:stun.example.org:3478"]);
        assert_eq!(out[0].username, "u");
    }
    #[test]
    fn turn_over_tls_moves_off_443_only_when_told() {
        let list = || vec![s(&["turns:turn.example.org:443?transport=tcp", "turn:turn.example.org:443?transport=udp", "turns:turn.example.org:4430", "turns:other:443"])];
        assert_eq!(fix_ice(list(), Some(5349))[0].urls, vec!["turns:turn.example.org:5349?transport=tcp", "turn:turn.example.org:443?transport=udp", "turns:turn.example.org:4430", "turns:other:5349"]);
        assert_eq!(fix_ice(list(), None)[0].urls, list()[0].urls);
    }
    #[test]
    fn only_turn_over_tls_on_tcp_goes_through_loopback() {
        assert_eq!(turns_target("turns:turn.example.org:10000?transport=tcp"), Some(("turn.example.org", 10000)));
        assert_eq!(turns_target("turns:turn.example.org:443"), Some(("turn.example.org", 443)));
        assert_eq!(turns_target("turns:turn.example.org:443?transport=udp"), None);
        assert_eq!(turns_target("turn:turn.example.org:3478?transport=tcp"), None);
        let local = through_loopback("turns:turn.example.org:10000?transport=tcp".into());
        assert!(local.starts_with("turn:127.0.0.1:") && local.ends_with("?transport=tcp"), "{local}");
        assert_eq!(through_loopback("turns:turn.example.org:10000?transport=tcp".into()), local, "one front per server");
    }
    #[test]
    fn a_turn_server_on_google_is_not_a_stun_server() {
        assert_eq!(fix_ice(vec![s(&["turn:turn.google.com:3478"])], None)[0].urls, vec!["turn:turn.google.com:3478"]);
    }
}
