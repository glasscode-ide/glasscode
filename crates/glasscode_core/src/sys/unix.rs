//! `sys` on macOS (and on Linux, where the server daemon runs).

use std::path::Path;

use super::LocalTime;

// ----- time ------------------------------------------------------------------------------------

/// The local date and time of a Unix time; None when the system cannot say.
pub fn local_time(unix_seconds: i64) -> Option<LocalTime> {
    let t = unix_seconds as libc::time_t;
    // SAFETY: localtime_r only writes into the struct we give it.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return None;
    }
    Some(LocalTime { year: tm.tm_year + 1900, month: (tm.tm_mon + 1) as u32, day: tm.tm_mday as u32, hour: tm.tm_hour as u32, minute: tm.tm_min as u32, weekday: tm.tm_wday as u32 })
}

// ----- file lock -------------------------------------------------------------------------------

/// A cross-process advisory file lock (flock), held until dropped.
pub struct FileLock(std::fs::File);

impl FileLock {
    pub fn take(path: &Path) -> anyhow::Result<FileLock> {
        use std::os::fd::AsRawFd;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
        // SAFETY: flock on a descriptor this function owns.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            anyhow::bail!("could not lock {}", path.display());
        }
        Ok(FileLock(file))
    }

    /// The lock when nobody holds it, without waiting: for one who has more to look at meanwhile.
    pub fn try_take(path: &Path) -> anyhow::Result<Option<FileLock>> {
        use std::os::fd::AsRawFd;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
        // SAFETY: flock on a descriptor this function owns.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Some(FileLock(file)));
        }
        let error = std::io::Error::last_os_error();
        if error.kind() == std::io::ErrorKind::WouldBlock { Ok(None) } else { Err(anyhow::anyhow!("could not lock {}: {error}", path.display())) }
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        // SAFETY: as above.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

// ----- control channel -------------------------------------------------------------------------

/// The way from the `glasscode` command into the app: a Unix socket only this user can open.
pub mod control {
    use std::io;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use sha2::{Digest, Sha256};

    /// The socket the app listens on: `GLASSCODE_CONTROL_SOCKET`, else `control.sock` in
    /// Glasscode's folder (in a folder of this user's own under /tmp when that path would be too
    /// long for a socket).
    pub fn socket_path() -> PathBuf {
        if let Some(path) = std::env::var_os("GLASSCODE_CONTROL_SOCKET").filter(|p| !p.is_empty()) {
            return PathBuf::from(path);
        }
        let path = crate::paths::root().join("control.sock");
        if path.as_os_str().len() < 100 {
            return path;
        }
        let mut hash = Sha256::new();
        hash.update(path.as_os_str().as_encoded_bytes());
        let digest = hash.finalize();
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        PathBuf::from(format!("/tmp/glasscode-{uid}/control-{:02x}{:02x}{:02x}{:02x}.sock", digest[0], digest[1], digest[2], digest[3]))
    }

