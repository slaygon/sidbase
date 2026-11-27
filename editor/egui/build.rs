// The commit a build is made from, shown beside the version in Help > About: SIDBASE_COMMIT where
// the build is handed one (a container given the sources without git), else git's HEAD for the
// checkout these sources are in. A build of sources outside a checkout shows none.
use std::path::Path;
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn main() {
    println!("cargo:rerun-if-env-changed=SIDBASE_COMMIT");
    let handed = std::env::var("SIDBASE_COMMIT").ok().filter(|c| !c.is_empty());
    let commit = handed.or_else(|| {
        // Only a checkout of these sources: unpacked inside some other repository, its HEAD is
        // not theirs.
        let top = git(&["rev-parse", "--show-toplevel"])?;
        let ours = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().ok()?;
        if Path::new(&top).canonicalize().ok()? != ours {
            return None;
        }
        // HEAD moves by a checkout (the HEAD file) or a commit (the branch's ref, loose or packed).
        // A path that does not exist would have cargo run this on every build, so a branch whose
        // ref is only packed is watched by the directory its first commit will write it to.
        let branch = git(&["symbolic-ref", "-q", "HEAD"]);
        for p in ["HEAD", "packed-refs"].into_iter().chain(branch.as_deref()) {
            let Some(f) = git(&["rev-parse", "--path-format=absolute", "--git-path", p]) else { continue };
            let f = Path::new(&f);
            let f = if f.exists() || Some(p) != branch.as_deref() { f } else { f.parent().unwrap_or(f) };
            if f.exists() {
                println!("cargo:rerun-if-changed={}", f.display());
            }
        }
        git(&["rev-parse", "--short=10", "HEAD"])
    });
    println!("cargo:rustc-env=SIDBASE_COMMIT={}", commit.unwrap_or_default());

    // Explorer, shortcuts and a pinned taskbar button show the icon stored in the .exe; the one
    // main.rs gives the window appears only once it runs. Task Manager and Open with name the
    // program by its FileDescription, which would otherwise be the package's lower-case name.
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=icons/sidbase.ico");
        winresource::WindowsResource::new()
            .set_icon("icons/sidbase.ico")
            .set("FileDescription", "SIDbase")
            .set("ProductName", "SIDbase")
            .compile()
            .expect("compiling the Windows resources");
    }
}
