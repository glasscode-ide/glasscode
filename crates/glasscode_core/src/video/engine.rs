//! What a film needs on this computer: Node.js, which the person has or installs, and the engine
//! and an ffmpeg, which Glasscode fetches once into `~/.glasscode/show-me-how/`.
//!
//! - **Both are pinned.** Their versions, addresses and SHA-256 are in this file ([`PIN`],
//!   [`FFMPEG`]), so what runs with the person's rights and the narrator's key is what was known
//!   when this build was made. ffmpeg comes as one file: no package's install script runs for it.
//! - **All or nothing.** A fetch works in a `.part` folder and takes its place with one rename at
//!   the end. One that fails, or is stopped, leaves what was there before.
//! - **Nothing of it is in Glasscode's bundle:** ffmpeg and a part of the engine's packages are
//!   under the GPL and the LGPL.
//!
//! Every function here starts programs or reads the disk: call them from a background task.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context as _, anyhow, bail};

use super::proc::{self, Done, Spec, Unfinished};
use crate::agents::resolve_program;
use crate::ops::job::{self, Failed, Job};
use crate::sys;

/// The engine this build of Glasscode fetches and runs.
#[derive(Clone, Copy, Debug)]
pub struct Pin {
    pub tag: &'static str,
    /// A gzipped tar with one folder at its top, [`Pin::folder`].
    pub url: &'static str,
    pub sha256: &'static str,
    /// Its size: GitHub does not say it for a tag's tarball.
    pub bytes: u64,
    pub folder: &'static str,
}

/// With another tag, read what its `lint` says of a long script: `says_too_long` goes by the words and
/// by the pace of this one, one and a half words for each second.
pub const PIN: Pin = Pin {
    tag: "v0.8.0",
    url: "https://github.com/ShahriarBijoy/show-me-how/archive/refs/tags/v0.8.0.tar.gz",
    sha256: "49cc941cb932ed603b913e167ec7508b0f7b02f16039812487c47a60b5ff8461",
    bytes: 11_344_870,
    folder: "show-me-how-0.8.0",
};

/// The ffmpeg release that [`fetch_ffmpeg`] gets one from: version 6.1.1, as the npm package
/// `ffmpeg-static` 5.3.0 uses it. One gzipped program for each kind of computer, with its licence
/// beside it.
pub(super) const FFMPEG: &str = "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1";

/// The ffmpeg of one kind of computer in that release.
#[derive(Clone, Copy, Debug)]
struct FfmpegPin {
    /// Where its files are.
    from: &'static str,
    /// `win32-x64`, as the release names the computer.
    name: &'static str,
    /// Of `ffmpeg-<name>.gz`, and its size.
    sha256: &'static str,
    bytes: u64,
    /// Of `<name>.LICENSE`, and its size.
    licence_sha256: &'static str,
    licence_bytes: u64,
}

/// The licence of the builds under version 3 of the GPL, which three of them carry.
const GPL_3: (&str, u64) = ("8ceb4b9ee5adedde47b31e975c1d90c73ad27b6b165a1dcd80c7c545eb65b903", 35_147);

/// Each was downloaded once, on 2026-12-25, and its SHA-256 taken; GitHub says the same ones. None
/// for a computer the release has no program for.
fn ffmpeg_pin(os: &str, arch: &str) -> Option<FfmpegPin> {
    let (name, sha256, bytes, (licence_sha256, licence_bytes)) = match (os, arch) {
        ("windows", "x86_64") => ("win32-x64", "8883a3dffbd0a16cf4ef95206ea05283f78908dbfb118f73c83f4951dcc06d77", 29_581_307, GPL_3),
        ("macos", "x86_64") => ("darwin-x64", "929b375c1182d956c51f7ac25e0b2b0411fb01f6f407aa15c9758efeb4242106", 25_296_431, ("2e1d16c72fd74e12063776371da757322f8b77589386532f4fd8634bde7de1af", 4_346)),
        ("macos", "aarch64") => ("darwin-arm64", "8923876afa8db5585022d7860ec7e589af192f441c56793971276d450ed3bbfa", 19_246_198, ("cb48bf09a11f5fb576cddb0431c8f5ed0a60157a9ec942adffc13907cbe083f2", 4_376)),
        ("linux", "x86_64") => ("linux-x64", "bfe8a8fc511530457b528c48d77b5737527b504a3797a9bc4866aeca69c2dffa", 29_354_986, GPL_3),
        ("linux", "aarch64") => ("linux-arm64", "754a678672298bc68156adff58aa7385a592c2b30b1d0ae8750c45c915c4bac0", 25_568_691, GPL_3),
        _ => return None,
    };
    Some(FfmpegPin { from: FFMPEG, name, sha256, bytes, licence_sha256, licence_bytes })
}

/// The one for this computer.
fn own_ffmpeg_pin() -> Option<FfmpegPin> {
    ffmpeg_pin(std::env::consts::OS, std::env::consts::ARCH)
}

/// The oldest Node.js the engine runs on.
pub const OLDEST_NODE: Version = Version(20, 9, 0);

/// The file in the engine's folder that says which pin it is.
const STAMP: &str = "glasscode-engine.txt";
/// How long a question to a program ("which version?") may take.
const QUESTION: Duration = Duration::from_secs(15);
/// How long npm may take, on any connection.
const NPM: Duration = Duration::from_secs(30 * 60);
/// How often a fetch that waits for another looks whether it is its turn.
const LOOK: Duration = Duration::from_millis(250);

