//! `agentkeys-cli update`: replace this program with the latest release, once
//! its download matches the release's checksum. The vault and its settings
//! are not touched, so no lock is taken.

use agentkeys_broker::update::{self, Release, Target};
use anyhow::{Context, Result, anyhow, bail};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const BINARY: &str = if cfg!(windows) {
    "agentkeys-cli.exe"
} else {
    "agentkeys-cli"
};

pub(crate) fn run(check: bool) -> Result<()> {
    #[cfg(windows)]
    remove_replaced();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    // Before anything is asked of the network.
    let target = (!check).then(target).transpose()?;
    let Some(release) = runtime
        .block_on(update::check_latest(CURRENT))
        .map_err(|e| anyhow!(e))?
    else {
        println!("agentkeys-cli {CURRENT} is up to date.");
        return Ok(());
    };
    let Some(target) = target else {
        println!(
            "Update available: {CURRENT} -> {}\n{}",
            release.version, release.notes_url
        );
        return Ok(());
    };
    install(&runtime, &release, target)?;
    println!("Updated agentkeys-cli {CURRENT} -> {}.", release.version);
    println!("A running `agentkeys-cli serve` keeps the old version until it is restarted.");
    Ok(())
}

fn target() -> Result<Target> {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Ok(Target::LinuxCli)
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Ok(Target::MacosCli)
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Ok(Target::WindowsCli)
    } else {
        bail!("there are no agentkeys-cli releases for this system; build it from source")
    }
}

fn install(runtime: &tokio::runtime::Runtime, release: &Release, target: Target) -> Result<()> {
    let exe = current_exe()?;
    let folder = exe.parent().context("this program is in no folder")?;
    check_writable(folder)?;

    println!("Downloading agentkeys-cli {}...", release.version);
    let work = WorkDir::create()?;
    let archive = runtime
        .block_on(update::download_verified(release, target, &work.0))
        .map_err(|e| anyhow!(e))?;
    extract(&archive, &work.0)?;
    let new = work.0.join(BINARY);
    if !fs::symlink_metadata(&new).is_ok_and(|m| m.is_file()) {
        bail!("the download does not contain {BINARY}");
    }
    replace(&new, &exe).with_context(|| format!("could not replace {}", exe.display()))
}

/// The file to replace. On Unix a link to it stays a link.
fn current_exe() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("could not find this program's file")?;
    #[cfg(unix)]
    let exe = fs::canonicalize(exe).context("could not find this program's file")?;
    Ok(exe)
}

/// Fail before the download, not after it.
fn check_writable(folder: &Path) -> Result<()> {
    let probe = folder.join(format!(".agentkeys-cli.probe-{}", std::process::id()));
    fs::File::options()
        .write(true)
        .create_new(true)
        .open(&probe)
        .with_context(|| {
            format!(
                "cannot write to {}; update with the rights or the package manager it was \
                 installed with",
                folder.display()
            )
        })?;
    let _ = fs::remove_file(probe);
    Ok(())
}

/// A new folder of this account only, removed with what is in it.
struct WorkDir(PathBuf);

impl WorkDir {
    fn create() -> Result<Self> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let path = std::env::temp_dir().join(format!(
            "agentkeys-update-{}-{}",
            std::process::id(),
            now.as_nanos()
        ));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        // Not recursive: a folder that is already there is not used.
        builder
            .create(&path)
            .context("could not create a temporary folder")?;
        Ok(Self(path))
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The system's own tools with an environment of our choosing: whoever
/// starts this program chooses `PATH`.
#[cfg(unix)]
fn extract(archive: &Path, into: &Path) -> Result<()> {
    let mut tar = Command::new("/usr/bin/tar");
    tar.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(into)
        .arg(BINARY);
    unpack(tar)
}

/// The paths go to `PowerShell` as variables, never as part of the command.
#[cfg(windows)]
fn extract(archive: &Path, into: &Path) -> Result<()> {
    use mcp_warden::osenv;

    let system = osenv::system_dir().context("could not find the Windows system folder")?;
    let windows = osenv::windows_dir().context("could not find the Windows folder")?;
    let home = system.join(r"WindowsPowerShell\v1.0");
    let mut powershell = Command::new(home.join("powershell.exe"));
    powershell
        .env_clear()
        .env("SystemRoot", windows)
        .env("PSModulePath", home.join("Modules"))
        .env("TEMP", into)
        .env("TMP", into)
        .env("AK_ZIP", archive)
        .env("AK_OUT", into)
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(
            "$ErrorActionPreference = 'Stop'; \
             Expand-Archive -LiteralPath $env:AK_ZIP -DestinationPath $env:AK_OUT -Force",
        );
    unpack(powershell)
}

fn unpack(mut command: Command) -> Result<()> {
    let status = command.status().context("could not unpack the download")?;
    if !status.success() {
        bail!("could not unpack the download: {status}");
    }
    Ok(())
}

/// A rename within one folder: the old or the new program, never a part.
#[cfg(unix)]
fn replace(new: &Path, exe: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let staged = exe.with_file_name(".agentkeys-cli.new");
    let _ = fs::remove_file(&staged);
    let done = fs::copy(new, &staged)
        .and_then(|_| fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)))
        .and_then(|()| fs::rename(&staged, exe));
    if done.is_err() {
        let _ = fs::remove_file(&staged);
    }
    Ok(done?)
}

/// Windows does not overwrite a running program, but it renames it. The new one
/// is copied next to it first, so that the exchange is two renames.
#[cfg(windows)]
fn replace(new: &Path, exe: &Path) -> Result<()> {
    let old = exe.with_file_name("agentkeys-cli.exe.old");
    let staged = exe.with_file_name(".agentkeys-cli.exe.new");
    let _ = fs::remove_file(&staged);
    if let Err(e) = fs::copy(new, &staged).and_then(|_| fs::rename(exe, &old)) {
        let _ = fs::remove_file(&staged);
        return Err(e.into());
    }
    if let Err(e) = fs::rename(&staged, exe) {
        let _ = fs::remove_file(&staged);
        fs::rename(&old, exe).with_context(|| {
            format!(
                "the update failed ({e}), and the old program stays at {}",
                old.display()
            )
        })?;
        return Err(e.into());
    }
    Ok(())
}

/// What an earlier update renamed away and could not delete while it ran.
#[cfg(windows)]
fn remove_replaced() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = fs::remove_file(exe.with_file_name("agentkeys-cli.exe.old"));
    }
}
