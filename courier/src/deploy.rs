//! Turns a pushed commit into files on disk. v1 handles exactly one case: a static site,
//! nothing to build, served exactly as it was pushed. A `Dockerfile` or a `package.json` with
//! no `Dockerfile` are both reported, not built yet; see the README's roadmap for why.

use std::path::Path;
use std::process::Stdio;

use tokio::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Nothing but files to serve.
    Static,
    /// Has a `Dockerfile`; building one is not implemented yet.
    NeedsDocker,
    /// Has a `package.json` and no `Dockerfile`; a buildpack for this is not implemented yet.
    NeedsBuildpack,
}

/// What `rref` would need, read from the tree without touching the working directory: just the
/// names at its root.
pub async fn detect(repo_git: &Path, rref: &str) -> Result<Kind, String> {
    let names = ls_tree(repo_git, rref).await?;
    if names.iter().any(|n| n == "Dockerfile") {
        Ok(Kind::NeedsDocker)
    } else if names.iter().any(|n| n == "package.json") {
        Ok(Kind::NeedsBuildpack)
    } else {
        Ok(Kind::Static)
    }
}

async fn ls_tree(repo_git: &Path, rref: &str) -> Result<Vec<String>, String> {
    let out = Command::new("git")
        .args(["--git-dir", &repo_git.to_string_lossy(), "ls-tree", "--name-only", rref])
        .output()
        .await
        .map_err(|e| format!("cannot run git ls-tree: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    Ok(String::from_utf8_lossy(&out.stdout).lines().map(str::to_owned).collect())
}

/// Replaces `dest` with exactly the tree at `rref`, by way of `git archive`, read directly from
/// the bare repository: there is no separate working-tree checkout to go stale or conflict.
pub async fn materialize(repo_git: &Path, rref: &str, dest: &Path) -> Result<(), String> {
    let fresh = dest.with_extension("new");
    let _ = tokio::fs::remove_dir_all(&fresh).await;
    tokio::fs::create_dir_all(&fresh).await.map_err(|e| e.to_string())?;

    let mut archive = Command::new("git")
        .args(["--git-dir", &repo_git.to_string_lossy(), "archive", rref])
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run git archive: {e}"))?;
    let mut untar = Command::new("tar")
        .args(["-x", "-C", &fresh.to_string_lossy()])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run tar (needed alongside git to lay out a deploy): {e}"))?;
    // Shuttled through here rather than handed from one child's stdout straight to the other's
    // stdin: that OS-level handoff does not carry every byte on every platform, and this does.
    let mut archive_out = archive.stdout.take().expect("piped");
    let mut untar_in = untar.stdin.take().expect("piped");
    let copy = tokio::spawn(async move {
        let result = tokio::io::copy(&mut archive_out, &mut untar_in).await;
        drop(untar_in);
        result
    });

    let (archive_status, copied, untar_output) = tokio::join!(archive.wait(), copy, untar.wait_with_output());
    let archive_status = archive_status.map_err(|e| e.to_string())?;
    copied.map_err(|e| e.to_string())?.map_err(|e| format!("could not pass the archive to tar: {e}"))?;
    let untar_output = untar_output.map_err(|e| e.to_string())?;
    if !archive_status.success() {
        return Err(format!("git archive failed ({archive_status})"));
    }
    if !untar_output.status.success() {
        return Err(format!("tar failed: {}", String::from_utf8_lossy(&untar_output.stderr)));
    }

    let _ = tokio::fs::remove_dir_all(dest).await;
    tokio::fs::rename(&fresh, dest).await.map_err(|e| format!("cannot move new files into place: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory under the system temp dir, removed when dropped: enough for a test fixture
    /// without adding a dependency just for this.
    struct Tmp(std::path::PathBuf);
    impl Tmp {
        fn new(label: &str) -> Self {
            let p = std::env::temp_dir().join(format!("courier-test-{label}-{}-{}", std::process::id(), fastrand()));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn fastrand() -> u64 {
        use std::hash::{BuildHasher, RandomState};
        RandomState::new().hash_one(std::time::Instant::now())
    }

    /// A bare repo with one commit, for exercising `detect` and `materialize` against something
    /// real rather than a mock.
    async fn bare_repo_with(files: &[(&str, &str)]) -> (Tmp, std::path::PathBuf) {
        let dir = Tmp::new("deploy");
        let work = dir.path().join("work");
        let git_dir = dir.path().join("repo.git");
        tokio::fs::create_dir_all(&work).await.unwrap();
        for (name, content) in files {
            let path = work.join(name);
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent).await.unwrap();
            }
            tokio::fs::write(path, content).await.unwrap();
        }
        let run = |args: &[&str], cwd: &Path| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(cwd)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .output()
                .unwrap()
        };
        run(&["init", "-q", "-b", "main"], &work);
        run(&["add", "-A"], &work);
        run(&["commit", "-q", "-m", "x"], &work);
        run(&["bundle", "create", "../bundle.pack", "main"], &work);
        std::process::Command::new("git").args(["clone", "-q", "--bare", "bundle.pack", "repo.git"]).current_dir(dir.path()).output().unwrap();
        (dir, git_dir)
    }

    #[tokio::test]
    async fn a_plain_site_is_detected_as_static() {
        let (_dir, git_dir) = bare_repo_with(&[("index.html", "<p>hi</p>")]).await;
        assert_eq!(detect(&git_dir, "main").await.unwrap(), Kind::Static);
    }

    #[tokio::test]
    async fn a_dockerfile_is_detected_and_not_built() {
        let (_dir, git_dir) = bare_repo_with(&[("Dockerfile", "FROM scratch"), ("index.html", "hi")]).await;
        assert_eq!(detect(&git_dir, "main").await.unwrap(), Kind::NeedsDocker);
    }

    #[tokio::test]
    async fn a_bare_package_json_is_detected_and_not_built() {
        let (_dir, git_dir) = bare_repo_with(&[("package.json", "{}")]).await;
        assert_eq!(detect(&git_dir, "main").await.unwrap(), Kind::NeedsBuildpack);
    }

    #[tokio::test]
    async fn materialize_lays_out_exactly_the_committed_files() {
        let (dir, git_dir) = bare_repo_with(&[("index.html", "<p>hi</p>"), ("sub/a.txt", "a")]).await;
        let dest = dir.path().join("public");
        materialize(&git_dir, "main", &dest).await.unwrap();
        assert_eq!(tokio::fs::read_to_string(dest.join("index.html")).await.unwrap(), "<p>hi</p>");
        assert_eq!(tokio::fs::read_to_string(dest.join("sub/a.txt")).await.unwrap(), "a");
    }
}
