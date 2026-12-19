//! Single owner for the prototype call. Each attempt has its own watch channel,
//! so late callbacks from a previous call cannot overwrite a new snapshot.
mod contracts;
mod trial;
use anyhow::{bail, ensure, Context, Result};
pub use contracts::*;
pub use libwebrtc::video_frame::BoxVideoFrame;
use std::net::Ipv4Addr;
use talkin_network::{host, interfaces, join, Signal};
use talkin_platform::{microphone, Capture};
use talkin_rtc::Peer;
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
    time::{interval, timeout, Duration, Instant},
};
pub use trial::Trial;

pub enum Control {
    Leave,
    Mute(bool),
    Share(Option<u64>),
}

struct Call {
    state: watch::Receiver<Snapshot>,
    commands: mpsc::Sender<Control>,
    task: JoinHandle<()>,
}
impl Drop for Call {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Default)]
pub struct Session {
    networks: Vec<talkin_network::Interface>,
    call: Option<Call>,
    trial: Trial,
}

impl Session {
    pub fn networks(&mut self) -> Result<Vec<Interface>> {
        self.networks = interfaces()?;
        Ok(self
            .networks
            .iter()
            .map(|n| Interface {
                name: n.name.clone(),
                ip: n.ip.to_string(),
                prefix: n.prefix,
            })
            .collect())
    }

    pub fn snapshot(&self) -> Snapshot {
        let mut snapshot = self
            .call
            .as_ref()
            .map(|c| c.state.borrow().clone())
            .unwrap_or_default();
        snapshot.samples = self.trial.len();
        snapshot
    }

    pub fn trial(&self) -> Trial {
        self.trial.clone()
    }

    pub fn connect(
        &mut self,
        local: Ipv4Addr,
        remote: Option<Ipv4Addr>,
        ptime: u16,
        consent: bool,
        render: impl Fn(BoxVideoFrame) + Send + Sync + 'static,
    ) -> Result<()> {
        ensure!(consent, "Approve this network before joining");
        ensure!(matches!(ptime, 10 | 20), "Select 10 or 20 ms");
        ensure!(
            matches!(self.snapshot().status, Status::Idle | Status::Error),
            "Leave the current session first"
        );
        let selected = self
            .networks
            .iter()
            .find(|n| n.ip == local)
            .context("Refresh the network list")?;
        ensure!(
            interfaces()?.contains(selected),
            "Network changed. Refresh and approve the new network."
        );
        let approved = selected.clone();
        let initial = Snapshot {
            status: if remote.is_some() {
                Status::Connecting
            } else {
                Status::Listening
            },
            remote: remote.map(|ip| ip.to_string()),
            ..Default::default()
        };
        let (updates, state) = watch::channel(initial);
        let (commands, rx) = mpsc::channel(8);
        self.trial = Trial::default();
        let trial = self.trial();
        let task = tokio::spawn(async move {
            let result = run(approved, remote, ptime, render, rx, &updates, trial).await;
            updates.send_replace(match result {
                Ok(()) => Snapshot::default(),
                Err(error) => Snapshot {
                    status: Status::Error,
                    error: Some(error.to_string()),
                    ..Default::default()
                },
            });
        });
        self.call = Some(Call {
            state,
            commands,
            task,
        });
        Ok(())
    }

    pub fn control(&self, action: Control) -> Result<()> {
        let call = self.call.as_ref().context("No active call")?;
        ensure!(
            call.state.borrow().status == Status::Connected,
            "Wait for the connection"
        );
        call.commands
            .try_send(action)
            .map_err(|_| anyhow::anyhow!("Call unavailable"))
    }

    pub async fn leave(&mut self) {
        if let Some(mut call) = self.call.take() {
            let connected = call.state.borrow().status == Status::Connected;
            if connected
                && call.commands.try_send(Control::Leave).is_ok()
                && timeout(Duration::from_millis(400), &mut call.task)
                    .await
                    .is_ok()
            {
                return;
            }
            call.task.abort();
            let _ = (&mut call.task).await;
        }
    }
}