    /// Make sure the socket's folder is this user's alone before listening there: the /tmp folder
    /// is made 0700, and one that belongs to someone else (or is open to others) is refused.
    pub fn prepare_socket_dir(socket: &Path) -> anyhow::Result<()> {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        let Some(dir) = socket.parent() else { return Ok(()) };
        // Only our own auto-made folder under /tmp needs guarding; an explicitly set socket path
        // (a test or dev override) is trusted, and a socket in ~/.glasscode needs nothing.
        let ours = dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("glasscode-")) && dir.parent().is_some_and(|p| p == Path::new("/tmp") || p == Path::new("/private/tmp"));
        if !ours {
            return Ok(());
        }
        if !dir.exists() {
            std::fs::DirBuilder::new().mode(0o700).create(dir)?;
        }
        let meta = std::fs::symlink_metadata(dir)?;
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != uid {
            anyhow::bail!("{} is not this user's own folder", dir.display());
        }
        if meta.permissions().mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }

    /// The process on the other end of a Unix socket.
    pub fn peer_pid(stream: &UnixStream) -> Option<u32> {
        use std::os::fd::AsRawFd;
        let fd = stream.as_raw_fd();
        #[cfg(target_os = "macos")]
        {
            let mut pid: libc::pid_t = 0;
            let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
            // SAFETY: getsockopt writes at most `len` bytes into `pid`.
            let ok = unsafe { libc::getsockopt(fd, libc::SOL_LOCAL, libc::LOCAL_PEERPID, (&mut pid as *mut libc::pid_t).cast(), &mut len) } == 0;
            return (ok && pid > 0).then_some(pid as u32);
        }
        #[cfg(target_os = "linux")]
        {
            let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
            let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
            // SAFETY: getsockopt writes at most `len` bytes into `cred`.
            let ok = unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut cred as *mut libc::ucred).cast(), &mut len) } == 0;
            return (ok && cred.pid > 0).then_some(cred.pid as u32);
        }
        #[allow(unreachable_code)]
        None
    }

    /// One connection, from either end.
    pub struct Stream(UnixStream);

    impl Stream {
        /// A second handle on the same connection (one to read, one to write).
        pub fn try_clone(&self) -> io::Result<Stream> {
            self.0.try_clone().map(Stream)
        }

        /// How long a read may wait; past it, the read fails with `WouldBlock` or `TimedOut`.
        pub fn set_read_timeout(&self, limit: Option<Duration>) -> io::Result<()> {
            self.0.set_read_timeout(limit)
        }

        /// The process on the other end.
        pub fn peer_pid(&self) -> Option<u32> {
            peer_pid(&self.0)
        }
    }

    impl io::Read for Stream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }

    impl io::Write for Stream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }

    /// Reach the app listening at `path`.
    pub fn connect(path: &Path) -> io::Result<Stream> {
        UnixStream::connect(path).map(Stream)
    }

    /// Where the app waits for the `glasscode` command.
    pub struct Listener(UnixListener);

    impl Listener {
        /// The next connection.
        pub fn accept(&self) -> io::Result<Stream> {
            self.0.accept().map(|(stream, _)| Stream(stream))
        }
    }

    /// Listen at `path`, for this user only. A socket file left there by an app that has quit
    /// goes first, so check that nobody answers (`connect`) before this.
    pub fn listen(path: &Path) -> io::Result<Listener> {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Listener(listener))
    }

    /// The system itself refused the connection (a sandbox, such as Codex's, that may not open
    /// sockets), as opposed to nobody listening.
    pub fn is_denied(error: &io::Error) -> bool {
        matches!(error.raw_os_error(), Some(libc::EPERM | libc::EACCES))
    }
}

// ----- programs and processes (S03) ------------------------------------------------------------

/// The first file called `name` in the folders of a PATH value.
pub fn find_program(name: impl AsRef<std::ffi::OsStr>, path: impl AsRef<std::ffi::OsStr>) -> Option<std::path::PathBuf> {
    let name = name.as_ref();
    std::env::split_paths(path.as_ref()).map(|dir| dir.join(name)).find(|candidate| candidate.is_file())
}

/// A command for `program`; Unix finds it on PATH by itself. Git gets the v2 engine's overrides
/// (`super::use_safe_git`).
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let program = program.as_ref();
    let mut command = std::process::Command::new(program);
    super::safe_git(program, &mut command);
    command
}

/// The `tar` that unpacks what Glasscode fetched or exported.
pub fn tar() -> std::path::PathBuf {
    "tar".into()
}

/// The person's own shell (zsh, the macOS default, when `SHELL` is not set), as a login shell
/// so that it reads their profile.
pub fn default_shell() -> super::Shell {
    let program = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/zsh".to_string());
    super::Shell { program, session_args: vec!["-l".into()], command_args: vec!["-l".into(), "-c".into()] }
}

