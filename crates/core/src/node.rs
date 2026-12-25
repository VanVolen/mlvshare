//! Ties one PC's parts together: network, answering on the LAN, hosting.
use crate::config::Config;
use crate::discovery::{self, Beacon};
use crate::host::Host;
use crate::net::Net;
use anyhow::Result;
use std::sync::Arc;
use tokio::task::JoinHandle;

pub struct Node {
    pub net: Arc<Net>,
    tasks: Vec<JoinHandle<()>>,
}

impl Node {
    pub async fn start(host: &Arc<Host>) -> Result<Self> {
        let cfg: Config = host.config.lock().clone();
        let net = Arc::new(Net::start(&cfg).await?);
        let mut tasks = vec![];
        if cfg.settings.hosting {
            tasks.push(tokio::spawn(host.clone().serve(net.clone())));
            if cfg.settings.discoverable {
                let b = Beacon {
                    mlvshare: 1,
                    key: net.endpoint.id().to_string(),
                    name: cfg.settings.device_name.clone(),
                    address: cfg.address.clone(),
                    port: net.port(),
                };
                tasks.push(tokio::spawn(async move {
                    if let Err(e) = discovery::answer(move || Some(b.clone())).await {
                        tracing::warn!("not visible on the local network: {e:#}");
                    }
                }));
            }
        }
        Ok(Self { net, tasks })
    }

    /// Ends every session and frees the ports.
    pub async fn stop(self) {
        for t in &self.tasks {
            t.abort();
        }
        self.net.endpoint.close().await;
    }
}
