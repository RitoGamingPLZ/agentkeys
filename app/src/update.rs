//! Release updates of the app: a slow check, and an install that the person
//! asks for. The download is checked against its SHA-256 by the broker. A
//! small detached helper of the system then replaces the program once this one
//! has ended. Every path reaches the helper as an argument or a variable of its
//! own, never as part of a script.

use crate::Core;
use agentkeys_broker::update::{self, Release, Target};
use serde::Serialize;
use std::fmt;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Long enough that starting the app, and measuring it idle, see no network.
const INITIAL_DELAY: Duration = Duration::from_secs(120);
const CHECK_INTERVAL: Duration = Duration::from_hours(24);
const CURRENT: &str = env!("CARGO_PKG_VERSION");

const FROM_SOURCE: &str = "Built from source.";
const SCOOP: &str = "Run: scoop update agentkeys";
const BREW: &str = "Run: brew upgrade --cask agentkeys";
const DISK_IMAGE: &str = "Download the new disk image from the release page.";
const PACKAGE: &str = "Download the new package from the release page.";

/// Waits for this program to end, then puts the new `AppImage` in its place. If
/// that fails, the old one is started again.
const APPIMAGE_SCRIPT: &str = r#"pid=$1; src=$2; dst=$3; tmp=$4; i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 150 ]; do sleep 0.1; i=$((i+1)); done
mv -f "$src" "$dst" || rm -f "$src"
rm -rf "$tmp"
exec "$dst""#;

/// The same for the app bundle: copied next to the old one first, so that the
/// exchange is two renames.
const MACOS_SCRIPT: &str = r#"pid=$1; dmg=$2; app=$3; tmp=$4; i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 150 ]; do sleep 0.1; i=$((i+1)); done
mnt="$tmp/mnt"; new="$app.new"; old="$app.old"
cleanup() { /usr/bin/hdiutil detach -quiet "$mnt" 2>/dev/null; rm -rf "$new" "$tmp"; }
trap cleanup EXIT
mkdir -p "$mnt"
if /usr/bin/hdiutil attach -quiet -nobrowse -readonly -mountpoint "$mnt" "$dmg" &&
    rm -rf "$new" "$old" &&
    /usr/bin/ditto "$mnt/agentkeys.app" "$new" &&
    mv "$app" "$old"
then
    if mv "$new" "$app"; then rm -rf "$old"; else mv "$old" "$app"; fi
fi
cleanup
trap - EXIT
/usr/bin/open -a "$app""#;

/// Run with `-Command`, which a Group Policy of `AllSigned` does not block as
/// it blocks a script file. Nothing is put into its text: the paths are the
/// `AK_*` variables. The portable copy is exchanged file by file, and put back
/// whole if one of them cannot be.
const WINDOWS_SCRIPT: &str = r"$ErrorActionPreference = 'Stop'

function Invoke-Retry([scriptblock]$Action) {
    for ($i = 0; ; $i++) {
        try { & $Action; return }
        catch { if ($i -ge 20) { throw }; Start-Sleep -Milliseconds 500 }
    }
}

