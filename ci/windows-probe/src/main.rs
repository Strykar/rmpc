//! Windows behaviour probe for the rmpc port.
//!
//! Every question below is one the Linux build host cannot answer and wine
//! answers only partially. Run it on a real Windows 10 1809 or newer box and
//! paste the output into the port review.
//!
//!   Build on Linux:   cargo build --release --target x86_64-pc-windows-gnu
//!   Build on Windows: cargo build --release
//!
//! Q1 is the blocker. rmpc's `rmpc remote ...` IPC is a unix domain socket,
//! kept on Windows through the uds_windows crate. Wine's ws2_32 has no
//! AF_UNIX, so Q1 always fails there and takes the 14 rmpc IPC tests with it.
//!
//! Q1 has four parts on purpose. A bare bind succeeding is NOT enough to
//! conclude the IPC port works: rmpc's real path is
//! bind -> incoming -> connect -> read_line, it relies on a read timeout
//! reporting a particular ErrorKind, and its SocketGuard unlinks the socket
//! file while the listener is still open.
use std::path::{is_separator, Path, MAIN_SEPARATOR};

fn main() {
    println!("=== Q1  AF_UNIX, the blocker for rmpc remote ===");
    #[cfg(windows)]
    q1();
    #[cfg(not(windows))]
    println!("SKIP  not Windows");

    println!();
    println!("=== Q2  MAIN_SEPARATOR, used to parse user path strings ===");
    println!("  MAIN_SEPARATOR                            = {MAIN_SEPARATOR:?}");
    println!("  \"$EMPTY/path\".split(MAIN_SEPARATOR)       = {:?}",
             "$EMPTY/path".split(MAIN_SEPARATOR).collect::<Vec<_>>());
    println!("  \"/socket\".starts_with(MAIN_SEPARATOR)     = {}",
             "/socket".starts_with(MAIN_SEPARATOR));
    println!("  -- the proposed fix, is_separator, accepts both --");
    println!("  \"$EMPTY/path\".split(is_separator)         = {:?}",
             "$EMPTY/path".split(is_separator).collect::<Vec<_>>());
    println!("  \"/socket\".starts_with(is_separator)       = {}",
             "/socket".starts_with(is_separator));

    println!();
    println!("=== Q3  is_absolute on a /-rooted path (config_dir filters on it) ===");
    for p in ["/home/u/.config", "C:\\Users\\u\\AppData", "\\\\?\\C:\\x"] {
        println!("  {p:<22} is_absolute={:<5} has_root={}",
                 Path::new(p).is_absolute(), Path::new(p).has_root());
    }

    println!();
    println!("=== Q4  does a /-separated path actually resolve? ===");
    q4();

    println!();
    println!("=== Q5  environment (rmpc reads HOME and XDG_*) ===");
    for k in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA",
              "XDG_CONFIG_HOME", "TERM", "WT_SESSION", "TERM_PROGRAM"] {
        println!("  {k:<16} {:?}", std::env::var(k).ok());
    }
    println!("  temp_dir()       {:?}", std::env::temp_dir());
}

