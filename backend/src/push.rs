//! Web Push to the devices that opted in (phones, and browsers). `notifier.rs`
//! decides when a session needs the user and what is sent again later; this
//! module owns the VAPID key pair and the devices, delivers to each of them, and
//! leaves a service alone for as long as it refuses notifications.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::{
    alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
    Engine as _,
};
use serde::{Deserialize, Serialize};
use web_push_native::{
    jwt_simple::algorithms::{ECDSAP256PublicKeyLike, ES256KeyPair},
    p256::PublicKey,
    Auth, WebPushBuilder,
};

use crate::outbox::ahead;

// Browsers hand out unpadded base64url keys; tolerate padded ones too.
const B64URL: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

const VAPID_SUBJECT: &str = "https://github.com/otezz/mandor";
// Apple rejects VAPID tokens valid for much longer than an hour, and a
// "needs input" alert that arrives later than that is stale anyway.
const PUSH_TTL: Duration = Duration::from_secs(60 * 60);

const MINUTE: u64 = 60_000;
const DAY: u64 = 24 * 60 * MINUTE;
/// How long a service that doesn't say is left alone at first, and at most.
const FIRST_PAUSE: u64 = MINUTE;
const LONGEST_GUESS: u64 = 60 * MINUTE;
/// One that names a longer time is tried once a day all the same.
pub const LONGEST_PAUSE: u64 = DAY;
/// The user hears of a pause from this length on.
const WORTH_TELLING: u64 = 5 * MINUTE;
/// Devices register on each connection; that is saved this often at most.
const SEEN_EVERY: u64 = 10 * MINUTE;

/// `PushSubscription.toJSON()` from the browser, as-is.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Subscription {
    pub endpoint: String,
    pub keys: SubscriptionKeys,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SubscriptionKeys {
    pub p256dh: String,
    pub auth: String,
}

/// A subscription with what is known of its device. Times are in ms since 1970; entries from
/// before they were kept have none.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Device {
    #[serde(flatten)]
    subscription: Subscription,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    added: Option<u64>,
    /// When it last asked for notifications, which apps do on each connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seen: Option<u64>,
    /// When its service last took a notification for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sent: Option<u64>,
}

impl Device {
    fn endpoint(&self) -> &str {
        &self.subscription.endpoint
    }

    fn service(&self) -> Option<String> {
        service_of(self.endpoint())
    }
}

/// A push service that refused notifications.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
struct Service {
    until: u64,
    /// Refusals since it last took one.
    refusals: u32,
    /// When the user last heard of a pause.
    told: Option<u64>,
}

impl Service {
    /// The end of a running pause. One further away than any can be is from a clock that was wrong.
    fn paused_until(&self, now: u64) -> Option<u64> {
        ahead(self.until, now, LONGEST_PAUSE).then_some(self.until)
    }

    /// Starts a pause. `wait` is what the service asked for.
    fn refuse(&mut self, wait: Option<u64>, now: u64) {
        let guess = |n: u32| (FIRST_PAUSE << n.min(10)).min(LONGEST_GUESS);
        // One that keeps refusing in spite of the times it names is asked less often too.
        let least = self.refusals.checked_sub(1).map_or(0, guess);
        let pause = wait.map_or_else(|| guess(self.refusals), |w| w.max(least));
        self.until = now + pause.min(LONGEST_PAUSE);
        self.refusals = self.refusals.saturating_add(1);
    }