// ----- Node.js ---------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    /// `v22.20.0`, also with something after it (`v23.0.0-nightly2024…`).
    pub fn parse(text: &str) -> Option<Version> {
        let mut parts = text.trim().trim_start_matches('v').splitn(3, '.').map(|part| {
            let digits = part.find(|c: char| !c.is_ascii_digit()).unwrap_or(part.len());
            part[..digits].parse().ok()
        });
        Some(Version(parts.next()??, parts.next()??, parts.next()??))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// The Node.js of this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Ready { path: PathBuf, version: Version },
    TooOld(Version),
    /// None on the PATH, or one that does not say its version.
    Missing,
}

/// Look for Node.js in the login environment. The path is the program's own (`process.execPath`):
/// what a version manager puts on the PATH picks a version by the folder it runs in.
pub fn node(env: &HashMap<String, String>) -> Node {
    let Some(found) = resolve_program("node", env) else { return Node::Missing };
    let Some(version) = ask(&found, &["--version"], env).as_deref().and_then(Version::parse) else {
        log::warn!("films: {} did not say its version", found.display());
        return Node::Missing;
    };
    if version < OLDEST_NODE {
        return Node::TooOld(version);
    }
    let own = ask(&found, &["-p", "process.execPath"], env).map(|path| PathBuf::from(path.trim())).filter(|path| path.is_file());
    Node::Ready { path: own.unwrap_or(found), version }
}

/// What a program answers on stdout, when it ends well.
fn ask(program: &Path, args: &[&str], env: &HashMap<String, String>) -> Option<String> {
    let spec = Spec { program: program.into(), args: args.iter().map(OsString::from).collect(), cwd: crate::paths::home(), env: proc::environment(env, None, None), limit: Some(QUESTION) };
    proc::run(&spec, None, &mut |_| {}).ok().filter(|done| done.code == Some(0)).map(|done| done.stdout)
}

/// npm's own script, which Node.js runs: `npm.cmd` on Windows is a batch file, and those change
/// the arguments they pass on. It comes with Node.js, beside the program on Windows and in the
/// `lib` folder next to its `bin` elsewhere; `npm` on a Unix PATH is a link to the script itself.
fn npm_cli(node: &Path, env: &HashMap<String, String>) -> Option<PathBuf> {
    let real = |path: &Path| path.canonicalize().ok().map(|path| sys::clean_path(&path));
    let npm = resolve_program("npm", env);
    let mut places = Vec::new();
    for program in [Some(node.to_path_buf()), real(node), resolve_program("node", env), npm.clone()].into_iter().flatten() {
        let Some(bin) = program.parent() else { continue };
        places.push(bin.join("node_modules"));
        if let Some(prefix) = bin.parent() {
            places.push(prefix.join("lib").join("node_modules"));
            // Homebrew keeps the npm it came with here.
            places.push(prefix.join("libexec").join("lib").join("node_modules"));
        }
    }
    let beside = places.into_iter().map(|modules| modules.join("npm").join("bin").join("npm-cli.js")).find(|cli| cli.is_file());
    beside.or_else(|| npm.as_deref().and_then(real).filter(|cli| cli.file_name().is_some_and(|name| name == "npm-cli.js")))
}

/// The Node.js that a fetch needs, or why it cannot start.
fn ready_node(env: &HashMap<String, String>) -> anyhow::Result<PathBuf> {
    match node(env) {
        Node::Ready { path, .. } => Ok(path),
        Node::TooOld(version) => bail!("films need Node.js {OLDEST_NODE} or newer, and this computer has {version}"),
        Node::Missing => bail!("films need Node.js {OLDEST_NODE} or newer, and this computer has none on its PATH"),
    }
}

/// And its npm, for the engine's packages.
fn node_and_npm(env: &HashMap<String, String>) -> anyhow::Result<(PathBuf, PathBuf)> {
    let node = ready_node(env)?;
    let npm = npm_cli(&node, env).with_context(|| format!("npm was not found beside {}; install Node.js with its npm", node.display()))?;
    Ok((node, npm))
}

// ----- the engine ------------------------------------------------------------------------------

/// The engine's folder under the Glasscode folder `root`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// The pinned engine, in this folder.
    Ready(PathBuf),
    /// Another version, by its tag: a fetch replaces it.
    Other(String),
    Missing,
}

pub fn state(root: &Path) -> State {
    state_of(&PIN, root)
}

fn state_of(pin: &Pin, root: &Path) -> State {
    let folder = home(root).join("engine");
    match std::fs::read_to_string(folder.join(STAMP)) {
        Ok(stamp) if stamp == stamp_of(pin) => State::Ready(folder),
        Ok(stamp) => State::Other(stamp.split_whitespace().next().unwrap_or("unknown").into()),
        Err(_) => State::Missing,
    }
}

/// The SHA-256 is in it too: the same tag from another archive is another engine.
fn stamp_of(pin: &Pin) -> String {
    format!("{} {}\n", pin.tag, pin.sha256)
}

fn home(root: &Path) -> PathBuf {
    root.join("show-me-how")
}

/// How far a fetch of the engine is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fetching {
    Download { bytes: u64, of: u64 },
    Unpack,
    /// npm installs its packages; it does not say how far it is.
    Packages,
}

/// Fetch the pinned engine into the Glasscode folder `root`, unless it is there; its folder. Of two
/// callers at once, one fetches and the other waits.
pub fn fetch(root: &Path, env: &HashMap<String, String>, job: Option<&Job>, progress: &mut dyn FnMut(Fetching)) -> Result<PathBuf, Failed> {
    fetch_pinned(&PIN, root, env, job, progress)
}