/// Build a real nested path with a '/'-spelled component and see whether the
/// filesystem resolves it.
fn q4() {
    let base = std::env::temp_dir().join(format!("rmpc-probe-q4-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    if let Err(e) = std::fs::create_dir_all(base.join("a").join("b")) {
        println!("  SKIP  could not create {}: {e}", base.display());
        return;
    }
    let file = base.join("a").join("b").join("cover.jpg");
    if let Err(e) = std::fs::write(&file, b"x") {
        println!("  SKIP  could not write: {e}");
        return;
    }
    let slashed = base.join("a/b/cover.jpg");
    println!("  Path::new(\"Album\").join(\"cover.jpg\")     = {:?}",
             Path::new("Album").join("cover.jpg"));
    println!("  joined with a '/' component              = {slashed:?}");
    println!("  ...and it opens                          = {}", slashed.exists());
    println!("  (that is the claim behind the album art discovery tests)");
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(windows)]
fn q1() {
    use std::io::{BufRead, BufReader, Read, Write};
    use uds_windows::{UnixListener, UnixStream};

    let dir = std::env::temp_dir().join(format!("rmpc-probe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("probe.sock");

    // (a) the bare bind
    let listener = match UnixListener::bind(&sock) {
        Ok(l) => {
            println!("  PASS  a) UnixListener::bind({})", sock.display());
            l
        }
        Err(e) => {
            println!("  FAIL  a) UnixListener::bind -> {:?} raw={:?}", e.kind(), e.raw_os_error());
            println!("        10047 = WSAEAFNOSUPPORT, no AF_UNIX on this host.");
            println!("  SKIP  b) c) d) cannot run without a listener");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
    };

    // (b) the roundtrip rmpc actually performs:
    //     bind -> incoming -> connect -> write line -> read_line
    let server = std::thread::spawn(move || -> std::io::Result<String> {
        let stream = listener.incoming().next().expect("no incoming")?;
        let mut buf = String::new();
        BufReader::new(&stream).read_line(&mut buf)?;
        Ok(buf)
    });
    match UnixStream::connect(&sock) {
        Ok(mut client) => {
            // IpcStream::try_clone is on rmpc's read path, so exercise it here
            // rather than discovering it is missing later.
            match client.try_clone() {
                Ok(_dup) => println!("  PASS  b) UnixStream::try_clone"),
                Err(e) => println!("  FAIL  b) UnixStream::try_clone -> {e:?}"),
            }
            let _ = client.write_all(b"{\"command\":\"probe\"}\n");
            match server.join().expect("server thread panicked") {
                Ok(line) => println!("  PASS  b) roundtrip, server read {:?}", line.trim()),
                Err(e) => println!("  FAIL  b) server read -> {e:?}"),
            }
        }
        Err(e) => {
            println!("  FAIL  b) UnixStream::connect -> {:?} raw={:?}", e.kind(), e.raw_os_error());
            println!("        (the server thread is still parked on accept, holding the listener)");
        }
    }

    // (c) read timeout ErrorKind. rmpc's read_response_with_timeout test used
    //     to match the literal string "Resource temporarily unavailable",
    //     which is EAGAIN's strerror and unix only. The port matches on
    //     ErrorKind instead; this reports which kind Windows produces.
    match UnixStream::pair() {
        Ok((mut a, _b)) => {
            a.set_read_timeout(Some(std::time::Duration::from_millis(50))).unwrap();
            match a.read(&mut [0u8; 4]) {
                Ok(n) => println!("  ????  c) read returned {n} bytes, expected a timeout"),
                Err(e) => println!(
                    "  INFO  c) read timeout kind={:?} raw={:?}  (unix gives WouldBlock/EAGAIN;\n           the port accepts WouldBlock or TimedOut)",
                    e.kind(), e.raw_os_error()
                ),
            }
        }
        Err(e) => println!("  FAIL  c) UnixStream::pair -> {e:?}"),
    }

    // (d) SocketGuard::drop calls remove_file on the socket path while the
    //     listener is still open, because the listener is moved into a thread
    //     that never exits. Unlinking an open AF_UNIX socket is fine on unix.
    //     If this fails, every run leaves a stale rmpc-<pid>.sock in %TEMP%
    //     and list_all_socket_paths() will offer them to future remote calls.
    let sock2 = dir.join("guard.sock");
    let held = UnixListener::bind(&sock2);
    match held {
        Ok(_held) => match std::fs::remove_file(&sock2) {
            Ok(()) => println!("  PASS  d) remove_file on a bound socket path, no leak"),
            Err(e) => println!(
                "  FAIL  d) remove_file on a bound socket path -> {:?} raw={:?}\n           SocketGuard::drop will leak {} per run",
                e.kind(), e.raw_os_error(), "rmpc-<pid>.sock"
            ),
        },
        Err(e) => println!("  SKIP  d) second bind failed: {e:?}"),
    }

    // Report the cleanup rather than letting it quietly repeat (d): if the
    // connect above failed, the server thread is still holding a bound
    // listener on this directory.
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => println!("  INFO  cleanup removed {}", dir.display()),
        Err(e) => println!("  INFO  cleanup could not remove {}: {:?}", dir.display(), e.kind()),
    }
}