try {
    Wait-Process -Id ([int]$env:AK_OLD_PID) -Timeout 30 -ErrorAction SilentlyContinue
    Get-Process -Name agentkeys-window, agentkeys-ask -ErrorAction SilentlyContinue |
        Wait-Process -Timeout 15 -ErrorAction SilentlyContinue
    if ($env:AK_SETUP) {
        $installer = Start-Process -FilePath $env:AK_SETUP -ArgumentList '/S', '/NS' -PassThru
        $installer.WaitForExit()
    } else {
        $stage = Join-Path $env:AK_TMP 'new'
        Expand-Archive -LiteralPath $env:AK_ZIP -DestinationPath $stage -Force
        foreach ($name in 'agentkeys.exe', 'agentkeys-window.exe', 'agentkeys-ask.exe') {
            if (-not (Test-Path -LiteralPath (Join-Path $stage $name) -PathType Leaf)) {
                throw ('the download does not contain ' + $name)
            }
        }
        $moved = @()
        try {
            foreach ($src in [IO.Directory]::GetFiles($stage, '*', 'AllDirectories')) {
                $dst = Join-Path $env:AK_DIR $src.Substring($stage.Length).TrimStart('\')
                [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dst))
                $entry = [pscustomobject]@{ Dst = $dst; Old = $dst + '.old'; HadOld = $false; Placed = $false }
                $moved += $entry
                if (Test-Path -LiteralPath $dst) {
                    Remove-Item -LiteralPath $entry.Old -Force -ErrorAction SilentlyContinue
                    Invoke-Retry { [IO.File]::Move($entry.Dst, $entry.Old) }
                    $entry.HadOld = $true
                }
                # Set before the copy, so that a part of a file is removed too.
                # A copy, not a move: it gets the rights of the folder it is in.
                $entry.Placed = $true
                Invoke-Retry { [IO.File]::Copy($src, $entry.Dst, $true) }
            }
        } catch {
            for ($i = $moved.Count - 1; $i -ge 0; $i--) {
                $entry = $moved[$i]
                try {
                    if ($entry.Placed -and (Test-Path -LiteralPath $entry.Dst)) {
                        Invoke-Retry { Remove-Item -LiteralPath $entry.Dst -Force }
                    }
                    if ($entry.HadOld -and (Test-Path -LiteralPath $entry.Old)) {
                        Invoke-Retry { [IO.File]::Move($entry.Old, $entry.Dst) }
                    }
                } catch { Write-Warning $_ }
            }
            throw
        }
        foreach ($entry in $moved) {
            if ($entry.HadOld) {
                Remove-Item -LiteralPath $entry.Old -Force -ErrorAction SilentlyContinue
            }
        }
    }
} finally {
    if (Test-Path -LiteralPath $env:AK_EXE) { Start-Process -FilePath $env:AK_EXE }
    Remove-Item -LiteralPath $env:AK_TMP -Recurse -Force -ErrorAction SilentlyContinue
}
";

/* ---- how this copy was installed ---- */

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InstallKind {
    /// Something else updates it, or the person does.
    Managed {
        hint: &'static str,
    },
    WindowsInstaller,
    WindowsPortable {
        dir: PathBuf,
    },
    MacosApp {
        bundle: PathBuf,
    },
    LinuxAppImage {
        path: PathBuf,
    },
}

impl InstallKind {
    fn target(&self) -> Option<Target> {
        match self {
            Self::Managed { .. } => None,
            Self::WindowsInstaller => Some(Target::WindowsInstaller),
            Self::WindowsPortable { .. } => Some(Target::WindowsPortable),
            Self::MacosApp { .. } => Some(Target::MacosDmg),
            Self::LinuxAppImage { .. } => Some(Target::LinuxAppImage),
        }
    }

    fn hint(&self) -> Option<&'static str> {
        match self {
            Self::Managed { hint } => Some(hint),
            _ => None,
        }
    }
}

static INSTALL: LazyLock<InstallKind> = LazyLock::new(detect_install);

/// A build that no release made.
fn dev_build() -> bool {
    cfg!(debug_assertions) || CURRENT == "0.1.0"
}

fn detect_install() -> InstallKind {
    let Ok(exe) = std::env::current_exe() else {
        return InstallKind::Managed { hint: PACKAGE };
    };
    if cfg!(windows) {
        let has = |name| exe.parent().is_some_and(|dir| dir.join(name).is_file());
        // What Scoop leaves in the folder of a program, wherever its root is.
        let scoop_dir = has("install.json") && has("manifest.json");
        classify_windows(&exe, scoop_dir, has("uninstall.exe"), dev_build())
    } else if cfg!(target_os = "macos") {
        let real = exe.canonicalize().unwrap_or(exe);
        let bundle = macos_bundle(&real);
        let cask = bundle.is_some_and(|b| {
            [
                "/opt/homebrew/Caskroom/agentkeys",
                "/usr/local/Caskroom/agentkeys",
            ]
            .iter()
            .any(|room| linked_from(Path::new(room), b))
        });
        let writable = bundle.and_then(Path::parent).is_some_and(writable);
        classify_macos(&real, cask, writable, dev_build())
    } else {
        // Whoever starts the app chooses `APPIMAGE` and `APPDIR`: only a
        // copy that runs from the mounted folder `APPDIR` names writes over a
        // file, and only over one that is an AppImage.
        let real = exe.canonicalize().unwrap_or(exe);
        let mounted = mounted_dir(&real);
        let env_appdir = std::env::var_os("APPDIR").and_then(|d| fs::canonicalize(d).ok());
        let appimage = std::env::var_os("APPIMAGE")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && is_appimage(p) && writable(p));
        classify_linux(
            mounted.as_deref(),
            env_appdir.as_deref(),
            appimage,
            dev_build(),
        )
    }
}

