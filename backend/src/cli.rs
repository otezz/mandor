//! What `mandor` does by its arguments.

use std::io::IsTerminal;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

mod new;

use crate::older;
use crate::service;
use crate::store::{self, RemoteConfig};

const HELP: &str = "\
Mandor runs claude sessions in the background, for its window, a browser and phones.

mandor                    Open the window, starting Mandor if it isn't running
mandor start              Start it in the background, without the window
mandor serve              Run it here, until Ctrl+C
    --port <port>         ... at another port, also from now on
    --lan                 ... for the local network too, also from now on
mandor new                Start a session in this folder, and print its id. Its first message
                          comes from standard input
    --prompt <text>       ... or from here
    --cwd <folder>        ... in another folder
    --name <name>         ... with a name
    --group <name>        ... in a group, instead of the one that has the folder
    --worktree            ... in a git worktree of its own
    --model <model>       ... with another model than the group's
    --json                ... and print all of it
mandor status             Whether it is running, its address, and a QR code for a phone
mandor address <url>      Where a phone reaches it, such as a tunnel; \"none\" forgets it
mandor stop               Stop it, and every session's claude with it
mandor restart            The same, and start it again
    --when-idle           ... once that interrupts no session
mandor service on|off     Start it with the computer, or no longer
mandor --version
";

const WINDOW: &str = "mandor-native";
const STARTS_WITHIN: Duration = Duration::from_secs(15);

#[derive(Debug, PartialEq)]
enum Asked {
    Open,
    Start,
    Serve { port: Option<u16>, lan: bool },
    New(new::New),
    Status,
    Address(Option<String>),
    Stop,
    Restart { when_idle: bool },
    Service(bool),
    Version,
    Help,
}

fn asked(args: &[String]) -> Result<Asked, String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    Ok(match args[..] {
        [] => Asked::Open,
        ["start"] => Asked::Start,
        // `--headless` is from before there were commands.
        ["serve" | "--headless", ref rest @ ..] => serve_with(rest)?,
        ["new", ref rest @ ..] => Asked::New(new::New::read(rest)?),
        ["status"] => Asked::Status,
        ["address", "none"] => Asked::Address(None),
        ["address", url] => Asked::Address(Some(url.into())),
        ["stop"] => Asked::Stop,
        ["restart"] => Asked::Restart { when_idle: false },
        ["restart", "--when-idle"] => Asked::Restart { when_idle: true },
        ["service", "on"] => Asked::Service(true),
        ["service", "off"] => Asked::Service(false),
        ["--version" | "-V"] => Asked::Version,
        ["--help" | "-h" | "help"] => Asked::Help,
        _ => return Err(format!("mandor doesn't know \"{}\"", args.join(" "))),
    })
}

fn serve_with(mut args: &[&str]) -> Result<Asked, String> {
    let (mut port, mut lan) = (None, false);
    while let Some((first, rest)) = args.split_first() {
        args = rest;
        match *first {
            "--lan" => lan = true,
            "--port" => {
                let (number, rest) = args.split_first().ok_or("--port needs a number")?;
                port = Some(
                    number
                        .parse()
                        .map_err(|_| format!("not a port: {number}"))?,
                );
                args = rest;
            }
            other => return Err(format!("mandor serve doesn't know \"{other}\"")),
        }
    }
    Ok(Asked::Serve { port, lan })
}

pub fn run() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match asked(&args) {
        Ok(Asked::Open) => open(),
        Ok(Asked::Start) => start_and_wait(),
        Ok(Asked::Serve { port, lan }) => serve(port, lan),
        Ok(Asked::New(new)) => return new::run(new),
        Ok(Asked::Status) => status(),
        Ok(Asked::Address(url)) => set_address(url),
        Ok(Asked::Stop) => stop(),
        Ok(Asked::Restart { when_idle: true }) => restart_when_idle(),
        Ok(Asked::Restart { when_idle: false }) => stop().and_then(|()| start_and_wait()),
        Ok(Asked::Service(on)) => at_boot(on),
        Ok(Asked::Version) => {
            println!("mandor {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Ok(Asked::Help) => {
            print!("{HELP}");
            Ok(())
        }
        Err(e) => {
            eprintln!("{e}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mandor: {e}");
            ExitCode::FAILURE
        }
    }
}

fn address(config: &RemoteConfig) -> String {
    format!("http://127.0.0.1:{}", config.port)
}