    /// Whether the user is to hear of the pause that just started.
    fn tell(&mut self, now: u64) -> bool {
        let long = self.until >= now + WORTH_TELLING;
        let due = long && self.told.is_none_or(|t| t > now || now - t >= DAY);
        if due {
            self.told = Some(now);
        }
        due
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PushFile {
    #[serde(default)]
    vapid_private: String,
    #[serde(default)]
    subscriptions: Vec<Device>,
    /// By name, those that refused lately.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    services: BTreeMap<String, Service>,
}

/// A device as clients may see it: its endpoint lets anybody send to it, so that stays here.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    id: String,
    name: Option<String>,
    service: String,
    added: Option<u64>,
    seen: Option<u64>,
    sent: Option<u64>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Paused {
    service: String,
    until: u64,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Overview {
    devices: Vec<Listed>,
    paused: Vec<Paused>,
}

/// What came of one delivery.
#[derive(Debug, Default, PartialEq)]
pub struct Report {
    /// The endpoints that didn't get it as their service refuses, and until when.
    pub refused: Vec<(String, u64)>,
    /// Services that the user should hear about, and how long they refuse.
    pub tell: Vec<(String, Duration)>,
}

enum Outcome {
    Taken,
    Gone,
    Refused(Option<u64>),
    Failed,
}

/// The host, with its port when that is an unusual one.
fn service_of(endpoint: &str) -> Option<String> {
    let url = url::Url::parse(endpoint).ok()?;
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

fn id_of(endpoint: &str) -> String {
    let mut hasher = DefaultHasher::new();
    endpoint.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// What the log calls it.
fn label(endpoint: &str) -> String {
    let service = service_of(endpoint).unwrap_or_else(|| "no address".into());
    format!("{service} ({})", &id_of(endpoint)[..8])
}

/// The ms to wait by a `Retry-After`, which is in seconds or a date.
fn retry_after(value: &str, now: u64) -> Option<u64> {
    use time::{format_description::well_known::Rfc2822, OffsetDateTime};
    let value = value.trim();
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        let seconds = value.parse::<u64>().unwrap_or(u64::MAX);
        return Some(seconds.saturating_mul(1000)).filter(|w| *w > 0);
    }
    let at = OffsetDateTime::parse(value, &Rfc2822).ok()?;
    let at = u64::try_from(at.unix_timestamp()).ok()? * 1000;
    at.checked_sub(now).filter(|w| *w > 0)
}

type Clock = Box<dyn Fn() -> u64 + Send + Sync>;

pub struct Pushes {
    file: Option<PathBuf>,
    clock: Clock,
    /// Held while the file is read or written, never while something is sent.
    disk: Mutex<()>,
    /// One request at a time to each service, so that none follows a refusal.
    lines: Mutex<BTreeMap<String, Arc<Mutex<()>>>>,
}

impl Default for Pushes {
    fn default() -> Self {
        // A test must not find the user's own devices.
        let folder = crate::store::store_dir().filter(|_| !cfg!(test));
        Self::new(
            folder.map(|d| d.join("push.json")),
            Box::new(crate::client_api::now_ms),
        )
    }
}

fn save(path: &Path, file: &PushFile) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(file).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    write_private(&tmp, &bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

// Holds the VAPID private key, so owner-only like the uploads.
fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)?.write_all(bytes)
}

fn stored_key_pair(encoded: &str) -> Option<ES256KeyPair> {
    let bytes = B64URL.decode(encoded).ok()?;
    // from_bytes panics, rather than erring, on anything but a 32-byte scalar.
    if bytes.len() != 32 {
        return None;
    }
    ES256KeyPair::from_bytes(&bytes).ok()
}

fn public_key_of(kp: &ES256KeyPair) -> String {
    B64URL.encode(kp.public_key().public_key().to_bytes_uncompressed())
}

fn build_request(
    sub: &Subscription,
    kp: &ES256KeyPair,
    payload: &[u8],
) -> Result<http::Request<Vec<u8>>, String> {
    let endpoint = sub.endpoint.parse().map_err(|e| format!("{e}"))?;
    let ua_public = B64URL
        .decode(&sub.keys.p256dh)
        .ok()
        .and_then(|b| PublicKey::from_sec1_bytes(&b).ok())
        .ok_or("bad p256dh key")?;
    let auth = B64URL
        .decode(&sub.keys.auth)
        .ok()
        .filter(|b| b.len() == 16)
        .ok_or("bad auth secret")?;
    let mut req = WebPushBuilder::new(endpoint, ua_public, Auth::clone_from_slice(&auth))
        .with_valid_duration(PUSH_TTL)
        .with_vapid(kp, VAPID_SUBJECT)
        .build(payload.to_vec())
        .map_err(|e| format!("{e}"))?;
    req.headers_mut()
        .insert("Urgency", http::HeaderValue::from_static("high"));
    Ok(req)
}

/// 404/410 mean the browser dropped the subscription (app removed, permission
/// revoked); those are pruned rather than retried forever.
fn is_gone(status: u16) -> bool {
    status == 404 || status == 410
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .into()
}

impl Pushes {
    fn new(file: Option<PathBuf>, clock: Clock) -> Self {
        Self {
            file,
            clock,
            disk: Mutex::default(),
            lines: Mutex::default(),
        }
    }

    pub fn now(&self) -> u64 {
        (self.clock)()
    }

    /// `work` on what is saved. It returns whether there is something to save.
    fn with_file<T>(&self, work: impl FnOnce(&mut PushFile) -> (T, bool)) -> Result<T, String> {
        let _guard = self.disk.lock().map_err(|e| e.to_string())?;
        let path = self.file.as_ref().ok_or("no data directory available")?;
        let read = std::fs::read(path).ok();
        let mut file = read
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let (found, changed) = work(&mut file);
        if changed {
            save(path, &file)?;
        }
        Ok(found)
    }

    fn key_pair(&self) -> Result<ES256KeyPair, String> {
        self.with_file(|file| match stored_key_pair(&file.vapid_private) {
            Some(kp) => (kp, false),
            None => {
                let kp = ES256KeyPair::generate();
                file.vapid_private = B64URL.encode(kp.to_bytes());
                (kp, true)
            }
        })
    }

    /// The VAPID public key a browser needs for `pushManager.subscribe`. Created on
    /// first use and kept, since rotating it invalidates every subscription.
    pub fn public_key(&self) -> Result<String, String> {
        Ok(public_key_of(&self.key_pair()?))
    }

    /// Devices do this on each connection, in case they were forgotten.
    pub fn subscribe(
        &self,
        subscription: Subscription,
        name: Option<String>,
    ) -> Result<(), String> {
        let now = self.now();
        let name = name.map(|n| n.trim().chars().take(60).collect::<String>());
        let name = name.filter(|n| !n.is_empty());
        self.with_file(|file| {
            let all = &mut file.subscriptions;
            match all
                .iter_mut()
                .find(|d| d.endpoint() == subscription.endpoint)
            {
                Some(known) => {
                    let before = known.clone();
                    known.subscription = subscription;
                    known.name = name.or(known.name.take());
                    if !known.seen.is_some_and(|s| s <= now && now - s < SEEN_EVERY) {
                        known.seen = Some(now);
                    }
                    ((), *known != before)
                }
                None => {
                    all.push(Device {
                        subscription,
                        name,
                        added: Some(now),
                        seen: Some(now),
                        sent: None,
                    });
                    ((), true)
                }
            }
        })
    }

    pub fn unsubscribe(&self, endpoint: &str) -> Result<(), String> {
        self.with_file(|file| {
            let before = file.subscriptions.len();
            file.subscriptions.retain(|d| d.endpoint() != endpoint);
            ((), file.subscriptions.len() != before)
        })
    }

    /// The endpoint of a device, by its id in the overview.
    pub fn endpoint(&self, id: &str) -> Result<Option<String>, String> {
        self.with_file(|file| {
            let mut all = file.subscriptions.iter().map(Device::endpoint);
            (all.find(|e| id_of(e) == id).map(str::to_owned), false)
        })
    }

    pub fn overview(&self) -> Result<Overview, String> {
        let now = self.now();
        self.with_file(|file| {
            let devices = file.subscriptions.iter().map(|d| Listed {
                id: id_of(d.endpoint()),
                name: d.name.clone(),
                service: d.service().unwrap_or_default(),
                added: d.added,
                seen: d.seen,
                sent: d.sent,
            });
            let used = |name: &String| {
                let mut of = file.subscriptions.iter().filter_map(Device::service);
                of.any(|s| s == *name)
            };
            let paused = file.services.iter().filter(|(name, _)| used(name));
            let paused = paused.filter_map(|(name, s)| {
                Some(Paused {
                    service: name.clone(),
                    until: s.paused_until(now)?,
                })
            });
            let overview = Overview {
                devices: devices.collect(),
                paused: paused.collect(),
            };
            (overview, false)
        })
    }

    /// Delivers to all devices, or to those with the endpoints in `only`. Blocks on the network;
    /// a slow service doesn't hold up another.
    pub fn send(&self, payload: &[u8], only: Option<&[String]>) -> Result<Report, String> {
        let wanted = |d: &Device| only.is_none_or(|o| o.iter().any(|e| e == d.endpoint()));
        let devices: Vec<Device> = self.with_file(|file| {
            let all = file.subscriptions.iter().filter(|d| wanted(d));
            (all.cloned().collect(), false)
        })?;
        if devices.is_empty() {
            return Ok(Report::default());
        }
        let kp = self.key_pair()?;
        let mut services: BTreeMap<String, Vec<Subscription>> = BTreeMap::new();
        for device in devices {
            let service = device.service().unwrap_or_default();
            services
                .entry(service)
                .or_default()
                .push(device.subscription);
        }
        let (kp, mut report) = (&kp, Report::default());
        std::thread::scope(|scope| {
            let sending: Vec<_> = services
                .iter()
                .map(|(service, to)| scope.spawn(move || self.deliver(service, to, kp, payload)))
                .collect();
            for sent in sending {
                match sent.join() {
                    Ok(Ok(one)) => {
                        report.refused.extend(one.refused);
                        report.tell.extend(one.tell);
                    }
                    Ok(Err(e)) => eprintln!("[mandor] push: {e}"),
                    Err(_) => eprintln!("[mandor] push: a delivery broke off"),
                }
            }
        });
        Ok(report)
    }

    /// To the devices of one service, until it refuses.
    fn deliver(
        &self,
        service: &str,
        to: &[Subscription],
        kp: &ES256KeyPair,
        payload: &[u8],
    ) -> Result<Report, String> {
        let line = {
            let mut lines = self.lines.lock().map_err(|e| e.to_string())?;
            lines.entry(service.to_owned()).or_default().clone()
        };
        let _turn = line.lock().map_err(|e| e.to_string())?;
        let (agent, mut report) = (agent(), Report::default());
        for sub in to {
            let paused = self.with_file(|file| {
                let service = file.services.get(service);
                (service.and_then(|s| s.paused_until(self.now())), false)
            })?;
            let until = match paused {
                Some(until) => Some(until),
                None => {
                    let outcome = self.request(&agent, sub, kp, payload);
                    self.note(service, sub, outcome, &mut report)?
                }
            };
            report
                .refused
                .extend(until.map(|until| (sub.endpoint.clone(), until)));
        }
        Ok(report)
    }

    fn request(
        &self,
        agent: &ureq::Agent,
        sub: &Subscription,
        kp: &ES256KeyPair,
        payload: &[u8],
    ) -> Outcome {
        let label = label(&sub.endpoint);
        let req = match build_request(sub, kp, payload) {
            Ok(req) => req,
            Err(e) => {
                eprintln!("[mandor] push: dropping malformed subscription {label}: {e}");
                return Outcome::Gone;
            }
        };
        let res = match agent.run(req) {
            Ok(res) => res,
            Err(e) => {
                // Some of its errors quote the address.
                let why = e.to_string().replace(&sub.endpoint, "the address");
                eprintln!("[mandor] push: {label}: {why}");
                return Outcome::Failed;
            }
        };
        let status = res.status();
        if status.is_success() {
            return Outcome::Taken;
        }
        eprintln!("[mandor] push: {status} from {label}");
        match status.as_u16() {
            gone if is_gone(gone) => Outcome::Gone,
            429 => {
                let wait = res.headers().get("Retry-After");
                let wait = wait.and_then(|v| v.to_str().ok());
                Outcome::Refused(wait.and_then(|v| retry_after(v, self.now())))
            }
            _ => Outcome::Failed,
        }
    }

    /// Saves what came of a request. Returns until when the service refuses, if it does.
    fn note(
        &self,
        service: &str,
        sub: &Subscription,
        outcome: Outcome,
        report: &mut Report,
    ) -> Result<Option<u64>, String> {
        let now = self.now();
        self.with_file(|file| match outcome {
            Outcome::Failed => (None, false),
            Outcome::Gone => {
                file.subscriptions.retain(|d| d.endpoint() != sub.endpoint);
                (None, true)
            }
            Outcome::Taken => {
                let mut all = file.subscriptions.iter_mut();
                if let Some(device) = all.find(|d| d.endpoint() == sub.endpoint) {
                    device.sent = Some(now);
                }
                if let Some(s) = file.services.get_mut(service) {
                    (s.until, s.refusals) = (0, 0);
                }
                (None, true)
            }
            Outcome::Refused(wait) => {
                let s = file.services.entry(service.to_owned()).or_default();
                s.refuse(wait, now);
                if s.tell(now) {
                    let wait = Duration::from_millis(s.until - now);
                    report.tell.push((service.to_owned(), wait));
                }
                (Some(s.until), true)
            }
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn requests_are_encrypted_signed_and_urgent() {
        // A real browser-side key pair, so the encryption step actually runs.
        let ua = ES256KeyPair::generate();
        let sub = Subscription {
            endpoint: "https://push.example.com/send/abc".into(),
            keys: SubscriptionKeys {
                p256dh: B64URL.encode(ua.public_key().public_key().to_bytes_uncompressed()),
                auth: B64URL.encode([7u8; 16]),
            },
        };
        let kp = ES256KeyPair::generate();
        let req = build_request(&sub, &kp, b"{\"title\":\"t\"}").unwrap();
        let h = req.headers();
        assert_eq!(req.uri(), "https://push.example.com/send/abc");
        assert_eq!(h["Content-Encoding"], "aes128gcm");
        assert_eq!(h["Urgency"], "high");
        assert_eq!(h["TTL"], "3600");
        let auth = h["Authorization"].to_str().unwrap();
        assert!(auth.starts_with("vapid t="));
        assert!(auth.ends_with(&format!("k={}", public_key_of(&kp))));
        assert!(!req.body().windows(5).any(|w| w == b"title"));
    }

    /// A fake push service on loopback. It gives the answers in turn and hands over each request's
    /// path and body.
    pub(crate) struct Fake {
        pub base: String,
        pub got: std::sync::mpsc::Receiver<(String, Vec<u8>)>,
    }

    pub(crate) const TAKEN: &str = "201 Created";

    pub(crate) fn fake(answers: &[&str]) -> Fake {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (tx, got) = std::sync::mpsc::channel();
        let answers: Vec<String> = answers.iter().map(|a| a.to_string()).collect();
        std::thread::spawn(move || {
            for answer in answers {
                let mut stream = listener.accept().unwrap().0;
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let path = line.split(' ').nth(1).unwrap().to_owned();
                let mut len = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; len];
                reader.read_exact(&mut body).unwrap();
                let end = "content-length: 0\r\nconnection: close\r\n\r\n";
                // Before the answer, after which the test looks.
                let _ = tx.send((path, body));
                write!(stream, "HTTP/1.1 {answer}\r\n{end}").unwrap();
            }
        });
        Fake { base, got }
    }

    impl Fake {
        /// The paths asked for since the last time.
        pub fn paths(&self) -> Vec<String> {
            self.got.try_iter().map(|(path, _)| path).collect()
        }
    }

    const SECRET: [u8; 32] = [7; 32];
    const AUTH: [u8; 16] = [9; 16];
    pub(crate) const T: u64 = 1_800_000_000_000;

    pub(crate) fn device(endpoint: String) -> Subscription {
        use web_push_native::p256::{elliptic_curve::sec1::ToEncodedPoint, SecretKey};
        let public = SecretKey::from_slice(&SECRET).unwrap().public_key();
        Subscription {
            endpoint,
            keys: SubscriptionKeys {
                p256dh: B64URL.encode(public.to_encoded_point(false).as_bytes()),
                auth: B64URL.encode(AUTH),
            },
        }
    }

    pub(crate) fn read(body: Vec<u8>) -> serde_json::Value {
        let secret = web_push_native::p256::SecretKey::from_slice(&SECRET).unwrap();
        let plain = web_push_native::decrypt(body, &secret, &Auth::clone_from_slice(&AUTH));
        serde_json::from_slice(&plain.unwrap()).unwrap()
    }

    /// With a file and a clock of its own.
    pub(crate) fn pushes(name: &str) -> (Pushes, Arc<std::sync::atomic::AtomicU64>) {
        static LAST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let number = LAST.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let name = format!("mandor-push-{name}-{}-{number}.json", std::process::id());
        let file = std::env::temp_dir().join(name);
        let _ = std::fs::remove_file(&file);
        let time = Arc::new(std::sync::atomic::AtomicU64::new(T));
        let clock = time.clone();
        let clock = Box::new(move || clock.load(std::sync::atomic::Ordering::SeqCst));
        (Pushes::new(Some(file), clock), time)
    }

    impl Drop for Pushes {
        fn drop(&mut self) {
            if let Some(file) = &self.file {
                let _ = std::fs::remove_file(file);
            }
        }
    }

    fn set(time: &std::sync::atomic::AtomicU64, to: u64) {
        time.store(to, std::sync::atomic::Ordering::SeqCst);
    }

    fn listed(p: &Pushes) -> serde_json::Value {
        serde_json::to_value(p.overview().unwrap()).unwrap()
    }

    const TEXT: &[u8] = b"{\"title\":\"hi\"}";

    #[test]
    fn delivers_decryptable_payloads_and_prunes_gone_subscriptions() {
        let (p, _) = pushes("gone");
        let service = fake(&[TAKEN, "410 Gone"]);
        for path in ["alive", "gone"] {
            let to = device(format!("{}/{path}", service.base));
            p.subscribe(to, None).unwrap();
        }
        assert_eq!(p.send(TEXT, None).unwrap(), Report::default());
        for (_, body) in service.got.try_iter() {
            assert_eq!(read(body)["title"], "hi");
        }
        let left = listed(&p);
        assert_eq!(left["devices"].as_array().unwrap().len(), 1);
        assert_eq!(left["devices"][0]["sent"], T);
    }

    #[test]
    fn a_refusing_service_is_left_alone_and_another_isnt() {
        let (p, time) = pushes("refusing");
        let no = fake(&["429 Too Many Requests\r\nRetry-After: 600", TAKEN, TAKEN]);
        let yes = fake(&[TAKEN, TAKEN]);
        let at = |f: &Fake, path: &str| format!("{}/{path}", f.base);
        for to in [at(&no, "a"), at(&no, "b"), at(&yes, "c")] {
            p.subscribe(device(to), None).unwrap();
        }
        let refused = vec![(at(&no, "a"), T + 600_000), (at(&no, "b"), T + 600_000)];
        let first = p.send(TEXT, None).unwrap();
        assert_eq!(first.refused, refused);
        assert_eq!(first.tell.len(), 1);
        assert_eq!(no.paths(), ["/a"], "one refusal speaks for the service");
        set(&time, T + 599_999);
        let second = p.send(TEXT, None).unwrap();
        assert_eq!((second.refused, second.tell), (refused, vec![]));
        assert!(no.paths().is_empty());
        assert_eq!(yes.paths(), ["/c", "/c"]);
        assert_eq!(listed(&p)["paused"][0]["until"], T + 600_000);

        set(&time, T + 600_000);
        let only = [at(&no, "a"), at(&no, "b")];
        assert_eq!(p.send(TEXT, Some(&only)).unwrap(), Report::default());
        assert_eq!(no.paths(), ["/a", "/b"]);
        assert!(yes.paths().is_empty(), "it has it already");
        assert_eq!(listed(&p)["paused"], serde_json::json!([]));
    }

    #[test]
    fn a_slow_service_holds_nothing_else_up() {
        let (p, _) = pushes("slow");
        let slow = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let quick = fake(&[TAKEN]);
        let to = format!("http://{}/s", slow.local_addr().unwrap());
        p.subscribe(device(to), None).unwrap();
        p.subscribe(device(format!("{}/q", quick.base)), None)
            .unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| p.send(TEXT, None).unwrap());
            let asked = slow.accept().unwrap();
            let wait = Duration::from_secs(5);
            assert_eq!(quick.got.recv_timeout(wait).unwrap().0, "/q");
            p.subscribe(device("https://push.example/new".into()), None)
                .unwrap();
            drop(asked);
            drop(slow);
        });
        assert_eq!(listed(&p)["devices"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn a_pause_without_an_end_grows_up_to_a_limit() {
        let mut s = Service::default();
        let mut pauses = Vec::new();
        for _ in 0..8 {
            s.refuse(None, T);
            pauses.push((s.until - T) / MINUTE);
        }
        assert_eq!(pauses, [1, 2, 4, 8, 16, 32, 60, 60]);
    }

    #[test]
    fn a_pause_is_as_long_as_the_service_says() {
        let pause = |refusals, wait| {
            let mut s = Service {
                refusals,
                ..Service::default()
            };
            s.refuse(Some(wait), T);
            s.until - T
        };
        assert_eq!(pause(0, 2000), 2000);
        assert_eq!(pause(2, 2000), 2 * MINUTE, "it said so twice for nothing");
        assert_eq!(pause(2, 5 * DAY), DAY);
        assert_eq!(pause(0, u64::MAX), DAY);
    }

    #[test]
    fn a_pause_further_off_than_any_can_be_isnt_one() {
        let s = Service {
            until: T + DAY,
            ..Service::default()
        };
        assert_eq!(s.paused_until(T), Some(T + DAY));
        assert_eq!(s.paused_until(T - 1), None, "the clock was set back");
        assert_eq!(s.paused_until(T + DAY), None);
    }

    #[test]
    fn the_user_hears_of_long_pauses_once_a_day() {
        let mut s = Service::default();
        let mut told = |wait, now| {
            s.refusals = 0;
            s.refuse(Some(wait), now);
            s.tell(now)
        };
        assert!(!told(WORTH_TELLING - 1, T));
        assert!(told(WORTH_TELLING, T));
        assert!(!told(WORTH_TELLING, T + DAY - 1));
        assert!(told(WORTH_TELLING, T + DAY));
    }

    #[test]
    fn a_retry_after_is_seconds_or_a_date() {
        // Friday, 15 January 2027, 08:00:00.
        assert_eq!(retry_after(" 120 ", T), Some(120_000));
        let date = |v| retry_after(v, T);
        assert_eq!(date("Fri, 15 Jan 2027 08:05:00 GMT"), Some(5 * MINUTE));
        assert_eq!(date("Fri, 15 Jan 2027 07:00:00 GMT"), None, "it is over");
        for nonsense in ["", "soon", "-5", "0", "1.5", "Fri, 99 Jan"] {
            assert_eq!(date(nonsense), None, "{nonsense}");
        }
        assert!(date("99999999999999999999999").is_some_and(|w| w > DAY));
    }

    #[test]
    fn a_file_from_before_still_loads() {
        let (p, _) = pushes("before");
        let old = device("https://push.example/secret-topic".into());
        let kp = ES256KeyPair::generate();
        let file = serde_json::json!({
            "vapidPrivate": B64URL.encode(kp.to_bytes()), "subscriptions": [old],
        });
        std::fs::write(p.file.as_ref().unwrap(), file.to_string()).unwrap();
        assert_eq!(p.public_key().unwrap(), public_key_of(&kp));
        let all = listed(&p);
        let id = all["devices"][0]["id"].as_str().unwrap().to_owned();
        assert_eq!(
            all["devices"],
            serde_json::json!([{ "id": id, "name": null, "service": "push.example",
                "added": null, "seen": null, "sent": null }])
        );
        assert!(!all.to_string().contains("secret-topic"));
        assert_eq!(p.endpoint(&id).unwrap(), Some(old.endpoint.clone()));
        p.unsubscribe(&old.endpoint).unwrap();
        assert_eq!(listed(&p)["devices"], serde_json::json!([]));
        assert_eq!(p.public_key().unwrap(), public_key_of(&kp));
    }

    #[test]
    fn registering_again_keeps_what_is_known_and_seldom_writes() {
        let (p, time) = pushes("again");
        let service = fake(&[TAKEN]);
        let to = device(format!("{}/a", service.base));
        p.subscribe(to.clone(), Some(" Phone ".into())).unwrap();
        p.send(TEXT, None).unwrap();
        let file = p.file.clone().unwrap();
        // Written in another way, so that a new write shows.
        let content: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        std::fs::write(&file, content.to_string()).unwrap();
        set(&time, T + SEEN_EVERY - 1);
        p.subscribe(to.clone(), Some("Phone".into())).unwrap();
        p.subscribe(to.clone(), None).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), content.to_string());
        set(&time, T + SEEN_EVERY);
        p.subscribe(to, None).unwrap();
        let all = listed(&p);
        let device = &all["devices"][0];
        assert_eq!(device["name"], "Phone");
        assert_eq!((&device["added"], &device["sent"]), (&T.into(), &T.into()));
        assert_eq!(device["seen"], T + SEEN_EVERY);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_pause_shows_while_the_service_has_a_device() {
        let (p, _) = pushes("last");
        let service = fake(&["429 No"]);
        let to = device(format!("{}/a", service.base));
        p.subscribe(to.clone(), None).unwrap();
        p.send(TEXT, None).unwrap();
        assert_eq!(listed(&p)["paused"][0]["until"], T + FIRST_PAUSE);
        p.unsubscribe(&to.endpoint).unwrap();
        assert_eq!(listed(&p)["paused"], serde_json::json!([]));
    }

    #[test]
    fn the_log_doesnt_tell_where_to_send() {
        let label = label("https://push.example/up-topic?token=abc");
        assert!(label.starts_with("push.example ("), "{label}");
        assert!(!label.contains("topic") && !label.contains("abc"));
    }

    // Network: run with --ignored to confirm TLS and VAPID reach Apple's push
    // service, which rejects the made-up device token with a 4xx.
    #[test]
    #[ignore]
    fn reaches_apple_push_service() {
        use web_push_native::p256::{elliptic_curve::sec1::ToEncodedPoint, SecretKey};
        let ua_secret = SecretKey::from_slice(&[7u8; 32]).unwrap();
        let sub = Subscription {
            endpoint: "https://web.push.apple.com/QGd0aW5nLWEtdGVzdA".into(),
            keys: SubscriptionKeys {
                p256dh: B64URL.encode(ua_secret.public_key().to_encoded_point(false).as_bytes()),
                auth: B64URL.encode([9u8; 16]),
            },
        };
        let req = build_request(&sub, &ES256KeyPair::generate(), b"x").unwrap();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let res = agent.run(req).expect("TLS connection to Apple failed");
        let status = res.status().as_u16();
        eprintln!("apple status {status}");
        assert!((400..500).contains(&status));
    }

    #[test]
    fn rejects_malformed_keys() {
        let kp = ES256KeyPair::generate();
        let sub = Subscription {
            endpoint: "https://push.example.com/x".into(),
            keys: SubscriptionKeys {
                p256dh: "not-a-key".into(),
                auth: B64URL.encode([1u8; 16]),
            },
        };
        assert!(build_request(&sub, &kp, b"x").is_err());
    }

    #[test]
    fn stored_key_round_trips_and_bad_ones_are_ignored() {
        let kp = ES256KeyPair::generate();
        let stored = stored_key_pair(&B64URL.encode(kp.to_bytes())).unwrap();
        assert_eq!(public_key_of(&stored), public_key_of(&kp));
        for bad in ["", "AQ", "not base64!", &B64URL.encode([1u8; 33])] {
            assert!(stored_key_pair(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn padded_and_unpadded_keys_both_decode() {
        assert_eq!(B64URL.decode("AQ==").unwrap(), vec![1]);
        assert_eq!(B64URL.decode("AQ").unwrap(), vec![1]);
    }

    #[test]
    fn only_404_and_410_prune() {
        assert!(is_gone(404) && is_gone(410));
        assert!(!is_gone(201) && !is_gone(429) && !is_gone(500));
    }
}