/// The folder of the mounted `AppImage` that `exe` is in.
#[cfg(target_os = "linux")]
fn mounted_dir(exe: &Path) -> Option<PathBuf> {
    crate::child::app_dir(exe).and_then(|d| fs::canonicalize(d).ok())
}

#[cfg(not(target_os = "linux"))]
fn mounted_dir(_: &Path) -> Option<PathBuf> {
    None
}

fn classify_windows(exe: &Path, scoop_dir: bool, uninstaller: bool, dev: bool) -> InstallKind {
    let path = exe.to_string_lossy().replace('/', "\\").to_lowercase();
    if scoop_dir || path.contains(r"\scoop\apps\agentkeys\") {
        InstallKind::Managed { hint: SCOOP }
    } else if uninstaller {
        InstallKind::WindowsInstaller
    } else {
        match exe.parent() {
            Some(dir) if !dev => InstallKind::WindowsPortable {
                dir: dir.to_path_buf(),
            },
            _ => InstallKind::Managed { hint: FROM_SOURCE },
        }
    }
}

/// The bundle of `.../agentkeys.app/Contents/MacOS/agentkeys`.
fn macos_bundle(exe: &Path) -> Option<&Path> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    (macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && bundle.file_name()? == "agentkeys.app")
        .then_some(bundle)
}

/// Whether a version folder of a Homebrew cask links to `bundle`.
fn linked_from(room: &Path, bundle: &Path) -> bool {
    fs::read_dir(room).is_ok_and(|versions| {
        versions.flatten().any(|version| {
            fs::canonicalize(version.path().join("agentkeys.app")).is_ok_and(|to| to == bundle)
        })
    })
}

fn classify_macos(exe: &Path, cask: bool, writable: bool, dev: bool) -> InstallKind {
    if cask || exe.components().any(|c| c.as_os_str() == "Caskroom") {
        return InstallKind::Managed { hint: BREW };
    }
    match macos_bundle(exe) {
        Some(bundle) if writable && !dev => InstallKind::MacosApp {
            bundle: bundle.to_path_buf(),
        },
        _ => InstallKind::Managed { hint: DISK_IMAGE },
    }
}

/// `mounted`: the folder of the `AppImage` this program is in. `env_appdir`:
/// the folder `APPDIR` names. `appimage`: the file of `APPIMAGE`, if it is one
/// that can be replaced; it is only ours when both folders are the same.
fn classify_linux(
    mounted: Option<&Path>,
    env_appdir: Option<&Path>,
    appimage: Option<PathBuf>,
    dev: bool,
) -> InstallKind {
    let ours = mounted.is_some() && mounted == env_appdir;
    match appimage {
        _ if dev => InstallKind::Managed { hint: FROM_SOURCE },
        Some(path) if ours => InstallKind::LinuxAppImage { path },
        _ => InstallKind::Managed { hint: PACKAGE },
    }
}

/// An `ELF` file with the mark of a type 2 `AppImage`.
fn is_appimage(path: &Path) -> bool {
    let mut head = [0; 11];
    path.is_file()
        && fs::File::open(path).is_ok_and(|mut f| f.read_exact(&mut head).is_ok())
        && head.starts_with(b"\x7fELF")
        && head.ends_with(b"AI\x02")
}

/// Without opening it: a program that runs cannot be opened for writing.
#[cfg(unix)]
fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt as _;

    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: a string that ends in zero and outlives the call.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(not(unix))]
fn writable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| !m.permissions().readonly())
}

/* ---- what is known ---- */

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Status {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Installing,
    Error,
}

impl Status {
    const fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Checking => "checking",
            Self::UpToDate => "up_to_date",
            Self::Available => "available",
            Self::Downloading => "downloading",
            Self::Installing => "installing",
            Self::Error => "error",
        }
    }
}

#[derive(Default)]
pub(crate) struct UpdateState {
    status: Status,
    release: Option<Release>,
    error: Option<String>,
    /// The version the person does not want to be told of again.
    dismissed: Option<String>,
}

impl fmt::Debug for UpdateState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UpdateState")
            .field("status", &self.status.name())
            .field("latest", &self.release.as_ref().map(|r| &r.version))
            .field("dismissed", &self.dismissed)
            .finish_non_exhaustive()
    }
}