/// The address that lets a browser in. Not for a log.
fn full_address(config: &RemoteConfig) -> String {
    format!("{}/?token={}", address(config), config.token)
}

/// Runs one of the running Mandor's commands; `None` when there is none.
fn ask(config: &RemoteConfig, command: &str) -> Result<Option<Value>, String> {
    ask_with(config, command, &json!({}))
}

fn ask_with(config: &RemoteConfig, command: &str, args: &Value) -> Result<Option<Value>, String> {
    ask_within(config, command, args, Duration::from_secs(5))
}

fn ask_within(
    config: &RemoteConfig,
    command: &str,
    args: &Value,
    time: Duration,
) -> Result<Option<Value>, String> {
    let url = format!("{}/api/invoke/{command}", address(config));
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(time))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let answer = agent
        .post(&url)
        .header("Authorization", &format!("Bearer {}", config.token))
        .send(args.to_string());
    let mut answer = match answer {
        Ok(answer) => answer,
        Err(ureq::Error::Io(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
            return Ok(None)
        }
        Err(ureq::Error::ConnectionFailed) => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", address(config))),
    };
    let words = answer.body_mut().read_to_string().unwrap_or_default();
    match (
        answer.status().as_u16(),
        serde_json::from_str::<Value>(&words),
    ) {
        (200, Ok(reply)) => Ok(Some(reply)),
        (400, Ok(reply)) if reply["error"].is_string() => {
            Err(reply["error"].as_str().unwrap_or_default().to_owned())
        }
        (401, _) => Err("what runs there has another token".into()),
        _ => Err(format!("something else answers at {}", address(config))),
    }
}

#[derive(Debug)]
enum Found {
    /// The one that runs on this data folder, and how it is reached.
    Own(RemoteConfig, Value),
    /// From before 0.13, which can't tell whose data it has.
    Older(Value),
    Nothing,
}

/// The Mandor of this data folder. Only that one may be told to do anything: any other that
/// answers at the port has somebody's sessions.
fn find() -> Result<Found, String> {
    let config = store::ready_remote_config()?;
    if let Some(last) = store::last_running() {
        let used = RemoteConfig {
            port: last.port,
            token: last.token,
            ..config.clone()
        };
        if let Ok(Some(info)) = ask(&used, "app_info") {
            if info["instance"] == last.instance.as_str() {
                return Ok(Found::Own(used, info));
            }
        }
    }
    let found = not_own(ask(&config, "app_info")?, &address(&config))?;
    if matches!(found, Found::Nothing) && older::runs() {
        return Ok(Found::Older(Value::Null));
    }
    Ok(found)
}

fn not_own(info: Option<Value>, address: &str) -> Result<Found, String> {
    match info {
        None => Ok(Found::Nothing),
        Some(info) if info["instance"].is_null() => Ok(Found::Older(info)),
        Some(_) => Err(format!("another Mandor, with other data, is at {address}")),
    }
}

fn is_older() -> String {
    "an older Mandor is running, which can't tell whose it is; end it in its window".into()
}

/// In the background, as the service where there is one.
fn start() -> Result<(), String> {
    if service::start()? {
        return Ok(());
    }
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    detached(Command::new(program).arg("serve"))
}