async fn run(
    approved: talkin_network::Interface,
    remote: Option<Ipv4Addr>,
    ptime: u16,
    render: impl Fn(BoxVideoFrame) + Send + Sync + 'static,
    mut commands: mpsc::Receiver<Control>,
    updates: &watch::Sender<Snapshot>,
    trial: Trial,
) -> Result<()> {
    ensure!(
        tokio::task::spawn_blocking(microphone).await?,
        "Allow microphone access in system settings and retry"
    );
    let local = approved.ip;
    let mut link = match remote {
        Some(ip) => join(approved, ip).await?,
        None => host(approved).await?,
    };
    updates.send_modify(|s| {
        s.remote = Some(link.remote.to_string());
        s.status = Status::Connecting;
    });
    let peer = Peer::new(link.tx.clone(), ptime, render)?;
    let limit = Duration::from_secs(15);
    let began = Instant::now();
    if remote.is_none() {
        timeout(limit, peer.offer()).await??;
    }
    let mut tick = interval(Duration::from_millis(250));
    let mut stats = interval(Duration::from_secs(1));
    stats.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut capture: Option<Capture> = None;
    let mut starting = None;
    let mut negotiated = false;
    loop {
        tokio::select! {
            _ = tick.tick() => {
                match peer.state() {
                    "connected" => {
                        updates.send_if_modified(|s| {
                            let changed=s.status!=Status::Connected;
                            s.status=Status::Connected;
                            changed
                        });
                    }
                    "connecting" if began.elapsed() < limit => {},
                    _ => bail!("Media connection lost or timed out. Check UDP access and retry."),
                }
                if capture.as_ref().is_some_and(|c| !c.running()) {
                    capture=None;
                    peer.sharing(false);
                    link.tx.try_send(Signal::Sharing(false))?;
                    updates.send_modify(|s| {
                        s.sharing=false;
                        s.error=Some("Capture stopped. Check the display and retry.".into());
                    });
                }
            },
            _ = stats.tick(), if peer.state()=="connected" => {
                if let Ok(Ok(report)) = timeout(Duration::from_millis(500),peer.stats()).await {
                    updates.send_modify(|s| s.stats = summary(&report,ptime,s.sharing,s.receiving));
                    trial.record(began.elapsed(), ptime, &updates.borrow(), report);
                }
            }
            inbound = link.rx.recv() => match inbound.context("Signaling ended. Check the LAN and reconnect.")? {
                Signal::Bye => return Ok(()),
                Signal::Sharing(active) => {
                    ensure!(negotiated, "Unexpected share notification");
                    if active && (starting.is_some() || (capture.is_some() && local > link.remote)) {
                        starting=None;
                        capture=None;
                        peer.sharing(false);
                        link.tx.try_send(Signal::Sharing(false))?;
                        updates.send_modify(|s| { s.sharing = false; s.preparing = false; });
                    }
                    updates.send_modify(|s|s.receiving=active && capture.is_none() && starting.is_none());
                }
                msg => {
                    match &msg {
                        Signal::Offer(_) if remote.is_some() && !negotiated => negotiated=true,
                        Signal::Answer(_) if remote.is_none() && !negotiated => negotiated=true,
                        Signal::Ice{..} if negotiated => {},
                        _ => bail!("Unexpected signaling sequence"),
                    }
                    timeout(limit,peer.signal(msg)).await??;
                }
            },
            command = commands.recv() => match command.context("Session closed")? {
                Control::Leave => {
                    peer.mute(true);
                    peer.sharing(false);
                    drop(capture);
                    if link.tx.try_send(Signal::Bye).is_ok() {
                        link.tx.closed().await;
                    }
                    return Ok(());
                }
                Control::Mute(muted) => {
                    peer.mute(muted);
                    updates.send_modify(|s|s.muted=muted);
                },
                Control::Share(None) => {
                    starting=None;
                    capture=None;
                    peer.sharing(false);
                    link.tx.try_send(Signal::Sharing(false))?;
                    updates.send_modify(|s| { s.sharing = false; s.preparing = false; });
                },
                Control::Share(Some(id)) => {
                    if updates.borrow().receiving || starting.is_some() || capture.is_some() {
                        continue;
                    }
                    peer.sharing(true);
                    updates.send_modify(|s| { s.error = None; s.preparing = true; });
                    starting=Some(Box::pin(Capture::start(id,peer.source())));
                }
            },
            result = async { starting.as_mut().unwrap().await }, if starting.is_some() => {
                starting=None;
                match result {
                    Ok(stream) => {
                        capture=Some(stream);
                        link.tx.try_send(Signal::Sharing(true))?;
                        updates.send_modify(|s| { s.sharing = true; s.preparing = false; });
                    }
                    Err(error) => {
                        peer.sharing(false);
                        updates.send_modify(|s| { s.error = Some(error.to_string()); s.preparing = false; });
                    }
                }
            }
        }
    }
}

fn summary(stats: &serde_json::Value, ptime: u16, sharing: bool, receiving: bool) -> Vec<String> {
    let metric = |v: &serde_json::Value| {
        v.as_f64()
            .map(|n| format!("{n:.1}"))
            .unwrap_or_else(|| "–".into())
    };
    let audio = &stats["audioIn"];
    let mut lines = vec![format!(
        "Opus {ptime} ms requested · RTT {} ms · jitter {} ms · lost {}",
        metric(&stats["rttMs"]),
        metric(&audio["jitterMs"]),
        audio["lost"]
            .as_i64()
            .map(|v| v.to_string())
            .unwrap_or_else(|| "–".into())
    )];
    for (key, label, active) in [
        ("videoOut", "Sent", sharing),
        ("videoIn", "Received", receiving),
    ] {
        if !active {
            continue;
        }
        let v = &stats[key];
        if v["width"].as_u64().unwrap_or_default() == 0 {
            continue;
        }
        let implementation = v["implementation"].as_str().unwrap_or_default();
        let rate = v["bitrateBps"]
            .as_f64()
            .map(|n| format!("{:.2} Mb/s", n / 1e6))
            .unwrap_or_default();
        let time = v["encodeMs"]
            .as_f64()
            .map(|n| format!(" · {n:.1} ms encode"))
            .unwrap_or_default();
        lines.push(format!(
            "{label} {}×{} · {} fps · {} {implementation} {rate}{time}",
            v["width"],
            v["height"],
            metric(&v["fps"]),
            v["codec"].as_str().unwrap_or("–")
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn never_open_devices_or_sockets_without_approval() {
        let mut session = Session::default();
        for (consent, ptime) in [(false, 20), (true, 30), (true, 10)] {
            assert!(session
                .connect(Ipv4Addr::LOCALHOST, None, ptime, consent, drop)
                .is_err());
        }
        assert!(session.control(Control::Mute(true)).is_err());
        session.leave().await;
        assert_eq!(session.snapshot().status, Status::Idle);
    }

    #[test]
    fn report_missing_counters_without_claiming_zero_latency() {
        let report = summary(
            &serde_json::json!({"videoOut":{"width":1280,"height":720,"fps":60,"bitrateBps":5100000}}),
            10,
            true,
            false,
        );
        assert!(report[0].contains("RTT –"));
        assert!(report[1].contains("5.10 Mb/s"));
    }
}