/// What the screens are told.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct UpdateView {
    check_enabled: bool,
    status: &'static str,
    latest: Option<String>,
    notes_url: Option<String>,
    can_install: bool,
    hint: Option<String>,
    error: Option<String>,
    dismissed: bool,
}

impl UpdateState {
    fn busy(&self) -> bool {
        matches!(
            self.status,
            Status::Checking | Status::Downloading | Status::Installing
        )
    }

    fn start_check(&mut self) -> Result<(), String> {
        if self.busy() {
            return Err("agentkeys is already busy with an update".into());
        }
        self.status = Status::Checking;
        self.error = None;
        Ok(())
    }

    fn finish_check(&mut self, found: Result<Option<Release>, String>) {
        match found {
            Ok(release) => {
                self.status = if release.is_some() {
                    Status::Available
                } else {
                    Status::UpToDate
                };
                self.release = release;
            }
            Err(why) => {
                self.release = None;
                self.fail(why);
            }
        }
    }

    fn start_install(&mut self) -> Result<Release, String> {
        if self.busy() {
            return Err("agentkeys is already busy with an update".into());
        }
        let release = self
            .release
            .clone()
            .ok_or("there is no update to install")?;
        self.status = Status::Downloading;
        self.error = None;
        Ok(release)
    }

    fn installing(&mut self) {
        self.status = Status::Installing;
    }

    fn fail(&mut self, why: String) {
        tracing::warn!("update: {why}");
        self.status = Status::Error;
        self.error = Some(why);
    }

    pub(crate) fn dismiss(&mut self, version: String) {
        self.dismissed = Some(version);
    }

    fn view(&self, check_enabled: bool, kind: &InstallKind) -> UpdateView {
        let release = self.release.as_ref();
        UpdateView {
            check_enabled,
            status: self.status.name(),
            latest: release.map(|r| r.version.clone()),
            notes_url: release.map(|r| r.notes_url.clone()),
            can_install: release.is_some() && kind.target().is_some(),
            hint: release.and_then(|_| kind.hint()).map(str::to_string),
            error: self.error.clone(),
            dismissed: release.is_some_and(|r| self.dismissed.as_ref() == Some(&r.version)),
        }
    }
}

fn state(core: &Core) -> MutexGuard<'_, UpdateState> {
    core.update.lock().expect("update lock poisoned")
}

pub(crate) fn view(core: &Core, check_enabled: bool) -> UpdateView {
    state(core).view(check_enabled, &INSTALL)
}

/* ---- checking ---- */

/// Ask once a day, long after the start. Never in a build from source, or
/// with `AGENTKEYS_NO_UPDATE_CHECK` set.
pub(crate) async fn spawn_monitor(core: Arc<Core>) {
    if dev_build() || std::env::var_os("AGENTKEYS_NO_UPDATE_CHECK").is_some() {
        return;
    }
    tokio::time::sleep(INITIAL_DELAY).await;
    loop {
        if core.broker().is_ok_and(|b| b.check_updates()) {
            // Busy: the next round will do.
            let _ = check_now(core.clone());
        }
        tokio::time::sleep(CHECK_INTERVAL).await;
    }
}

pub(crate) fn check_now(core: Arc<Core>) -> Result<(), String> {
    state(&core).start_check()?;
    core.ui.changed();
    core.runtime.clone().spawn(async move {
        let found = update::check_latest(CURRENT).await;
        state(&core).finish_check(found);
        core.ui.changed();
    });
    Ok(())
}

/* ---- installing ---- */

/// A new folder of this account only, removed with what is in it unless the
/// helper took it over.
struct WorkDir {
    path: PathBuf,
    keep: bool,
}