fn detached(command: &mut Command) -> Result<(), String> {
    command.stdin(Stdio::null()).stdout(Stdio::null());
    command.stderr(Stdio::null());
    if let Some(home) = std::env::home_dir() {
        command.current_dir(home);
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    let name = command.get_program().to_string_lossy().into_owned();
    command
        .spawn()
        .map(drop)
        .map_err(|e| format!("{name}: {e}"))
}

/// Until the own Mandor is in reach, as `mandor start` may need a while.
fn started() -> Result<RemoteConfig, String> {
    let start = Instant::now();
    while start.elapsed() < STARTS_WITHIN {
        if let Ok(Found::Own(config, _)) = find() {
            return Ok(config);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err("it doesn't answer; `mandor serve` tells why".into())
}

fn start_and_wait() -> Result<(), String> {
    let config = match find()? {
        Found::Own(config, _) => config,
        Found::Older(_) => return Err(is_older()),
        Found::Nothing => {
            start()?;
            started()?
        }
    };
    tell(&config);
    Ok(())
}

/// Doesn't wait for Mandor: the window tells when it can't be reached.
fn open() -> Result<(), String> {
    let found = find()?;
    if matches!(found, Found::Older(_)) && older::show() {
        return Ok(());
    }
    if matches!(found, Found::Nothing) {
        start()?;
    }
    if let Some(window) = window() {
        return become_program(&window);
    }
    let config = match found {
        Found::Own(config, _) => config,
        Found::Older(_) => store::ready_remote_config()?,
        Found::Nothing => started()?,
    };
    tell(&config);
    crate::programs::open_url(full_address(&config))
}

/// The window's program, beside this one.
fn window() -> Option<PathBuf> {
    let own = std::env::current_exe().ok()?;
    beside(&own)
}

fn beside(own: &Path) -> Option<PathBuf> {
    let window = own.with_file_name(WINDOW);
    window.is_file().then_some(window)
}

/// In place of this process, so that the desktop finds the window it waits for.
fn become_program(program: &Path) -> Result<(), String> {
    #[cfg(unix)]
    let e = std::os::unix::process::CommandExt::exec(&mut Command::new(program));
    #[cfg(not(unix))]
    let e = match Command::new(program).spawn() {
        Ok(_) => return Ok(()),
        Err(e) => e,
    };
    Err(format!("{}: {e}", program.display()))
}

fn serve(port: Option<u16>, lan: bool) -> Result<(), String> {
    let mut patch = serde_json::Map::new();
    if let Some(port) = port {
        patch.insert("port".into(), json!(port));
    }
    if lan {
        patch.insert("enabled".into(), json!(true));
        patch.insert("bindLan".into(), json!(true));
    }
    store::ready_remote_config()?;
    if !patch.is_empty() {
        store::patch_remote_config(Value::Object(patch))?;
    }
    let config = store::get_remote_config()?;
    crate::backend::run(config.clone(), move || tell(&config))
}

/// The token only for a person's eyes: a service's words end up in the system's log.
fn tell(config: &RemoteConfig) {
    if std::io::stdout().is_terminal() {
        println!("{}", full_address(config));
        println!("Keep it to yourself: whoever has it can run anything on this computer.");
    } else {
        println!("[mandor] at {}", address(config));
    }
}

fn status() -> Result<(), String> {
    let (config, info) = match find()? {
        Found::Own(config, info) => (config, info),
        Found::Older(info) => {
            let version = info["version"].as_str().unwrap_or("before 0.13");
            println!("An older Mandor, {version}, is running");
            return Ok(());
        }
        Found::Nothing => return Err("it isn't running".into()),
    };
    let list = ask(&config, "session_list")?.unwrap_or_default();
    let sessions = list["sessions"].as_array().map_or(&[][..], Vec::as_slice);
    let live = sessions.iter().filter(|s| s["live"] == true).count();
    let version = info["version"].as_str().unwrap_or("?");
    println!(
        "Mandor {version} is running, with {live} of {} sessions active",
        sessions.len()
    );
    match service::at_boot() {
        Some(true) => println!("It starts with the computer"),
        Some(false) => println!("It doesn't start with the computer (mandor service on)"),
        None => {}
    }
    tell(&config);
    if std::io::stdout().is_terminal() {
        tell_phone(&config)?;
    }
    Ok(())
}

fn tell_phone(config: &RemoteConfig) -> Result<(), String> {
    let Some(address) = for_phones(config, own_ip) else {
        println!(
            "\nA phone can't reach it yet. Allow the local network in the settings, or name the \
             address of your tunnel with `mandor address <url>`."
        );
        return Ok(());
    };
    println!("\nFor a phone, at {address}:\n");
    let link = format!("{address}/?token={}", config.token);
    print!("{}", crate::qr::in_terminal(&link)?);
    println!("\nThe token is in it: don't share a picture of it.");
    Ok(())
}

/// The address that was named, or the one in the local network when that is let in.
fn for_phones(config: &RemoteConfig, ip: impl FnOnce() -> Option<IpAddr>) -> Option<String> {
    if !config.address.is_empty() {
        return Some(config.address.clone());
    }
    let ip = config.lets_network_in().then(ip).flatten()?;
    Some(format!("http://{}", SocketAddr::new(ip, config.port)))
}

/// This computer's address in the network that leads out. Nothing is sent to find it.
fn own_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

fn set_address(url: Option<String>) -> Result<(), String> {
    store::patch_remote_config(json!({ "address": url.as_deref().unwrap_or("") }))?;
    match store::get_remote_config()?.address.as_str() {
        "" => println!("No address is kept"),
        address => println!("Phones reach it at {address}: `mandor status` shows the QR code"),
    }
    Ok(())
}

fn stop() -> Result<(), String> {
    let config = match find()? {
        Found::Own(config, _) => config,
        Found::Older(_) => return Err(is_older()),
        Found::Nothing => return Ok(()),
    };
    // It may be gone before it has answered.
    let _ = ask(&config, "quit_app");
    let start = Instant::now();
    while start.elapsed() < STARTS_WITHIN {
        if !matches!(find(), Ok(Found::Own(..))) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err("it is still running".into())
}

fn restart_when_idle() -> Result<(), String> {
    let config = match find()? {
        Found::Own(config, _) => config,
        Found::Older(_) => return Err(is_older()),
        Found::Nothing => return start_and_wait(),
    };
    let answer = ask_with(&config, "restart_when_idle", &json!({ "on": true }));
    let Ok(Some(answer)) = answer else {
        return Err("the Mandor that runs is too old for that; use `mandor restart`".into());
    };
    match answer["busy"].as_array().map_or(0, Vec::len) {
        0 => println!("It restarts in a few seconds, if no session starts to work"),
        1 => println!("It restarts once a session that is busy has finished"),
        n => println!("It restarts once {n} sessions that are busy have finished"),
    }
    Ok(())
}

fn at_boot(on: bool) -> Result<(), String> {
    service::set_at_boot(on)?;
    match on {
        true => println!("Mandor starts with the computer from now on"),
        false => println!("Mandor no longer starts with the computer"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(words: &str) -> Result<Asked, String> {
        let args: Vec<String> = words.split_whitespace().map(str::to_owned).collect();
        asked(&args)
    }

    #[test]
    fn knows_its_commands() {
        assert_eq!(of(""), Ok(Asked::Open));
        assert_eq!(of("service on"), Ok(Asked::Service(true)));
        let plain = Asked::Serve {
            port: None,
            lan: false,
        };
        assert_eq!(of("serve"), Ok(plain));
        assert_eq!(of("--headless"), of("serve"));
        for (words, when_idle) in [("restart", false), ("restart --when-idle", true)] {
            assert_eq!(of(words), Ok(Asked::Restart { when_idle }));
        }
        assert_eq!(of("address none"), Ok(Asked::Address(None)));
        let url = "https://mandor.example.com";
        let named = Asked::Address(Some(url.into()));
        assert_eq!(of(&format!("address {url}")), Ok(named));
        let (port, lan) = (Some(8080), true);
        assert_eq!(
            of("serve --lan --port 8080"),
            Ok(Asked::Serve { port, lan })
        );
        for wrong in [
            "serve --port",
            "serve --port x",
            "serve now",
            "service",
            "address",
            "stop it",
            "restart --now",
            "new --name",
            "new session",
        ] {
            assert!(of(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn the_window_is_the_program_beside_this_one() {
        let dir = std::env::temp_dir().join(format!("mandor-window-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let own = dir.join("mandor");
        assert_eq!(beside(&own), None);
        std::fs::write(dir.join(WINDOW), "").unwrap();
        assert_eq!(beside(&own), Some(dir.join(WINDOW)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_phone_gets_an_address_that_it_can_reach() {
        let ip = || Some(IpAddr::from([192, 168, 1, 5]));
        let mut config = RemoteConfig::default();
        assert_eq!(for_phones(&config, ip), None);
        (config.enabled, config.bind_lan) = (true, true);
        let in_network = Some("http://192.168.1.5:7420".to_owned());
        assert_eq!(for_phones(&config, ip), in_network);
        assert_eq!(for_phones(&config, || None), None);
        config.address = "https://mandor.example.com".into();
        assert_eq!(for_phones(&config, ip), Some(config.address.clone()));
    }

    #[test]
    fn only_the_own_mandor_is_told_anything() {
        let of = |info| not_own(info, "there");
        assert!(matches!(of(None), Ok(Found::Nothing)));
        let old = json!({ "version": "0.12.0" });
        assert!(matches!(of(Some(old)), Ok(Found::Older(_))));
        assert!(of(Some(json!({ "instance": "x" }))).is_err());
    }

    #[test]
    fn nothing_that_listens_is_no_mandor() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let config = RemoteConfig {
            port: free.local_addr().unwrap().port(),
            ..RemoteConfig::default()
        };
        drop(free);
        assert_eq!(ask(&config, "app_info"), Ok(None));
    }
}