fn fetch_pinned(pin: &Pin, root: &Path, env: &HashMap<String, String>, job: Option<&Job>, progress: &mut dyn FnMut(Fetching)) -> Result<PathBuf, Failed> {
    let (node, npm) = node_and_npm(env)?;
    let home = home(root);
    let _turn = turn(&home, job)?;
    if let State::Ready(folder) = state_of(pin, root) {
        return Ok(folder);
    }
    in_part(&home.join("engine"), |part| {
        let archive = part.join("engine.tar.gz");
        download(&File { what: "engine", url: pin.url.into(), sha256: pin.sha256, bytes: pin.bytes }, &archive, job, progress)?;
        job::check(job)?;
        progress(Fetching::Unpack);
        let unpack = vec!["-xzf".into(), archive.into(), "-C".into(), part.into()];
        step("unpack the engine", &sys::tar(), unpack, part, env, job)?;
        let folder = part.join(pin.folder);
        progress(Fetching::Packages);
        step("install the engine's packages", &node, vec![npm.into(), "ci".into(), "--omit=dev".into()], &folder, env, job)?;
        std::fs::write(folder.join(STAMP), stamp_of(pin)).context("could not write the engine's version")?;
        Ok(folder)
    })
}

/// Wait until nothing else is fetched into `home`, unless the job is asked to stop: the other fetch
/// may take as long as npm may.
fn turn(home: &Path, job: Option<&Job>) -> Result<sys::FileLock, Failed> {
    let lock = home.join("fetch.lock");
    loop {
        job::check(job)?;
        if let Some(turn) = sys::FileLock::try_take(&lock)? {
            return Ok(turn);
        }
        std::thread::sleep(LOOK);
    }
}

/// Make `place` in a `.part` folder beside it: `make` fills that and says which folder in it takes
/// the place of `place`. The `.part` folder is gone afterwards, whatever happened.
fn in_part(place: &Path, make: impl FnOnce(&Path) -> Result<PathBuf, Failed>) -> Result<PathBuf, Failed> {
    let part = place.with_extension("part");
    clear(&part)?;
    std::fs::create_dir_all(&part).with_context(|| format!("could not make {}", part.display()))?;
    let made = make(&part).and_then(|made| Ok(take_place(&made, place)?));
    if let Err(error) = clear(&part) {
        log::warn!("films: {error:#}");
    }
    made.map(|()| place.to_path_buf())
}

/// Put `new` where `place` is. What was there is put aside first, and put back when `new` cannot
/// take its place.
fn take_place(new: &Path, place: &Path) -> anyhow::Result<()> {
    let old = place.with_extension("old");
    clear(&old)?;
    if place.exists() {
        rename(place, &old).with_context(|| format!("{} is in use", place.display()))?;
    }
    if let Err(error) = rename(new, place) {
        let _ = std::fs::rename(&old, place);
        return Err(error).with_context(|| format!("could not make {}", place.display()));
    }
    if let Err(error) = clear(&old) {
        log::warn!("films: {error:#}");
    }
    Ok(())
}

/// Rename a new file, or a folder of thousands: a virus scanner that still reads one of them makes
/// Windows refuse it for a moment.
pub(super) fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match std::fs::rename(from, to) {
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(250)),
            done => return done,
        }
    }
}

fn clear(folder: &Path) -> anyhow::Result<()> {
    if !folder.exists() {
        return Ok(());
    }
    sys::remove_dir_all(folder).with_context(|| format!("could not remove {}", folder.display()))
}

/// A pinned file, as it is known before it is fetched.
struct File {
    /// For the person: "the {what} that was fetched".
    what: &'static str,
    url: String,
    sha256: &'static str,
    bytes: u64,
}