impl WorkDir {
    fn create() -> Result<Self, String> {
        static NEXT_WORK: AtomicU64 = AtomicU64::new(0);
        let seq = NEXT_WORK.fetch_add(1, Ordering::Relaxed);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let path = std::env::temp_dir().join(format!(
            "agentkeys-update-{}-{}-{seq}",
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
            .map_err(|e| format!("could not create a temporary folder: {e}"))?;
        Ok(Self { path, keep: false })
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// Download the update and hand it to the helper. The person asked for it.
pub(crate) fn install_now(core: Arc<Core>) -> Result<(), String> {
    let kind = INSTALL.clone();
    let Some(target) = kind.target() else {
        return Err(kind.hint().unwrap_or(PACKAGE).to_string());
    };
    let release = state(&core).start_install()?;
    core.ui.changed();
    core.runtime.clone().spawn(async move {
        if let Err(why) = apply(&core, &release, &kind, target).await {
            state(&core).fail(why);
            core.ui.changed();
        }
    });
    Ok(())
}

/// Returns only if something went wrong.
async fn apply(
    core: &Core,
    release: &Release,
    kind: &InstallKind,
    target: Target,
) -> Result<(), String> {
    let mut work = WorkDir::create()?;
    let download = update::download_verified(release, target, &work.path).await?;
    state(core).installing();
    core.ui.changed();
    let exe = std::env::current_exe().map_err(|e| format!("could not find agentkeys: {e}"))?;
    let mut helper = prepare(kind, &download, &work.path, &exe, std::process::id())?;
    let spawned = match core.broker() {
        Ok(broker) => {
            broker.lock();
            detach(&mut helper.command).map_err(|e| format!("could not start the updater: {e}"))
        }
        Err(why) => Err(why),
    };
    if let Err(why) = spawned {
        if let Some(staged) = helper.staged {
            let _ = fs::remove_file(staged);
        }
        return Err(why);
    }
    work.keep = true;
    // The pipes to the windows close, and `agentkeys.lock` is free.
    std::process::exit(0)
}

/// The helper, ready to start.
struct Helper {
    command: Command,
    /// A file made outside the work folder, to remove if it does not start.
    staged: Option<PathBuf>,
}

fn prepare(
    kind: &InstallKind,
    download: &Path,
    work: &Path,
    exe: &Path,
    pid: u32,
) -> Result<Helper, String> {
    let pid = pid.to_string();
    let mut staged = None;
    let command = match kind {
        InstallKind::Managed { hint } => return Err((*hint).to_string()),
        InstallKind::LinuxAppImage { path } => {
            let new = stage(download, path)?;
            let mut command = shell(APPIMAGE_SCRIPT);
            command.arg(&pid).arg(&new).arg(path).arg(work);
            staged = Some(new);
            command
        }
        InstallKind::MacosApp { bundle } => {
            let mut command = shell(MACOS_SCRIPT);
            command.arg(&pid).arg(download).arg(bundle).arg(work);
            command
        }
        InstallKind::WindowsInstaller => {
            let mut command = powershell(work, &pid, exe)?;
            command.env("AK_SETUP", download);
            command
        }
        InstallKind::WindowsPortable { dir } => {
            check_folder(dir)?;
            let mut command = powershell(work, &pid, exe)?;
            command.env("AK_ZIP", download).env("AK_DIR", dir);
            command
        }
    };
    Ok(Helper { command, staged })
}

/// Copy the new `AppImage` next to the old one, so that a rename replaces it.
fn stage(download: &Path, appimage: &Path) -> Result<PathBuf, String> {
    let cannot = |e: std::io::Error| format!("could not save the update: {e}");
    let new = appimage.with_file_name(".agentkeys.new");
    match fs::remove_file(&new) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(cannot(e)),
        _ => {}
    }
    let done = fs::copy(download, &new).and_then(|_| executable(&new));
    if let Err(e) = done {
        let _ = fs::remove_file(&new);
        return Err(cannot(e));
    }
    Ok(new)
}

#[cfg(unix)]
fn executable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps, reason = "as on Unix")]
fn executable(_: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Fail before the program ends, not after.
fn check_folder(dir: &Path) -> Result<(), String> {
    let probe = dir.join(format!(".agentkeys.probe-{}", std::process::id()));
    fs::File::options()
        .write(true)
        .create_new(true)
        .open(&probe)
        .map_err(|e| format!("cannot write to the folder of agentkeys: {e}"))?;
    let _ = fs::remove_file(probe);
    Ok(())
}

/// `/bin/sh` running `script`; the arguments that follow are `$1` and on.
/// The environment stays for the app it starts, without what changes which
/// code runs.
fn shell(script: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command
        .env("PATH", "/usr/bin:/bin")
        .env_remove("LD_LIBRARY_PATH")
        .env_remove("LD_PRELOAD")
        .env_remove("ENV")
        .env_remove("BASH_ENV")
        .current_dir("/")
        .args(["-c", script, "agentkeys-update"]);
    command
}

/// Where Windows says it is, not where the environment does.
#[cfg(windows)]
fn system_folder() -> Option<PathBuf> {
    mcp_warden::osenv::system_dir()
}

#[cfg(not(windows))]
fn system_folder() -> Option<PathBuf> {
    None
}

fn powershell(work: &Path, pid: &str, exe: &Path) -> Result<Command, String> {
    let system = system_folder().ok_or("could not find the Windows system folder")?;
    let home = system.join("WindowsPowerShell").join("v1.0");
    let mut command = Command::new(home.join("powershell.exe"));
    command
        .env("PSModulePath", home.join("Modules"))
        .env("AK_OLD_PID", pid)
        .env("AK_EXE", exe)
        .env("AK_TMP", work)
        // Only what the caller sets says which kind of update this is.
        .env_remove("AK_SETUP")
        .env_remove("AK_ZIP")
        .env_remove("AK_DIR")
        .current_dir(&system)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
        ])
        .args(["-WindowStyle", "Hidden", "-Command", WINDOWS_SCRIPT]);
    Ok(command)
}

