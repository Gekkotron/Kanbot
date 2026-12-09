//! Pack the relative relocations of the Linux binary (`-z pack-relative-relocs`, DT_RELR).
//!
//! A PIE binary on glibc carries one 24-byte record per pointer in its static data, and
//! the loader reads them all at start-up: about 400 KB of `.rela.dyn` that every process,
//! `kanbot mcp` included, keeps resident (docs/ARCHITECTURE.md, goal 6). DT_RELR stores
//! the same relocations as a bitmap of a few KB.
//!
//! A DT_RELR binary needs glibc 2.36 or later, so the flag is only passed for a native
//! glibc build on a host whose glibc has it: the binary then runs where it was built.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let target = std::env::var("TARGET").unwrap_or_default();
    let host = std::env::var("HOST").unwrap_or_default();
    if target.ends_with("-linux-gnu") && target == host && host_glibc_has_relr() {
        println!("cargo:rustc-link-arg-bins=-Wl,-z,pack-relative-relocs");
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn host_glibc_has_relr() -> bool {
    unsafe extern "C" {
        fn gnu_get_libc_version() -> *const std::ffi::c_char;
    }
    // SAFETY: glibc returns a static NUL-terminated string such as "2.39".
    let version = unsafe { std::ffi::CStr::from_ptr(gnu_get_libc_version()) };
    let mut parts = version.to_str().unwrap_or("").split('.');
    let major: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let minor: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    (major, minor) >= (2, 36)
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn host_glibc_has_relr() -> bool {
    false
}