/// Download a pinned file to `to` and check it. Nothing stays there when it is another one.
fn download(pin: &File, to: &Path, job: Option<&Job>, progress: &mut dyn FnMut(Fetching)) -> Result<(), Failed> {
    let what = pin.what;
    let response = crate::update::agent().get(&pin.url).call().map_err(|error| match error {
        ureq::Error::Status(code, _) => anyhow!("{} answered {code}", pin.url),
        error => anyhow!("could not fetch the {what}: {error}"),
    })?;
    // One byte more than the pin says is enough to know that it is another file.
    let mut body = response.into_reader().take(pin.bytes + 1);
    let mut file = std::fs::File::create(to).with_context(|| format!("could not write {}", to.display()))?;
    let mut buffer = vec![0u8; 1 << 16];
    let mut bytes = 0;
    loop {
        job::check(job)?;
        let n = body.read(&mut buffer).with_context(|| format!("could not fetch the {what}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buffer[..n]).with_context(|| format!("could not write {}", to.display()))?;
        bytes += n as u64;
        progress(Fetching::Download { bytes: bytes.min(pin.bytes), of: pin.bytes });
    }
    drop(file);
    let (sha256, _) = crate::update::sha256_file(to)?;
    if sha256 != pin.sha256 {
        let _ = std::fs::remove_file(to);
        return Err(anyhow!("the {what} that was fetched is not the one Glasscode knows (its SHA-256 differs), so nothing of it was run").into());
    }
    Ok(())
}

/// One program of a fetch: it ends well, or the fetch fails with what it said.
fn step(what: &str, program: &Path, args: Vec<OsString>, cwd: &Path, env: &HashMap<String, String>, job: Option<&Job>) -> Result<Done, Failed> {
    let spec = Spec { program: program.into(), args, cwd: cwd.into(), env: proc::environment(env, None, None), limit: Some(NPM) };
    match proc::run(&spec, job, &mut |_| {}) {
        Ok(done) if done.code == Some(0) => Ok(done),
        Ok(done) => Err(anyhow!("could not {what}: {}", if done.tail.trim().is_empty() { "it did not say why" } else { done.tail.trim() }).into()),
        // Asked to stop while it ran: what it made goes with the `.part` folder.
        Err(Unfinished::Stopped) => Err(job::check(job).err().map_or_else(|| anyhow!("could not {what}: it was stopped").into(), Failed::Cancelled)),
        Err(error) => Err(anyhow!("could not {what}: {error}").into()),
    }
}

// ----- ffmpeg ----------------------------------------------------------------------------------

/// The ffmpeg that films are written with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ffmpeg {
    Ready(PathBuf),
    /// None here writes H.264: [`fetch_ffmpeg`] gets one.
    Needs,
    /// None here writes H.264, and there is none to fetch for this kind of computer (Windows on ARM):
    /// the person installs one.
    Nowhere,
}

/// The person's own ffmpeg when it can write H.264, else the one Glasscode fetched.
pub fn ffmpeg(root: &Path, env: &HashMap<String, String>) -> Ffmpeg {
    ffmpeg_of(own_ffmpeg_pin().as_ref(), root, env)
}

fn ffmpeg_of(pin: Option<&FfmpegPin>, root: &Path, env: &HashMap<String, String>) -> Ffmpeg {
    let fetched = pin.and_then(|pin| fetched(pin, root));
    on_path(env).into_iter().chain(fetched).find(|program| writes_h264(program, env)).map_or(if pin.is_some() { Ffmpeg::Needs } else { Ffmpeg::Nowhere }, Ffmpeg::Ready)
}

/// The pinned ffmpeg in the Glasscode folder `root`. One of another pin is not run any more.
fn fetched(pin: &FfmpegPin, root: &Path) -> Option<PathBuf> {
    let folder = home(root).join("ffmpeg");
    let stamp = std::fs::read_to_string(folder.join(FFMPEG_STAMP)).ok()?;
    (stamp == ffmpeg_stamp(pin)).then(|| folder.join(ffmpeg_name()))
}

/// The file in the ffmpeg's folder that says which pin it is.
const FFMPEG_STAMP: &str = "glasscode-ffmpeg.txt";

fn ffmpeg_stamp(pin: &FfmpegPin) -> String {
    format!("{} {}\n", pin.name, pin.sha256)
}

fn ffmpeg_name() -> String {
    format!("ffmpeg{}", std::env::consts::EXE_SUFFIX)
}

/// The ffmpeg on the person's PATH; on Windows only an `.exe`. The engine starts it without a
/// shell, and Node.js refuses a `.cmd` or a `.bat` then: the engine would look for another one in
/// `~/.show-me-how`, where any session can write.
fn on_path(env: &HashMap<String, String>) -> Option<PathBuf> {
    let program = resolve_program(&ffmpeg_name(), env)?;
    (!cfg!(windows) || program.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))).then_some(program)
}

fn writes_h264(program: &Path, env: &HashMap<String, String>) -> bool {
    program.is_file() && ask(program, &["-hide_banner", "-encoders"], env).is_some_and(|encoders| encoders.contains("libx264"))
}

/// Unpacks a gzipped file: Node.js is here by then, and Windows has no tool of its own for it. The
/// two paths are arguments and never a part of the script. It has no `"`, which Windows would need
/// escaped.
const GUNZIP: &str = "const fs = require('fs'); fs.writeFileSync(process.argv[2], require('zlib').gunzipSync(fs.readFileSync(process.argv[1])))";

/// Fetch the pinned ffmpeg (about 30 MB, and 80 unpacked), unless one is there; its path.
pub fn fetch_ffmpeg(root: &Path, env: &HashMap<String, String>, job: Option<&Job>, progress: &mut dyn FnMut(Fetching)) -> Result<PathBuf, Failed> {
    fetch_pinned_ffmpeg(own_ffmpeg_pin().as_ref(), root, env, job, progress)
}