/// Start it so that it goes on when this program ends.
fn detach(command: &mut Command) -> std::io::Result<()> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};
        std::os::windows::process::CommandExt::creation_flags(
            command,
            CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP,
        );
    }
    command.spawn().map(drop)
}

/* ---- release notes ---- */

/// The program that opens `url` in the browser. Only the page of a release of
/// agentkeys is opened.
fn opener(url: &str) -> Result<Command, String> {
    if !update::is_valid_release_url(url) {
        return Err("that is not a release page of agentkeys".into());
    }
    let mut command = if cfg!(windows) {
        let system = system_folder().ok_or("could not find the Windows system folder")?;
        let mut command = Command::new(system.join("rundll32.exe"));
        command.arg("url.dll,FileProtocolHandler");
        command
    } else if cfg!(target_os = "macos") {
        Command::new("/usr/bin/open")
    } else {
        // Where there is none, as on NixOS, the one on the path.
        let usual = Path::new("/usr/bin/xdg-open");
        let mut command = Command::new(if usual.exists() {
            usual
        } else {
            Path::new("xdg-open")
        });
        // Of an AppImage: the browser brings its own libraries.
        command.env_remove("LD_LIBRARY_PATH");
        command
    };
    command.arg(url);
    Ok(command)
}

pub(crate) fn open_release_notes(url: &str) -> Result<(), String> {
    let mut child = opener(url)?
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not open the browser: {e}"))?;
    // Waited for, so that no finished process stays behind.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Open the notes of the release that was found.
pub(crate) fn open_found_notes(core: &Core) -> Result<(), String> {
    let url = state(core).release.as_ref().map(|r| r.notes_url.clone());
    open_release_notes(&url.ok_or("there is no release to show")?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(version: &str) -> Release {
        Release {
            version: version.into(),
            tag: format!("app-v{version}"),
            notes_url: format!(
                "https://github.com/RitoGamingPLZ/agentkeys/releases/tag/app-v{version}"
            ),
        }
    }

    const APPIMAGE: &str = "/home/you/agentkeys.AppImage";

    #[test]
    fn windows_copies_are_told_apart() {
        let managed = |hint| InstallKind::Managed { hint };
        let scoop = Path::new(r"C:\Users\You\Scoop\Apps\AgentKeys\current\agentkeys.exe");
        assert_eq!(classify_windows(scoop, false, false, false), managed(SCOOP));
        assert_eq!(classify_windows(scoop, false, true, true), managed(SCOOP));
        // A Scoop root that is not named `scoop`.
        let custom = Path::new(r"D:\tools\apps\agentkeys\current\agentkeys.exe");
        assert_eq!(classify_windows(custom, true, false, false), managed(SCOOP));
        let exe = Path::new("C:/tools/agentkeys/agentkeys.exe");
        assert_eq!(
            classify_windows(exe, false, true, false),
            InstallKind::WindowsInstaller
        );
        assert_eq!(
            classify_windows(exe, false, false, false),
            InstallKind::WindowsPortable {
                dir: "C:/tools/agentkeys".into()
            }
        );
        assert_eq!(
            classify_windows(exe, false, false, true),
            managed(FROM_SOURCE)
        );
    }

    #[test]
    fn macos_copies_are_told_apart() {
        let managed = |hint| InstallKind::Managed { hint };
        let exe = Path::new("/Applications/agentkeys.app/Contents/MacOS/agentkeys");
        assert_eq!(
            classify_macos(exe, false, true, false),
            InstallKind::MacosApp {
                bundle: "/Applications/agentkeys.app".into()
            }
        );
        assert_eq!(classify_macos(exe, true, true, false), managed(BREW));
        let caskroom = Path::new(
            "/opt/homebrew/Caskroom/agentkeys/1.0.0/agentkeys.app/Contents/MacOS/agentkeys",
        );
        assert_eq!(classify_macos(caskroom, false, true, false), managed(BREW));
        assert_eq!(
            classify_macos(exe, false, false, false),
            managed(DISK_IMAGE)
        );
        assert_eq!(classify_macos(exe, false, true, true), managed(DISK_IMAGE));
        let loose = Path::new("/Users/you/agentkeys");
        assert_eq!(
            classify_macos(loose, false, true, false),
            managed(DISK_IMAGE)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_caskroom_is_found() {
        let work = WorkDir::create().unwrap();
        let root = fs::canonicalize(&work.path).unwrap();
        let bundle = root.join("agentkeys.app");
        let versions = root.join("Caskroom");
        fs::create_dir_all(versions.join("1.0.0")).unwrap();
        fs::create_dir(&bundle).unwrap();
        assert!(!linked_from(&versions, &bundle));
        std::os::unix::fs::symlink(&bundle, versions.join("1.0.0/agentkeys.app")).unwrap();
        assert!(linked_from(&versions, &bundle));
    }

    #[test]
    fn linux_copies_are_told_apart() {
        let managed = |hint| InstallKind::Managed { hint };
        let ours = Path::new("/tmp/.mount_ours");
        let other = Path::new("/tmp/.mount_other");
        let file = || Some(PathBuf::from(APPIMAGE));
        // `/usr/bin/agentkeys` with the `APPIMAGE` of another program.
        for env_appdir in [None, Some(other)] {
            assert_eq!(
                classify_linux(None, env_appdir, file(), false),
                managed(PACKAGE)
            );
        }
        // In a mounted folder, but the variables are not about it.
        for env_appdir in [None, Some(other)] {
            assert_eq!(
                classify_linux(Some(ours), env_appdir, file(), false),
                managed(PACKAGE)
            );
        }
        assert_eq!(
            classify_linux(Some(ours), Some(ours), file(), false),
            InstallKind::LinuxAppImage {
                path: APPIMAGE.into()
            }
        );
        assert_eq!(
            classify_linux(Some(ours), Some(ours), None, false),
            managed(PACKAGE)
        );
        for appimage in [None, file()] {
            assert_eq!(
                classify_linux(Some(ours), Some(ours), appimage, true),
                managed(FROM_SOURCE)
            );
        }
        // Tests are a build from source.
        assert!(dev_build());
    }

    #[test]
    fn only_an_appimage_counts_as_one() {
        let work = WorkDir::create().unwrap();
        let file = work.path.join("x");
        assert!(!is_appimage(&file));
        fs::write(&file, "export PATH=$PATH:/x\n").unwrap();
        assert!(!is_appimage(&file));
        fs::write(&file, b"\x7fELF\x02\x01\x01\x00AI\x02\x00").unwrap();
        assert!(is_appimage(&file));
    }

    #[test]
    fn a_found_release_is_offered_and_a_newer_one_after_a_dismissal() {
        let appimage = InstallKind::LinuxAppImage {
            path: APPIMAGE.into(),
        };
        let mut s = UpdateState::default();
        assert_eq!(s.view(true, &appimage).status, "idle");
        assert!(s.start_install().is_err());

        s.start_check().unwrap();
        assert_eq!(s.view(true, &appimage).status, "checking");
        assert!(s.start_check().is_err());
        assert!(s.start_install().is_err());
        s.finish_check(Ok(None));
        assert_eq!(s.view(true, &appimage).status, "up_to_date");

        s.start_check().unwrap();
        s.finish_check(Ok(Some(release("1.2.0"))));
        let view = s.view(true, &appimage);
        assert_eq!(view.status, "available");
        assert_eq!(view.latest.as_deref(), Some("1.2.0"));
        assert!(view.can_install && !view.dismissed && view.hint.is_none());
        let managed = s.view(false, &InstallKind::Managed { hint: SCOOP });
        assert!(!managed.can_install && !managed.check_enabled);
        assert_eq!(managed.hint.as_deref(), Some(SCOOP));

        s.dismiss("1.2.0".into());
        assert!(s.view(true, &appimage).dismissed);
        s.finish_check(Ok(Some(release("1.2.0"))));
        assert!(s.view(true, &appimage).dismissed);
        s.finish_check(Ok(Some(release("1.3.0"))));
        assert!(!s.view(true, &appimage).dismissed);

        assert_eq!(s.start_install().unwrap().version, "1.3.0");
        assert!(s.start_check().is_err());
        assert!(s.start_install().is_err());
        s.installing();
        assert_eq!(s.view(true, &appimage).status, "installing");
        assert!(s.start_check().is_err());
        // A failed install can be tried again.
        s.fail("no".into());
        let view = s.view(true, &appimage);
        assert_eq!(view.status, "error");
        assert_eq!(view.error.as_deref(), Some("no"));
        assert!(view.can_install);
        s.start_install().unwrap();

        s.finish_check(Err("offline".into()));
        let view = s.view(true, &appimage);
        assert_eq!(view.status, "error");
        assert!(view.latest.is_none() && !view.can_install);
        assert!(format!("{s:?}").contains("error"));
    }

    #[test]
    fn only_a_release_page_is_opened() {
        for bad in [
            "",
            "file:///etc/passwd",
            "https://example.com/RitoGamingPLZ/agentkeys/releases/tag/app-v1.2.3",
            "https://github.com/someone/agentkeys/releases/tag/app-v1.2.3",
            "https://github.com/RitoGamingPLZ/agentkeys/releases/tag/app-v1.2.3&calc",
            "https://github.com/RitoGamingPLZ/agentkeys/releases/tag/app-v1.2.3 --help",
        ] {
            assert!(open_release_notes(bad).is_err(), "{bad}");
        }
        if !cfg!(windows) {
            let url = release("1.2.3").notes_url;
            let command = opener(&url).unwrap();
            assert_eq!(command.get_args().collect::<Vec<_>>(), [url.as_str()]);
        }
    }

    #[test]
    fn paths_reach_the_helper_as_arguments_only() {
        let work = WorkDir::create().unwrap();
        let odd = work.path.join("a $(x) 'b'");
        fs::create_dir(&odd).unwrap();
        let appimage = odd.join("agentkeys.AppImage");
        let download = work.path.join("download");
        fs::write(&download, "new").unwrap();
        let kind = InstallKind::LinuxAppImage {
            path: appimage.clone(),
        };
        let helper = prepare(&kind, &download, &work.path, &appimage, 7).unwrap();
        let new = odd.join(".agentkeys.new");
        assert_eq!(helper.staged.as_deref(), Some(new.as_path()));
        assert_eq!(fs::read(&new).unwrap(), b"new");
        let args: Vec<_> = helper.command.get_args().collect();
        assert_eq!(args[1], APPIMAGE_SCRIPT);
        assert_eq!(
            args[3..],
            [
                "7".as_ref(),
                new.as_os_str(),
                appimage.as_os_str(),
                work.path.as_os_str()
            ]
        );
        let managed = InstallKind::Managed { hint: PACKAGE };
        assert!(prepare(&managed, &download, &work.path, &appimage, 7).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_appimage_helper_replaces_the_file_and_starts_it() {
        let folder = WorkDir::create().unwrap();
        let work = WorkDir::create().unwrap();
        let appimage = folder.path.join("agentkeys AppImage");
        let download = work.path.join("download");
        fs::write(&appimage, "#!/bin/sh\n").unwrap();
        fs::write(&download, "#!/bin/sh\n: > \"$0.ran\"\n").unwrap();
        let mut ended = Command::new("/bin/sh").args(["-c", ":"]).spawn().unwrap();
        ended.wait().unwrap();
        let kind = InstallKind::LinuxAppImage {
            path: appimage.clone(),
        };
        let mut helper = prepare(&kind, &download, &work.path, &appimage, ended.id()).unwrap();
        assert!(helper.command.status().unwrap().success());
        assert!(folder.path.join("agentkeys AppImage.ran").exists());
        assert!(!folder.path.join(".agentkeys.new").exists());
        assert!(!work.path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_shell_scripts_are_well_formed() {
        for script in [APPIMAGE_SCRIPT, MACOS_SCRIPT] {
            let status = Command::new("/bin/sh")
                .args(["-n", "-c", script])
                .status()
                .unwrap();
            assert!(status.success());
        }
    }
}