/// Whether an entry (from `symlink_metadata`, which does not follow it) leads somewhere else.
pub fn is_link(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// The name of this Mac, as the person set it in System Settings.
pub fn computer_name() -> String {
    command("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Mac".into())
}

// ----- secrets and network (S12) ---------------------------------------------------------------

/// The curl of the system (`net::http`).
pub const CURL: &str = "/usr/bin/curl";

/// Secrets in the macOS Keychain, through `/usr/bin/security`. A secret never goes on a
/// command line: `security -i` reads the command that stores it from stdin.
pub mod secrets {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    use anyhow::{Context as _, bail};

    /// The store, as messages name it.
    pub const NAME: &str = "the Keychain";

    pub fn read(service: &str, account: &str) -> Option<String> {
        let output = Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", service, "-a", account, "-w"])
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let secret = String::from_utf8_lossy(&output.stdout).trim().to_string();
        (!secret.is_empty()).then_some(secret)
    }

    pub fn write(service: &str, account: &str, secret: &str) -> anyhow::Result<()> {
        if [service, account, secret].iter().any(|s| s.contains('"') || s.contains('\n') || s.contains('\\')) {
            bail!("unexpected characters in what goes to the Keychain");
        }
        let mut child = Command::new("/usr/bin/security")
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let line = format!("add-generic-password -U -s \"{service}\" -a \"{account}\" -w \"{secret}\"\n");
        child.stdin.take().context("stdin")?.write_all(line.as_bytes())?;
        if !child.wait()?.success() {
            bail!("could not save it to the Keychain");
        }
        Ok(())
    }

    pub fn delete(service: &str, account: &str) {
        let _ = Command::new("/usr/bin/security")
            .args(["delete-generic-password", "-s", service, "-a", account])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

// ----- paths and agents (S06) ------------------------------------------------------------------

/// A path without doubled `/`, `.` parts or a `/` at the end. It does not look at the disk.
pub fn clean_path(path: &Path) -> std::path::PathBuf {
    path.components().collect()
}

/// Whether two paths name the same folder: the same path, or both lead to one real path. Both can
/// go through a link: on macOS `/var` and `/tmp` are links themselves.
pub fn same_path(a: &Path, b: &Path) -> bool {
    a == b || a.canonicalize().is_ok_and(|real| b.canonicalize().is_ok_and(|other| real == other))
}

/// A command that runs `text` with `sh`, as the shell commands of Glasscode's Claude settings do.
pub fn claude_shell(text: &str) -> std::process::Command {
    let mut command = command("/bin/sh");
    command.args(["-c", text]);
    command
}

/// Unix starts a script itself, by its `#!` line, and passes the arguments intact: nothing to read.
pub fn script_target(_script: &Path, _path: &std::ffi::OsStr) -> Option<(std::path::PathBuf, Vec<String>)> {
    None
}

// ----- files, links and sounds (S10) -----------------------------------------------------------

/// `open`: Finder for a folder, the program for the type of a file.
pub(crate) fn open_path_command(path: &Path) -> std::process::Command {
    let mut open = command("open");
    open.arg(path);
    open
}

/// `open -R`: the file selected in a Finder window.
pub(crate) fn reveal_path_command(path: &Path) -> std::process::Command {
    let mut open = command("open");
    open.arg("-R").arg(path);
    open
}

/// Open a link with `open`, whatever it is, as before the port (see `open_url`).
pub(crate) fn open_link(url: &str) -> std::io::Result<()> {
    open_url_command(url).spawn().map(drop)
}

/// `open <address>`: the address as it is, the one argument, as before the port. No `--` before
/// it (the man page of `open` does not name one), so an address that starts with `-` reaches
/// `open` as an option, as it did before.
pub(crate) fn open_url_command(url: &str) -> std::process::Command {
    let mut open = command("open");
    open.arg(url);
    open
}

/// Play a notification's sound; nothing waits for it to end.
pub fn play_sound(sound: super::Sound) {
    if let Err(error) = sound_command(sound).spawn() {
        log::warn!("could not play the {sound:?} sound: {error}");
    }
}

/// `afplay` with one of the system sounds of the Mac.
pub(crate) fn sound_command(sound: super::Sound) -> std::process::Command {
    use std::process::Stdio;
    let file = match sound {
        super::Sound::NeedsYou => "/System/Library/Sounds/Glass.aiff",
        super::Sound::Done => "/System/Library/Sounds/Hero.aiff",
    };
    let mut afplay = command("/usr/bin/afplay");
    afplay.arg(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    afplay
}

// ----- a file of a folder that others write ------------------------------------------------------

/// Open the file `below` the folder `root` to read it. No link is followed on the way down from
/// `root`, and the file has no second name: whoever writes below `root` cannot make it another
/// file, not even while this looks.
pub fn open_inside(root: &Path, below: &Path) -> std::io::Result<std::fs::File> {
    use std::os::fd::AsRawFd as _;
    let (folder, name) = folder_inside(root, below)?;
    // The names are counted before the file is opened: a second name can be taken away at any moment,
    // and the open file would then be one with a single name. What is opened is the file that was
    // counted, or it is refused.
    // SAFETY: the folder is open, the name ends in a nul, and `about` is a struct of ours to fill.
    let counted = stat_of(|about| unsafe { libc::fstatat(folder.as_raw_fd(), name.as_ptr(), about, libc::AT_SYMLINK_NOFOLLOW) })?;
    // Without O_NONBLOCK, opening a pipe that was planted there would wait for ever.
    let file: std::fs::File = open_at(&folder, &name, libc::O_RDONLY | libc::O_NONBLOCK).map_err(|error| in_words(error, &root.join(below)))?.into();
    // SAFETY: the file is open, and `about` as above.
    let opened = stat_of(|about| unsafe { libc::fstat(file.as_raw_fd(), about) })?;
    let same = (counted.st_dev, counted.st_ino) == (opened.st_dev, opened.st_ino);
    let own = opened.st_mode & libc::S_IFMT == libc::S_IFREG && counted.st_nlink == 1 && opened.st_nlink == 1;
    if same && own { Ok(file) } else { Err(super::not_its_own(&root.join(below))) }
}

/// What one of the `stat` calls, given a place for its answer, says of a file.
fn stat_of(call: impl FnOnce(*mut libc::stat) -> libc::c_int) -> std::io::Result<libc::stat> {
    let mut about = std::mem::MaybeUninit::<libc::stat>::uninit();
    if call(about.as_mut_ptr()) != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the call succeeded, so it has filled the struct.
    Ok(unsafe { about.assume_init() })
}

/// Write the file `below` the folder `root` whole, in a folder that is there. No link is followed on
/// the way; one that has the file's name, and a file with a second name, is replaced and what it
/// leads to stays as it is.
pub fn write_inside(root: &Path, below: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::fd::AsRawFd as _;
    let (folder, name) = folder_inside(root, below)?;
    let mut number = [0; 8];
    super::random_bytes(&mut number);
    let part = std::ffi::CString::new(format!("{:016x}.part", u64::from_ne_bytes(number)))?;
    let write = || {
        let mut file: std::fs::File = open_at(&folder, &part, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)?.into();
        file.write_all(bytes)?;
        // SAFETY: the folder is open and both names end in a nul; a rename follows no link.
        if unsafe { libc::renameat(folder.as_raw_fd(), part.as_ptr(), folder.as_raw_fd(), name.as_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    };
    write().inspect_err(|_| {
        // SAFETY: as above.
        unsafe { libc::unlinkat(folder.as_raw_fd(), part.as_ptr(), 0) };
    })
}

/// The folder the file `below` `root` is in, opened one name at a time so that no link is followed,
/// and the file's own name. `root` itself may be reached through a link, which is the person's.
fn folder_inside(root: &Path, below: &Path) -> std::io::Result<(std::os::fd::OwnedFd, std::ffi::CString)> {
    use std::os::unix::ffi::OsStrExt as _;
    use std::path::Component;
    let mut folder: std::os::fd::OwnedFd = std::fs::File::open(root)?.into();
    let mut names = below.components().peekable();
    while let Some(Component::Normal(name)) = names.next() {
        let name = std::ffi::CString::new(name.as_bytes())?;
        if names.peek().is_none() {
            return Ok((folder, name));
        }
        folder = open_at(&folder, &name, libc::O_RDONLY | libc::O_DIRECTORY).map_err(|error| in_words(error, &root.join(below)))?;
    }
    Err(super::not_its_own(&root.join(below)))
}

/// Open the entry `name` of an open folder, never through a link. A new file is the person's to
/// write and everyone's to read, as the system's own `umask` allows.
fn open_at(folder: &std::os::fd::OwnedFd, name: &std::ffi::CStr, flags: libc::c_int) -> std::io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::{AsRawFd as _, FromRawFd as _};
    let mode: libc::c_uint = 0o644;
    // SAFETY: the folder is open and the name ends in a nul. The mode is an int in the C call.
    let opened = unsafe { libc::openat(folder.as_raw_fd(), name.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC, mode) };
    if opened < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: openat gave this descriptor to us alone.
    Ok(unsafe { std::os::fd::OwnedFd::from_raw_fd(opened) })
}

/// What O_NOFOLLOW says of a link (ELOOP; for a folder, Linux says ENOTDIR), in words.
fn in_words(error: std::io::Error, path: &Path) -> std::io::Error {
    if matches!(error.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) { super::not_its_own(path) } else { error }
}

// ----- agent browser (S17) ---------------------------------------------------------------------

/// Start `command` in the background, with none of Glasscode's standard streams. A program on
/// Unix lives on when the one that started it quits. Gives its process id.
pub fn spawn_detached(command: &mut std::process::Command) -> std::io::Result<u32> {
    use std::process::Stdio;
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(|child| child.id())
}

// ----- a program and what it starts --------------------------------------------------------------

/// All that one program starts ([`start_family`]), to be ended together: a process group, which
/// also has a program whose own parent has ended, where the process list no longer says whose it is.
pub struct Family(u32);

/// Start `command`, with all that it will start in one [`Family`]: it leads a group of its own, so
/// its id is the group's.
pub fn start_family(command: &mut std::process::Command) -> std::io::Result<(std::process::Child, Family)> {
    use std::os::unix::process::CommandExt as _;
    let child = command.process_group(0).spawn()?;
    let group = child.id();
    Ok((child, Family(group)))
}

impl Family {
    /// End every program in it, at once. Only while the first one has not been waited for: from
    /// then on the group's number may be another's.
    pub fn end(&self) -> std::io::Result<()> {
        // killpg(0) reaches the group of Glasscode, and 1 is the system's.
        let Some(group) = libc::pid_t::try_from(self.0).ok().filter(|&group| group > 1) else { return Ok(()) };
        // SAFETY: killpg only sends the signal, to the group `group` (above 1), made by `start_family`.
        if unsafe { libc::killpg(group, libc::SIGKILL) } == 0 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        // None is left. macOS says EPERM of a group whose programs have all ended.
        if matches!(error.raw_os_error(), Some(libc::ESRCH | libc::EPERM)) { Ok(()) } else { Err(error) }
    }
}

/// `std::fs::remove_dir_all`: Unix removes the files of a program at once, also while it has them
/// open.
pub fn remove_dir_all(dir: &Path) -> std::io::Result<()> {
    std::fs::remove_dir_all(dir)
}

// ----- Ctrl-C ----------------------------------------------------------------------------------

static INTERRUPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// From now on the first Ctrl-C at the terminal is only noted, for [`interrupted`]; the second one
/// ends this program, as the first does without this.
pub fn note_interrupt() {
    extern "C" fn note(_signal: libc::c_int) {
        INTERRUPTED.store(true, std::sync::atomic::Ordering::SeqCst);
        // SAFETY: a signal handler may call signal; the next Ctrl-C ends the program.
        unsafe { libc::signal(libc::SIGINT, libc::SIG_DFL) };
    }
    let note: extern "C" fn(libc::c_int) = note;
    // SAFETY: the handler only sets a flag and calls signal, both allowed in one. A program that
    // was started to ignore Ctrl-C (`nohup`, a script's `&`) goes on ignoring it.
    unsafe {
        if libc::signal(libc::SIGINT, note as libc::sighandler_t) == libc::SIG_IGN {
            libc::signal(libc::SIGINT, libc::SIG_IGN);
        }
    }
}

/// Whether Ctrl-C was pressed since [`note_interrupt`].
pub fn interrupted() -> bool {
    INTERRUPTED.load(std::sync::atomic::Ordering::SeqCst)
}

// ----- resources and ports (U08) ---------------------------------------------------------------

/// `lsof`: where macOS has it (an app started from the Finder has a short PATH), else on PATH.
pub(crate) fn lsof() -> std::path::PathBuf {
    let mac = Path::new("/usr/sbin/lsof");
    if mac.is_file() { mac.to_path_buf() } else { find_program("lsof", std::env::var_os("PATH").unwrap_or_default()).unwrap_or_else(|| "lsof".into()) }
}

/// The listening TCP ports with their programs, from `lsof -iTCP -sTCP:LISTEN -P -n` (numbers,
/// not names, so that it asks no name server) in its field form, which a space in a name
/// cannot break.
pub(crate) fn listener_rows() -> std::io::Result<Vec<super::Listener>> {
    use std::process::Stdio;
    let output = command(lsof()).args(["-iTCP", "-sTCP:LISTEN", "-P", "-n", "-Fpcn"]).stdin(Stdio::null()).stderr(Stdio::piped()).output()?;
    // lsof ends with 1 when no program listens, and also when it could not see each one.
    if !output.status.success() && output.stdout.is_empty() && !output.stderr.is_empty() {
        return Err(std::io::Error::other(format!("lsof: {}", String::from_utf8_lossy(&output.stderr).trim())));
    }
    Ok(super::parse_lsof_listeners(&String::from_utf8_lossy(&output.stdout)))
}

/// End the program `pid` at once (SIGKILL), when it is still the one that started at `started`
/// (seconds since 1970, from the read of `end_tree`): its number may be another program's now.
/// A program that has ended already is not an error.
pub(crate) fn end_process(pid: u32, started: u64) -> std::io::Result<()> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};
    // kill(0) reaches the group of Glasscode, kill(-1) each program of this user, kill(-n) a group.
    let id = libc::pid_t::try_from(pid).ok().filter(|&id| id > 1).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("process {pid} was not ended: not the number of one program")))?;
    if started == 0 {
        return Err(std::io::Error::other(format!("process {pid} was not ended: the system does not tell when it started, so it may be another program")));
    }
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true, ProcessRefreshKind::nothing());
    match system.process(Pid::from_u32(pid)) {
        Some(p) if p.start_time() == started && p.status() != ProcessStatus::Zombie => {}
        // It ended (a zombie only waits for its parent to read how), or the number is another program's.
        _ => return Ok(()),
    }
    // SAFETY: kill only sends the signal, to the one program `id` (above 1).
    if unsafe { libc::kill(id, libc::SIGKILL) } == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) { Ok(()) } else { Err(error) }
}
