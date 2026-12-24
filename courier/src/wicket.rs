//! Fronting a deployed app with Wicketgate: a cost-aware gate, decoys, a cache and a WAF, for
//! free, because Courier writes the settings file and runs it rather than making every app
//! owner discover and configure a reverse proxy by hand.

use std::path::Path;
use std::process::Stdio;

use tokio::process::{Child, Command};

/// `public_port` is what an app's own TLS proxy should point at; `origin_port` is where
/// Courier's own static file server answers, on `127.0.0.1` only.
///
/// `fetch_lists` is off: with one Wicketgate instance per app, turning it on would have every
/// app on the box independently polling the same bot-list feeds, generating outbound traffic
/// the app owner never asked for. There is no way yet to opt a given app back into it, or to
/// otherwise customize what Courier generates here — see the README for what that means today.
pub fn write_config(path: &Path, public_port: u16, origin_port: u16, host: &str) -> Result<(), String> {
    let toml = format!(
        "listen = \"127.0.0.1:{public_port}\"\nupstream = \"http://127.0.0.1:{origin_port}\"\nhosts = [\"{host}\"]\nmode = \"protect\"\ndashboard = \"off\"\nfetch_lists = false\n"
    );
    std::fs::write(path, toml).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Starts `wicketgate run` for one app, its own output going to `log_file` rather than
/// Courier's, so one app's traffic never buries another's in the same stream.
pub fn spawn(bin: &Path, config: &Path, log_file: &Path) -> Result<Child, String> {
    let log = std::fs::OpenOptions::new().create(true).append(true).open(log_file).map_err(|e| format!("cannot open {}: {e}", log_file.display()))?;
    let log_err = log.try_clone().map_err(|e| e.to_string())?;
    Command::new(bin)
        .args(["run", "--config"])
        .arg(config)
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err))
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("cannot run {}: {e}", bin.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_file_points_at_the_right_ports_and_host() {
        let dir = std::env::temp_dir().join(format!("courier-wicket-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wicketgate.toml");
        write_config(&path, 9001, 9501, "site.example").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("127.0.0.1:9001")
                && text.contains("127.0.0.1:9501")
                && text.contains("site.example")
                && text.contains("fetch_lists = false")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
