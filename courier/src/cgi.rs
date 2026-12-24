//! Runs `git http-backend` as a CGI process: the same program gitweb, Gitea and GitLab all once
//! leaned on to speak the git-over-HTTP smart protocol, rather than reimplementing it.
//!
//! CGI is simple on purpose: the request's metadata goes in as environment variables, its body
//! on stdin, and the response comes back on stdout as a block of `Header: value` lines, a blank
//! line, then the body.

use std::path::Path;
use std::process::Stdio;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

/// A request body larger than this is refused before it ever reaches `git`. Generous for an
/// ordinary web app's history; not a limit meant to admit an unbounded upload.
pub const MAX_BODY_BYTES: usize = 200 * 1024 * 1024;

pub struct CgiResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// `repo_root` is the bare repository's own directory; `path_info` and `query` are everything
/// in the URL after the repository name, e.g. `/info/refs` and `service=git-receive-pack`.
pub async fn run(
    repo_root: &Path,
    method: &str,
    path_info: &str,
    query: &str,
    content_type: Option<&str>,
    remote_addr: &str,
    body: Vec<u8>,
) -> Result<CgiResponse, String> {
    let mut cmd = Command::new("git");
    cmd.arg("http-backend")
        .current_dir(repo_root)
        .env("GIT_PROJECT_ROOT", repo_root)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("REQUEST_METHOD", method)
        .env("PATH_INFO", path_info)
        .env("QUERY_STRING", query)
        .env("CONTENT_LENGTH", body.len().to_string())
        .env("REMOTE_ADDR", remote_addr)
        .env("REMOTE_USER", "courier")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(ct) = content_type {
        cmd.env("CONTENT_TYPE", ct);
    }
    let mut child = cmd.spawn().map_err(|e| format!("cannot run git http-backend: {e}"))?;
    let mut stdin = child.stdin.take().expect("piped");
    let write = tokio::spawn(async move {
        let _ = stdin.write_all(&body).await;
    });
    let mut stdout = Vec::new();
    child.stdout.take().expect("piped").read_to_end(&mut stdout).await.map_err(|e| e.to_string())?;
    let mut stderr = String::new();
    child.stderr.take().expect("piped").read_to_string(&mut stderr).await.map_err(|e| e.to_string())?;
    let _ = write.await;
    let status = child.wait().await.map_err(|e| e.to_string())?;
    if !status.success() && stdout.is_empty() {
        return Err(if stderr.is_empty() { format!("git http-backend exited with {status}") } else { stderr });
    }
    Ok(parse_cgi(&stdout))
}

/// Splits the CGI header block from the body, and reads a `Status:` header if `git` sent one;
/// CGI programs that do not need to override it simply omit it, and 200 is assumed.
fn parse_cgi(out: &[u8]) -> CgiResponse {
    let sep = out.windows(2).position(|w| w == b"\n\n").map(|i| i + 2).or_else(|| out.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4));
    let Some(sep) = sep else {
        return CgiResponse { status: 200, headers: Vec::new(), body: out.to_vec() };
    };
    let head = String::from_utf8_lossy(&out[..sep]);
    let mut status = 200;
    let mut headers = Vec::new();
    for line in head.lines() {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("status") {
            status = value.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(200);
        } else {
            headers.push((name.trim().to_owned(), value.to_owned()));
        }
    }
    CgiResponse { status, headers, body: out[sep..].to_vec() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_header_is_read_and_removed() {
        let r = parse_cgi(b"Status: 404 Not Found\r\nContent-Type: text/plain\r\n\r\nnope");
        assert_eq!(r.status, 404);
        assert_eq!(r.headers, vec![("Content-Type".to_owned(), "text/plain".to_owned())]);
        assert_eq!(r.body, b"nope");
    }

    #[test]
    fn no_status_header_means_200() {
        let r = parse_cgi(b"Content-Type: application/x-git-upload-pack-result\n\n\x01pack-data");
        assert_eq!(r.status, 200);
        assert_eq!(r.body, b"\x01pack-data");
    }
}
