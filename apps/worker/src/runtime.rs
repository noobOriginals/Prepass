//! Sandbox runtime selection and startup probe (Phase 9).
//!
//! `SANDBOX_RUNTIME` selects the OCI runtime every sandbox container runs
//! with: `runc` (default — the standard Linux-container runtime) or `runsc`
//! (gVisor — a user-space kernel that interposes on most host syscalls).
//!
//! Contract (docs/SECURITY.md, "isolation tiers"):
//! - The worker probes the Docker daemon at startup and **fails fast** when
//!   the configured runtime is not registered. There is NEVER a silent
//!   fallback to another runtime — the isolation level must be explicit,
//!   because operators choose `runsc` precisely when they want the stronger
//!   tier.
//! - Every sandbox container is spawned with `--runtime=<configured>` so the
//!   runtime is never inherited implicitly from a daemon default that could
//!   change underneath the worker.

/// The standard OCI runtime (Docker's default on Linux hosts).
pub const RUNTIME_RUNC: &str = "runc";
/// The gVisor runtime (https://gvisor.dev).
pub const RUNTIME_RUNSC: &str = "runsc";

/// Validate a `SANDBOX_RUNTIME` value. Case-sensitive on purpose: a typo
/// must fail loudly at startup, not be silently normalized.
pub fn validate(value: &str) -> Result<&'static str, String> {
    match value.trim() {
        RUNTIME_RUNC => Ok(RUNTIME_RUNC),
        RUNTIME_RUNSC => Ok(RUNTIME_RUNSC),
        other => Err(format!(
            "SANDBOX_RUNTIME must be 'runc' or 'runsc' (got {other:?}) — \
             see docs/SECURITY.md for the isolation tiers"
        )),
    }
}

/// Runtimes registered with the Docker daemon, parsed from
/// `docker info --format '{{json .Runtimes}}'` (keys of the runtimes map).
pub fn registered_runtimes(docker_bin: &str) -> Result<Vec<String>, String> {
    let out = std::process::Command::new(docker_bin)
        .args(["info", "--format", "{{json .Runtimes}}"])
        .output()
        .map_err(|e| format!("spawn {}: {e}", docker_bin))?;
    if !out.status.success() {
        return Err(format!(
            "docker info failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() || text == "null" {
        return Ok(Vec::new());
    }
    let map: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&text)
        .map_err(|e| format!("cannot parse docker Runtimes output {text:?}: {e}"))?;
    Ok(map.keys().cloned().collect())
}

/// True when `runtime` is registered with the daemon.
pub fn is_available(docker_bin: &str, runtime: &str) -> Result<bool, String> {
    Ok(registered_runtimes(docker_bin)?
        .iter()
        .any(|r| r == runtime))
}

/// Fail-fast startup probe: the configured runtime must be registered with
/// the daemon, else the worker refuses to start (with install guidance).
pub fn probe(docker_bin: &str, runtime: &str) -> Result<(), String> {
    let registered = match registered_runtimes(docker_bin) {
        Ok(list) => list,
        Err(e) => {
            return Err(format!(
                "cannot probe the docker daemon for the {runtime} runtime: {e}"
            ));
        }
    };
    if registered.iter().any(|r| r == runtime) {
        return Ok(());
    }
    Err(missing_runtime_guidance(runtime, &registered))
}

/// The fail-fast error message: what is missing, why there is no fallback,
/// and how to install the runtime (link + commands).
fn missing_runtime_guidance(runtime: &str, registered: &[String]) -> String {
    let registered = if registered.is_empty() {
        "(daemon reported none)".to_string()
    } else {
        registered.join(", ")
    };
    let mut msg = format!(
        "SANDBOX_RUNTIME={runtime} was configured, but the Docker daemon does \
         not have the '{runtime}' runtime registered (registered runtimes: \
         {registered}).\n\
         \n\
         The worker refuses to run untrusted code on a runtime other than the \
         configured one — there is no silent fallback, because the isolation \
         tier must be explicit (docs/SECURITY.md)."
    );
    if runtime == RUNTIME_RUNSC {
        msg.push_str(
            "\n\
             \n\
             Install gVisor and register it with Docker (pick one):\n\
             \n\
               1. Debian/Ubuntu apt repository (recommended; auto-configures Docker):\n\
                    curl -fsSL https://gvisor.dev/archive.key | sudo gpg --dearmor -o /usr/share/keyrings/gvisor-archive-keyring.gpg\n\
                    echo \"deb [arch=$(dpkg --print-architecture) signed-by=/usr/share/keyrings/gvisor-archive-keyring.gpg] https://storage.googleapis.com/gvisor/releases release main\" | sudo tee /etc/apt/sources.list.d/gvisor.list\n\
                    sudo apt-get update && sudo apt-get install -y runsc\n\
             \n\
               2. Release tarball (any Linux host; pin a version, e.g. 20261207.0):\n\
                    https://storage.googleapis.com/gvisor/releases/release/<version>/<arch>/gvisor.tar.zstd\n\
                   extract runsc + gvisor-bin/ to /usr/local/bin, then:\n\
                    sudo /usr/local/bin/runsc install && sudo systemctl reload docker\n\
             \n\
             Verify afterwards: docker info --format '{{json .Runtimes}}' lists \"runsc\".\n\
             Full instructions: https://gvisor.dev/docs/user_guide/install/",
        );
    } else {
        msg.push_str(
            "\n\
             \n\
             The 'runc' runtime ships with Docker — this usually means the \
             Docker installation is misconfigured or a non-standard daemon \
             (containerd/podman) is in use. Reinstall Docker or register \
             runc with the daemon, then restart the worker.",
        );
    }
    msg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_accepts_known_runtimes() {
        assert_eq!(validate("runc").unwrap(), RUNTIME_RUNC);
        assert_eq!(validate("runsc").unwrap(), RUNTIME_RUNSC);
        // Surrounding whitespace is tolerated...
        assert_eq!(validate(" runsc ").unwrap(), RUNTIME_RUNSC);
    }

    #[test]
    fn validate_rejects_unknown_runtimes() {
        // A typo must never be silently normalized to runc.
        assert!(validate("Runc").is_err());
        assert!(validate("runsc ").is_ok()); // trimmed → ok
        assert!(validate("crun").is_err());
        assert!(validate("").is_err());
        let err = validate("kata").unwrap_err();
        assert!(err.contains("runc") && err.contains("runsc"), "got: {err}");
    }

    #[test]
    fn runsc_guidance_contains_install_instructions() {
        let msg = missing_runtime_guidance(RUNTIME_RUNSC, &["runc".to_string()]);
        assert!(msg.contains("https://gvisor.dev/docs/user_guide/install/"));
        assert!(msg.contains("runsc install"));
        assert!(msg.contains("storage.googleapis.com/gvisor/releases"));
        assert!(msg.contains("no silent fallback"));
        assert!(msg.contains("registered runtimes: runc"));
    }

    #[test]
    fn runc_guidance_explains_misconfiguration() {
        let msg = missing_runtime_guidance(RUNTIME_RUNC, &[]);
        assert!(msg.contains("misconfigured"));
        assert!(msg.contains("(daemon reported none)"));
    }
}
