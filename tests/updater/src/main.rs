//! Drives the real tauri-plugin-updater (version and target as in Little Alexey) against a local
//! HTTP source with test keys: what the installed app does before it starts the installer.
//! Fixtures come from run.sh (throwaway keys, signed with the Tauri CLI). Prints one line per case.
use std::{fs, io::{BufRead, BufReader, Write}, net::TcpListener, path::PathBuf, thread};

use tauri::test::{mock_builder, mock_context, noop_assets};
use tauri_plugin_updater::UpdaterExt;

fn serve(root: PathBuf) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let base = address.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            let _ = reader.read_line(&mut first);
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) { line.clear(); }
            let path = first.split_whitespace().nth(1).unwrap_or("/").trim_start_matches('/').to_owned();
            let mut stream = stream;
            match fs::read(root.join(&path)) {
                Ok(mut body) => {
                    if path.ends_with(".json") {
                        body = String::from_utf8_lossy(&body).replace("BASE", &base).into_bytes();
                    }
                    let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                    let _ = stream.write_all(&body);
                }
                Err(_) => { let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"); }
            }
        }
    });
    address
}

/// The app as installed: version 0.9.0, the public key in its configuration.
fn app(pubkey: &str) -> tauri::App<tauri::test::MockRuntime> {
    let mut context = mock_context(noop_assets());
    context.package_info_mut().version = "0.9.0".parse().unwrap();
    context.config_mut().plugins.0.insert(
        "updater".into(),
        serde_json::json!({"pubkey": pubkey, "endpoints": ["http://127.0.0.1:9/latest.json"], "dangerousInsecureTransportProtocol": true}),
    );
    mock_builder().plugin(tauri_plugin_updater::Builder::new().build()).build(context).unwrap()
}

enum Want { Ok, NoUpdate, Rejected }

fn case(name: &str, app: &tauri::App<tauri::test::MockRuntime>, base: &str, manifest: &str, want: Want) -> bool {
    let url = format!("{base}/{manifest}").parse().unwrap();
    let updater = app.handle().updater_builder().endpoints(vec![url]).unwrap().target("windows-x86_64").build().unwrap();
    let result = tauri::async_runtime::block_on(async {
        match updater.check().await {
            Err(error) => Err(format!("check: {error}")),
            Ok(None) => Ok(None),
            Ok(Some(update)) => {
                let version = update.version.clone();
                let notes = update.body.clone().unwrap_or_default();
                let mut got = 0usize;
                update.download(|chunk, _| got += chunk, || {}).await
                    .map(|bytes| Some(format!("{version}; notes «{notes}»; {} bytes downloaded and signature verified", bytes.len().max(got))))
                    .map_err(|error| format!("download/verify: {error}"))
            }
        }
    });
    let (ok, detail) = match (&want, &result) {
        (Want::Ok, Ok(Some(text))) => (true, text.clone()),
        (Want::NoUpdate, Ok(None)) => (true, "no update offered".into()),
        (Want::Rejected, Err(error)) => (true, format!("rejected: {error}")),
        (_, Ok(Some(text))) => (false, format!("ACCEPTED: {text}")),
        (_, Ok(None)) => (false, "no update offered".into()),
        (_, Err(error)) => (false, error.clone()),
    };
    println!("{}  {name} — {detail}", if ok { "PASS" } else { "FAIL" });
    ok
}

fn main() {
    let root = PathBuf::from(std::env::args().nth(1).expect("fixture folder"));
    let pubkey = fs::read_to_string(root.join("test.key.pub")).unwrap();
    let base = serve(root.clone());
    let app = app(pubkey.trim());
    let results = [
        case("UPD-new-version-found-downloaded-verified", &app, &base, "latest.json", Want::Ok),
        case("UPD-corrupted-package-rejected", &app, &base, "corrupted.json", Want::Rejected),
        case("UPD-unsigned-package-rejected", &app, &base, "unsigned.json", Want::Rejected),
        case("UPD-foreign-signature-rejected", &app, &base, "foreign.json", Want::Rejected),
        case("UPD-older-version-not-offered", &app, &base, "older.json", Want::NoUpdate),
        case("UPD-same-version-not-offered", &app, &base, "same.json", Want::NoUpdate),
        case("UPD-incompatible-platform-rejected", &app, &base, "incompatible.json", Want::Rejected),
        case("UPD-source-unreachable-is-an-error-not-a-crash", &app, "http://127.0.0.1:9", "latest.json", Want::Rejected),
    ];
    let failed = results.iter().filter(|ok| !**ok).count();
    println!("Итого: PASS {}, FAIL {failed}", results.len() - failed);
    std::process::exit(failed as i32);
}
