use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use parking_lot::RwLock;
use rcua_protocol::{DiscoveredPeer, PeerConfig};
use std::collections::HashMap;
use std::sync::Arc;

const SERVICE_TYPE: &str = "_rcua._tcp.local.";

#[derive(Clone)]
pub struct LanDiscovery {
    discovered: Arc<RwLock<HashMap<String, DiscoveredPeer>>>,
    _daemon: Arc<Option<ServiceDaemon>>,
}

impl LanDiscovery {
    pub fn start(node_name: &str, port: u16) -> Self {
        let discovered: Arc<RwLock<HashMap<String, DiscoveredPeer>>> =
            Arc::new(RwLock::new(HashMap::new()));

        let daemon = match ServiceDaemon::new() {
            Ok(d) => d,
            Err(err) => {
                tracing::warn!("mDNS LAN discovery unavailable: {err}");
                return Self {
                    discovered,
                    _daemon: Arc::new(None),
                };
            }
        };

        let instance_id = format!("{node_name}-{port}");
        let host_name = format!("{}.local.", sanitize_mdns_label(node_name));
        let properties = [
            ("node_name", node_name),
            ("os", std::env::consts::OS),
            ("arch", std::env::consts::ARCH),
            ("version", env!("CARGO_PKG_VERSION")),
        ];

        if let Ok(info) = ServiceInfo::new(
            SERVICE_TYPE,
            &instance_id,
            &host_name,
            "",
            port,
            &properties[..],
        ) {
            let info = info.enable_addr_auto();
            if let Err(err) = daemon.register(info) {
                tracing::warn!("mDNS register failed: {err}");
            }
        }

        if let Ok(rx) = daemon.browse(SERVICE_TYPE) {
            let map = Arc::clone(&discovered);
            let self_instance = format!("{instance_id}.{SERVICE_TYPE}");
            let _ = std::thread::Builder::new()
                .name("rcua-mdns".into())
                .spawn(move || {
                    while let Ok(event) = rx.recv() {
                        match event {
                            ServiceEvent::ServiceResolved(info) => {
                                let full = info.get_fullname().to_string();
                                if full == self_instance {
                                    continue;
                                }
                                let ip = info
                                    .get_addresses_v4()
                                    .into_iter()
                                    .next()
                                    .map(|a| a.to_string())
                                    .unwrap_or_else(|| {
                                        info.get_hostname().trim_end_matches('.').to_string()
                                    });
                                let port = info.get_port();
                                let props = info.get_properties();
                                let peer_name = props
                                    .get_property_val_str("node_name")
                                    .unwrap_or(&ip)
                                    .to_string();
                                let peer = DiscoveredPeer {
                                    instance_name: full.clone(),
                                    node_name: peer_name,
                                    host: ip.clone(),
                                    port,
                                    url: format!("http://{ip}:{port}"),
                                    os: props.get_property_val_str("os").map(str::to_string),
                                    arch: props.get_property_val_str("arch").map(str::to_string),
                                    version: props
                                        .get_property_val_str("version")
                                        .map(str::to_string),
                                    configured_peer_id: None,
                                };
                                map.write().insert(full, peer);
                            }
                            ServiceEvent::ServiceRemoved(_, full) => {
                                map.write().remove(&full);
                            }
                            _ => {}
                        }
                    }
                });
        }

        Self {
            discovered,
            _daemon: Arc::new(Some(daemon)),
        }
    }

    pub fn list_discovered(&self, configured: &[PeerConfig]) -> Vec<DiscoveredPeer> {
        let mut out: Vec<DiscoveredPeer> = self.discovered.read().values().cloned().collect();
        for item in &mut out {
            let norm_url = item.url.trim_end_matches('/');
            item.configured_peer_id = configured
                .iter()
                .find(|p| p.url.trim_end_matches('/') == norm_url)
                .map(|p| p.id.clone());
        }
        out.sort_by(|a, b| a.node_name.cmp(&b.node_name));
        out
    }
}

fn sanitize_mdns_label(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "rcua-node".into()
    } else {
        trimmed.to_string()
    }
}