fn fetch_pinned_ffmpeg(pin: Option<&FfmpegPin>, root: &Path, env: &HashMap<String, String>, job: Option<&Job>, progress: &mut dyn FnMut(Fetching)) -> Result<PathBuf, Failed> {
    let node = ready_node(env)?;
    let home = home(root);
    let _turn = turn(&home, job)?;
    if let Ffmpeg::Ready(program) = ffmpeg_of(pin, root, env) {
        return Ok(program);
    }
    let pin = pin.context("films need an ffmpeg that writes H.264, and Glasscode knows none to fetch for this kind of computer; install ffmpeg, then restart Glasscode")?;
    let folder = in_part(&home.join("ffmpeg"), |part| {
        let (packed, program) = (part.join("ffmpeg.gz"), part.join(ffmpeg_name()));
        let licence = File { what: "licence of ffmpeg", url: format!("{}/{}.LICENSE", pin.from, pin.name), sha256: pin.licence_sha256, bytes: pin.licence_bytes };
        download(&licence, &part.join("LICENSE"), job, &mut |_| {})?;
        download(&File { what: "ffmpeg", url: format!("{}/ffmpeg-{}.gz", pin.from, pin.name), sha256: pin.sha256, bytes: pin.bytes }, &packed, job, progress)?;
        job::check(job)?;
        progress(Fetching::Unpack);
        step("unpack ffmpeg", &node, vec!["-e".into(), GUNZIP.into(), packed.clone().into(), program.clone().into()], part, env, job)?;
        std::fs::remove_file(&packed).with_context(|| format!("could not remove {}", packed.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).context("could not make ffmpeg a program")?;
        }
        if !writes_h264(&program, env) {
            return Err(anyhow!("the ffmpeg that was fetched does not run here, or cannot write H.264").into());
        }
        std::fs::write(part.join(FFMPEG_STAMP), ffmpeg_stamp(pin)).context("could not write the version of ffmpeg")?;
        Ok(part.to_path_buf())
    })?;
    Ok(folder.join(ffmpeg_name()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::video::stand_in::StandIn;

    /// A stand-in engine as its release has it, served from this computer.
    struct Release {
        _dir: tempfile::TempDir,
        pin: Pin,
    }

    impl Release {
        fn new(tag: &'static str) -> Release {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("made").join("engine-1");
            std::fs::create_dir_all(folder.join("scripts")).unwrap();
            std::fs::write(folder.join("scripts").join("video.mjs"), tag).unwrap();
            let served = dir.path().join("served");
            std::fs::create_dir_all(&served).unwrap();
            let archive = served.join("engine.tar.gz");
            let made = sys::command(sys::tar()).arg("-czf").arg(&archive).arg("-C").arg(dir.path().join("made")).arg("engine-1").status().unwrap();
            assert!(made.success());
            let (sha256, bytes) = crate::update::sha256_file(&archive).unwrap();
            let url = format!("{}/engine.tar.gz", crate::update::tests::serve(&served));
            Release { _dir: dir, pin: Pin { tag, url: url.leak(), sha256: sha256.leak(), bytes, folder: "engine-1" } }
        }
    }

    /// An ffmpeg release with one program, served from this computer.
    fn ffmpeg_release(stand_in: &StandIn, program: &Path) -> (tempfile::TempDir, FfmpegPin) {
        let dir = tempfile::tempdir().unwrap();
        let (packed, licence) = (dir.path().join("ffmpeg-this-one.gz"), dir.path().join("this-one.LICENSE"));
        stand_in.gzip(program, &packed);
        std::fs::write(&licence, "GNU GENERAL PUBLIC LICENSE").unwrap();
        let ((sha256, bytes), (licence_sha256, licence_bytes)) = (crate::update::sha256_file(&packed).unwrap(), crate::update::sha256_file(&licence).unwrap());
        let from = crate::update::tests::serve(dir.path());
        (dir, FfmpegPin { from: from.leak(), name: "this-one", sha256: sha256.leak(), bytes, licence_sha256: licence_sha256.leak(), licence_bytes })
    }

    /// The gzipped file was unpacked: the one thing that runs before the program itself is asked.
    fn unpacked(stand_in: &StandIn) -> usize {
        stand_in.calls().iter().filter(|call| call["args"][0] == "-e").count()
    }

    /// What is in the engine's home, without the lock file.
    fn left(root: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(home(root)).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).filter(|name| name != "fetch.lock").collect();
        names.sort();
        names
    }

    fn message(result: Result<PathBuf, Failed>) -> String {
        match result {
            Err(Failed::Error(error)) => format!("{error:#}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn versions_are_read_and_compared_by_number() {
        assert_eq!(Version::parse("v22.20.0\n"), Some(Version(22, 20, 0)));
        assert_eq!(Version::parse("v23.0.0-nightly20241015"), Some(Version(23, 0, 0)));
        for text in ["", "v", "22", "v22.x.1", "not found"] {
            assert_eq!(Version::parse(text), None, "{text:?}");
        }
        assert!(Version(20, 10, 0) > OLDEST_NODE && Version(20, 9, 0) >= OLDEST_NODE);
        assert!(Version(20, 8, 9) < OLDEST_NODE && Version(9, 99, 0) < OLDEST_NODE);
        assert_eq!(Version(20, 9, 1).to_string(), "20.9.1");
    }

    #[test]
    fn node_is_ready_too_old_or_missing() {
        let stand_in = StandIn::new();
        assert!(matches!(node(&stand_in.env), Node::Ready { version: Version(22, 20, 0), path } if path.starts_with(stand_in.dir())));
        stand_in.answers(json!([{ "args": ["--version"], "stdout": "v20.8.1\n" }]));
        assert_eq!(node(&stand_in.env), Node::TooOld(Version(20, 8, 1)));
        stand_in.answers(json!([{ "args": ["--version"], "stderr": "no version is set for node", "exit": 126 }]));
        assert_eq!(node(&stand_in.env), Node::Missing);
        assert_eq!(node(&HashMap::from([("PATH".to_string(), String::new())])), Node::Missing);
    }

    /// A version manager's `node` on the PATH only picks the real one.
    #[test]
    fn node_is_the_program_it_says_it_is() {
        let stand_in = StandIn::new();
        let on_path = resolve_program("node", &stand_in.env).unwrap();
        let own = stand_in.dir().join("versions").join("22.20.0").join("node.exe");
        let answer = |path: &Path| stand_in.answers(json!([{ "args": ["-p", "process.execPath"], "stdout": format!("{}\n", path.display()) }]));
        let ready = |path: &Path| Node::Ready { path: path.into(), version: Version(22, 20, 0) };
        answer(&own);
        assert_eq!(node(&stand_in.env), ready(&on_path), "one that is not there is not used");
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(&own, "").unwrap();
        assert_eq!(node(&stand_in.env), ready(&own));
    }

    #[test]
    fn npm_is_found_where_each_system_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let nothing = HashMap::from([("PATH".to_string(), String::new())]);
        let node = dir.path().join("prefix").join("bin").join("node");
        std::fs::create_dir_all(node.parent().unwrap()).unwrap();
        std::fs::write(&node, "").unwrap();
        assert_eq!(npm_cli(&node, &nothing), None);
        for modules in ["prefix/libexec/lib", "prefix/lib", "prefix/bin"] {
            let cli = modules.split('/').fold(dir.path().to_path_buf(), |path, part| path.join(part)).join("node_modules").join("npm").join("bin").join("npm-cli.js");
            std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
            std::fs::write(&cli, "").unwrap();
            assert_eq!(npm_cli(&node, &nothing), Some(cli), "{modules}");
        }
    }

    #[test]
    fn the_engine_is_fetched_checked_installed_and_stamped() {
        let (stand_in, release, root) = (StandIn::new(), Release::new("v1"), tempfile::tempdir().unwrap());
        assert_eq!(state_of(&release.pin, root.path()), State::Missing);
        let mut steps = Vec::new();
        let folder = fetch_pinned(&release.pin, root.path(), &stand_in.env, None, &mut |step| steps.push(step)).unwrap();
        assert_eq!(state_of(&release.pin, root.path()), State::Ready(folder.clone()));
        assert_eq!(folder, root.path().join("show-me-how").join("engine"));
        assert_eq!(std::fs::read_to_string(folder.join("scripts").join("video.mjs")).unwrap(), "v1");
        assert!(folder.join("node_modules").is_dir(), "npm ran in the engine's folder");
        assert_eq!(left(root.path()), ["engine"]);
        let bytes = release.pin.bytes;
        assert_eq!((steps.contains(&Fetching::Download { bytes, of: bytes }), &steps[steps.len() - 2..]), (true, &[Fetching::Unpack, Fetching::Packages][..]));
        let npm = stand_in.calls().into_iter().find(|call| call["args"][0] == "npm-cli.js").unwrap();
        assert_eq!(npm["args"], json!(["npm-cli.js", "ci", "--omit=dev"]));
        assert_eq!(npm["env"], json!({}), "npm runs the packages' own scripts: no key for them");

        // There already: nothing is asked of npm again. Another pin takes its place.
        let npm_calls = || stand_in.calls().iter().filter(|call| call["args"][0] == "npm-cli.js").count();
        fetch_pinned(&release.pin, root.path(), &stand_in.env, None, &mut |_| panic!("fetched again")).unwrap();
        assert_eq!(npm_calls(), 1);
        let next = Release::new("v2");
        assert_eq!(state_of(&next.pin, root.path()), State::Other("v1".into()));
        fetch_pinned(&next.pin, root.path(), &stand_in.env, None, &mut |_| {}).unwrap();
        assert_eq!(std::fs::read_to_string(folder.join("scripts").join("video.mjs")).unwrap(), "v2");
        assert_eq!(left(root.path()), ["engine"]);
    }

    #[test]
    fn another_file_than_the_pinned_one_is_removed_and_nothing_runs() {
        let (stand_in, release, root) = (StandIn::new(), Release::new("v1"), tempfile::tempdir().unwrap());
        let pin = Pin { sha256: PIN.sha256, ..release.pin };
        let said = message(fetch_pinned(&pin, root.path(), &stand_in.env, None, &mut |step| assert!(matches!(step, Fetching::Download { .. }), "{step:?}")));
        assert!(said.contains("SHA-256"), "{said}");
        assert!(left(root.path()).is_empty(), "{:?}", left(root.path()));
        assert!(stand_in.calls().iter().all(|call| call["args"][0] != "npm-cli.js"));
        // A longer file than the pin's is not read to its end.
        let pin = Pin { bytes: 10, ..release.pin };
        assert!(message(fetch_pinned(&pin, root.path(), &stand_in.env, None, &mut |_| {})).contains("SHA-256"));
    }

    #[test]
    fn a_fetch_that_fails_or_is_stopped_leaves_the_engine_that_was_there() {
        let (stand_in, release, root) = (StandIn::new(), Release::new("v1"), tempfile::tempdir().unwrap());
        fetch_pinned(&release.pin, root.path(), &stand_in.env, None, &mut |_| {}).unwrap();
        let next = Release::new("v2");
        stand_in.answers(json!([{ "args": ["npm-cli.js", "ci"], "stderr": "npm error code ENOTFOUND\n", "exit": 1 }]));
        let said = message(fetch_pinned(&next.pin, root.path(), &stand_in.env, None, &mut |_| {}));
        assert!(said.contains("could not install the engine's packages") && said.contains("ENOTFOUND"), "{said}");
        assert_eq!((left(root.path()), state_of(&next.pin, root.path())), (vec!["engine".to_string()], State::Other("v1".into())));

        stand_in.answers(json!([{ "args": ["npm-cli.js", "ci"], "sleep": 120 }]));
        let job = Job::new();
        let before = stand_in.calls().len();
        let stopped = std::thread::scope(|scope| {
            // Once npm runs: it is the last of the three programs of a fetch.
            scope.spawn(|| {
                let deadline = Instant::now() + Duration::from_secs(60);
                while stand_in.calls().len() < before + 3 && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(50));
                }
                job.cancel();
            });
            fetch_pinned(&next.pin, root.path(), &stand_in.env, Some(&job), &mut |_| {})
        });
        assert!(matches!(stopped, Err(Failed::Cancelled(_))), "{stopped:?}");
        assert_eq!(stand_in.calls().last().unwrap()["args"], json!(["npm-cli.js", "ci", "--omit=dev"]));
        assert_eq!((left(root.path()), state_of(&next.pin, root.path())), (vec!["engine".to_string()], State::Other("v1".into())));

        let gone = Pin { url: format!("{}-gone", next.pin.url).leak(), ..next.pin };
        assert!(message(fetch_pinned(&gone, root.path(), &stand_in.env, None, &mut |_| {})).contains("404"));
    }

    #[test]
    fn two_callers_at_once_wait_for_one_fetch() {
        let (stand_in, release, root) = (StandIn::new(), Release::new("v1"), tempfile::tempdir().unwrap());
        // Long enough that the second caller comes while the first one's npm runs.
        stand_in.answers(json!([{ "args": ["npm-cli.js", "ci"], "sleep": 3 }]));
        let fetch = || fetch_pinned(&release.pin, root.path(), &stand_in.env, None, &mut |_| {}).unwrap();
        let (first, second) = std::thread::scope(|scope| {
            let (first, second) = (scope.spawn(fetch), scope.spawn(fetch));
            (first.join().unwrap(), second.join().unwrap())
        });
        assert_eq!((&first, state_of(&release.pin, root.path())), (&second, State::Ready(second.clone())));
        assert_eq!(stand_in.calls().iter().filter(|call| call["args"][0] == "npm-cli.js").count(), 1);
    }

    #[test]
    fn a_fetch_that_waits_for_another_can_be_stopped() {
        let (stand_in, release, root) = (StandIn::new(), Release::new("v1"), tempfile::tempdir().unwrap());
        let other = sys::FileLock::take(&home(root.path()).join("fetch.lock")).unwrap();
        let (engines, ffmpegs) = (Job::new(), Job::new());
        std::thread::scope(|scope| {
            let engine = scope.spawn(|| fetch_pinned(&release.pin, root.path(), &stand_in.env, Some(&engines), &mut |_| {}));
            let ffmpeg = scope.spawn(|| fetch_ffmpeg(root.path(), &stand_in.env, Some(&ffmpegs), &mut |_| {}));
            // Both have asked Node.js for its version and its path, and wait.
            let deadline = Instant::now() + Duration::from_secs(60);
            while stand_in.calls().len() < 4 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
            engines.cancel();
            ffmpegs.cancel();
            let deadline = Instant::now() + Duration::from_secs(10);
            while !(engine.is_finished() && ffmpeg.is_finished()) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
            let stopped = (engine.is_finished(), ffmpeg.is_finished());
            // Let go before anything is asserted: one that still waits would keep the test from ending.
            drop(other);
            let ended = (engine.join().unwrap(), ffmpeg.join().unwrap());
            assert_eq!(stopped, (true, true), "still waiting ten seconds after the stop");
            assert!(matches!(ended, (Err(Failed::Cancelled(_)), Err(Failed::Cancelled(_)))), "{ended:?}");
        });
        assert!(left(root.path()).is_empty(), "{:?}", left(root.path()));
    }

    #[test]
    fn the_persons_ffmpeg_is_used_only_when_it_writes_h264() {
        let (stand_in, root) = (StandIn::new(), tempfile::tempdir().unwrap());
        assert_eq!(ffmpeg(root.path(), &HashMap::from([("PATH".to_string(), String::new())])), Ffmpeg::Needs, "none");
        assert_eq!(ffmpeg(root.path(), &stand_in.env), Ffmpeg::Needs, "one without H.264");
        let program = stand_in.ffmpeg(stand_in.dir());
        assert_eq!(ffmpeg(root.path(), &stand_in.env), Ffmpeg::Ready(program.clone()));
        assert_eq!(fetch_ffmpeg(root.path(), &stand_in.env, None, &mut |step| panic!("{step:?}")).unwrap(), program, "one is there: none is fetched");
    }

    /// The engine starts ffmpeg without a shell, and Node.js refuses a batch file then.
    #[cfg(windows)]
    #[test]
    fn a_batch_file_is_not_the_persons_ffmpeg() {
        let (stand_in, root) = (StandIn::new(), tempfile::tempdir().unwrap());
        stand_in.program("ffmpeg", "echo V....D libx264");
        assert_eq!(ffmpeg(root.path(), &stand_in.env), Ffmpeg::Needs);
        // Nor does it hide a program further along the PATH; one that cannot write H.264 is none.
        let program = stand_in.ffmpeg(&stand_in.dir().join("later"));
        let mut env = stand_in.env.clone();
        env.insert("PATH".into(), format!("{};{}", env["PATH"], program.parent().unwrap().display()));
        assert_eq!(ffmpeg(root.path(), &env), Ffmpeg::Ready(program));
        env.insert("PROMPT".into(), "V....D libvpx".into());
        assert_eq!(ffmpeg(root.path(), &env), Ffmpeg::Needs);
    }

    #[test]
    fn an_ffmpeg_is_fetched_checked_unpacked_and_stamped() {
        let (stand_in, root) = (StandIn::new(), tempfile::tempdir().unwrap());
        let (_release, pin) = ffmpeg_release(&stand_in, &stand_in.ffmpeg(&stand_in.dir().join("works")));
        let get = |pin: &FfmpegPin, steps: &mut Vec<Fetching>| fetch_pinned_ffmpeg(Some(pin), root.path(), &stand_in.env, None, &mut |step| steps.push(step));
        let mut steps = Vec::new();
        let fetched = get(&pin, &mut steps).unwrap();
        assert_eq!(steps[steps.len() - 2..], [Fetching::Download { bytes: pin.bytes, of: pin.bytes }, Fetching::Unpack]);
        assert_eq!(ffmpeg_of(Some(&pin), root.path(), &stand_in.env), Ffmpeg::Ready(fetched.clone()));
        assert_eq!(left(root.path()), ["ffmpeg"]);
        let folder = fetched.parent().unwrap();
        let mut names: Vec<_> = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["LICENSE".to_string(), ffmpeg_name(), FFMPEG_STAMP.to_string()]);
        assert_eq!(std::fs::read_to_string(folder.join("LICENSE")).unwrap(), "GNU GENERAL PUBLIC LICENSE");
        // Node.js gets the script as it is, the paths beside it, and no key. npm is not asked.
        let call = stand_in.calls().into_iter().find(|call| call["args"][0] == "-e").unwrap();
        assert_eq!((&call["args"][1], call["args"].as_array().unwrap().len(), &call["env"]), (&json!(GUNZIP), 4, &json!({})));
        assert!(stand_in.calls().iter().all(|call| call["args"][0] != "npm-cli.js"));

        // There already: not again. Another pin is another program, and the old one is not used.
        assert_eq!(get(&pin, &mut Vec::new()).unwrap(), fetched);
        assert_eq!(unpacked(&stand_in), 1);
        let next = FfmpegPin { name: "that-one", ..pin };
        assert_eq!(ffmpeg_of(Some(&next), root.path(), &stand_in.env), Ffmpeg::Needs);
        assert_eq!(ffmpeg_of(None, root.path(), &stand_in.env), Ffmpeg::Nowhere);
    }

    /// What is not the pinned file never runs, and is not unpacked either.
    #[test]
    fn another_ffmpeg_than_the_pinned_one_is_removed_and_nothing_runs() {
        let (stand_in, root) = (StandIn::new(), tempfile::tempdir().unwrap());
        let (_release, pin) = ffmpeg_release(&stand_in, &stand_in.ffmpeg(&stand_in.dir().join("works")));
        let get = |pin: Option<&FfmpegPin>| message(fetch_pinned_ffmpeg(pin, root.path(), &stand_in.env, None, &mut |_| {}));
        for other in [FfmpegPin { sha256: PIN.sha256, ..pin }, FfmpegPin { bytes: 10, ..pin }] {
            assert_eq!(get(Some(&other)), "the ffmpeg that was fetched is not the one Glasscode knows (its SHA-256 differs), so nothing of it was run");
        }
        assert!(get(Some(&FfmpegPin { licence_sha256: PIN.sha256, ..pin })).starts_with("the licence of ffmpeg that was fetched is not the one"));
        assert!(get(Some(&FfmpegPin { name: "gone", ..pin })).contains("404"));
        assert!(get(None).contains("install ffmpeg"), "{}", get(None));
        assert_eq!((left(root.path()), unpacked(&stand_in)), (vec![], 0));
    }

    #[test]
    fn a_fetched_ffmpeg_is_kept_only_when_it_runs() {
        let (stand_in, root) = (StandIn::new(), tempfile::tempdir().unwrap());
        let broken = stand_in.dir().join("broken");
        std::fs::write(&broken, "<html>Not found</html>").unwrap();
        let (_release, pin) = ffmpeg_release(&stand_in, &broken);
        assert!(message(fetch_pinned_ffmpeg(Some(&pin), root.path(), &stand_in.env, None, &mut |_| {})).contains("does not run here"));
        assert!(left(root.path()).is_empty(), "{:?}", left(root.path()));
        // One that cannot be unpacked says so.
        stand_in.answers(json!([{ "args": ["-e"], "stderr": "incorrect header check", "exit": 1 }]));
        assert_eq!(message(fetch_pinned_ffmpeg(Some(&pin), root.path(), &stand_in.env, None, &mut |_| {})), "could not unpack ffmpeg: incorrect header check");
    }

    #[test]
    fn each_computer_of_the_release_has_a_pin_of_its_own() {
        let known = [("windows", "x86_64"), ("macos", "x86_64"), ("macos", "aarch64"), ("linux", "x86_64"), ("linux", "aarch64")].map(|(os, arch)| ffmpeg_pin(os, arch).unwrap());
        let sums: std::collections::BTreeSet<&str> = known.iter().map(|pin| pin.sha256).collect();
        assert_eq!(sums.len(), known.len());
        for pin in known {
            assert!([pin.sha256, pin.licence_sha256].iter().all(|sum| sum.len() == 64 && sum.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))), "{pin:?}");
        }
        assert!(ffmpeg_pin("windows", "aarch64").is_none() && ffmpeg_pin("freebsd", "x86_64").is_none());
    }

    /// `cargo test -p glasscode_core -- --ignored --test-threads=1 --nocapture the_real_ffmpeg`
    #[test]
    #[ignore = "needs the network (about 30 MB) and Node.js"]
    fn the_real_ffmpeg_is_fetched() {
        let root = tempfile::tempdir().unwrap();
        let mut env = crate::env::login_shell_env();
        let without = std::env::join_paths(std::env::split_paths(&env["PATH"]).filter(|folder| sys::find_program("ffmpeg", folder).is_none())).unwrap();
        env.insert("PATH".into(), without.to_string_lossy().into_owned());
        assert_eq!(ffmpeg(root.path(), &env), Ffmpeg::Needs);
        let program = fetch_ffmpeg(root.path(), &env, None, &mut |_| {}).unwrap();
        let (sha256, bytes) = crate::update::sha256_file(&program).unwrap();
        eprintln!("fetched {} ({bytes} bytes, SHA-256 {sha256})", program.display());
        eprintln!("{}", ask(&program, &["-hide_banner", "-version"], &env).unwrap().lines().next().unwrap_or_default());
        assert!(program.with_file_name("LICENSE").is_file());
        assert_eq!((ffmpeg(root.path(), &env), left(root.path())), (Ffmpeg::Ready(program), vec!["ffmpeg".to_string()]));
    }
}
