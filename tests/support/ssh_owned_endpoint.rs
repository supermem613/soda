use super::behavior_parity::DisposableFixture;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::{self, JoinHandle};

pub struct Endpoint {
    child: OwnedChild,
    drain: Option<JoinHandle<Vec<String>>>,
    active: bool,
    pub log: PathBuf,
    pub port: u16,
    pub config: PathBuf,
    pub username: String,
}

struct OwnedChild {
    child: Option<Child>,
    active: bool,
}

impl OwnedChild {
    fn new(child: Child) -> Self {
        Self {
            child: Some(child),
            active: true,
        }
    }

    fn id(&self) -> Option<u32> {
        self.child.as_ref().map(|child| child.id())
    }

    fn stop(&mut self) -> (Result<(), String>, Result<Option<i32>, String>) {
        let Some(child) = self.child.as_mut() else {
            self.active = false;
            return (Ok(()), Ok(None));
        };
        let kill = child.kill().map_err(|error| error.to_string());
        let wait = child
            .wait()
            .map(|status| status.code())
            .map_err(|error| error.to_string());
        self.active = false;
        (kill, wait)
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if self.active {
            let _ = self.stop();
        }
    }
}

pub fn ssh_tool(name: &str) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(r"C:\Windows")
            .join("System32")
            .join("OpenSSH")
            .join(format!("{name}.exe"))
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/usr/bin").join(name)
    }
}

pub fn hide_console(command: &mut Command) {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        const DETACHED_PROCESS: u32 = 0x00000008;
        command.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    }
    #[cfg(not(windows))]
    let _ = command;
}

fn quote(path: &Path) -> String {
    format!("\"{}\"", path.display().to_string().replace('\\', "\\\\"))
}

pub fn success(output: std::process::Output, label: &str) -> std::process::Output {
    assert!(
        output.status.success(),
        "SSH_AGENT_SETUP: {label}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

pub fn helper() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("support")
        .join("ssh_agent_fixture.cjs")
}

pub fn pageant_absent() {
    let mut probe = Command::new("node");
    probe.arg(helper()).arg("--probe");
    hide_console(&mut probe);
    let output = success(
        probe
            .output()
            .expect("SSH_AGENT_SETUP: Pageant safety probe"),
        "Pageant absence",
    );
    let evidence: Value = serde_json::from_slice(&output.stdout).expect("Pageant probe JSON");
    assert_eq!(evidence, json!({"pageantAbsent": true}));
}

impl Endpoint {
    pub fn start(fixture: &DisposableFixture, bare: &Path) -> Self {
        let ssh = fixture.home.join(".ssh");
        fs::create_dir(&ssh).expect("owned SSH home");
        let host = ssh.join("host");
        let correct = ssh.join("correct");
        let wrong = ssh.join("wrong");
        for path in [&host, &correct, &wrong] {
            success(
                Command::new(ssh_tool("ssh-keygen"))
                    .args(["-q", "-t", "rsa", "-m", "PEM", "-N", "", "-f"])
                    .arg(path)
                    .output()
                    .expect("SSH_AGENT_SETUP: generate owned key"),
                "owned key generation",
            );
        }
        fs::copy(&correct, ssh.join("id_rsa")).expect("owned default key");
        fs::copy(correct.with_extension("pub"), ssh.join("id_rsa.pub"))
            .expect("owned default public key");
        let authorized = ssh.join("authorized_keys");
        fs::copy(correct.with_extension("pub"), &authorized).expect("owned authorization");
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("reserve loopback port");
        let port = listener.local_addr().expect("owned port").port();
        drop(listener);
        let public = fs::read_to_string(host.with_extension("pub")).expect("owned host public key");
        let mut fields = public.split_whitespace();
        let kind = fields.next().expect("public key kind");
        let payload = fields.next().expect("public key payload");
        let known = ssh.join("known_hosts");
        fs::write(&known, format!("[127.0.0.1]:{port} {kind} {payload}\n"))
            .expect("owned host pin");
        let empty = ssh.join("empty");
        fs::write(&empty, b"").expect("empty owned SSH config");
        let config = ssh.join("config");
        fs::write(
            &config,
            format!(
                "Host *\n  IdentityAgent none\n  IdentitiesOnly yes\n  StrictHostKeyChecking yes\n  UserKnownHostsFile {}\n  GlobalKnownHostsFile {}\n",
                quote(&known), quote(&empty)
            ),
        )
        .expect("owned key probe configuration");
        let node = success(
            Command::new("node")
                .args([
                    "-p",
                    "require('node:fs').realpathSync.native(process.execPath)",
                ])
                .output()
                .expect("resolve Node executable"),
            "resolve Node",
        );
        let node = PathBuf::from(
            String::from_utf8(node.stdout)
                .expect("UTF-8 Node path")
                .trim(),
        );
        let server_helper = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("ssh_git_server.cjs");
        let log = ssh.join("requests.ndjson");
        let server_config = ssh.join("sshd_config");
        fs::write(
            &server_config,
            format!(
                "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nPidFile {}\nAuthorizedKeysFile {}\nPubkeyAuthentication yes\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nAuthenticationMethods publickey\nStrictModes yes\nAllowAgentForwarding no\nAllowTcpForwarding no\nX11Forwarding no\nPermitTunnel no\nLogLevel VERBOSE\nForceCommand {} {} {} {} {}\n",
                quote(&host), quote(&ssh.join("sshd.pid")), quote(&authorized),
                quote(&node), quote(&server_helper), quote(bare), quote(&fixture.home), quote(&log)
            ),
        )
        .expect("owned server config");
        let mut validation = Command::new(ssh_tool("sshd"));
        validation.arg("-t").arg("-f").arg(&server_config);
        hide_console(&mut validation);
        success(
            validation.output().expect("validate owned server"),
            "owned server validation",
        );
        let mut server_command = Command::new(ssh_tool("sshd"));
        server_command
            .args(["-D", "-e", "-f"])
            .arg(&server_config)
            .current_dir(&fixture.home)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        hide_console(&mut server_command);
        let mut child = server_command.spawn().expect("start owned SSH server");
        let stderr = child.stderr.take().expect("owned server stderr");
        let mut endpoint = Self {
            child: OwnedChild::new(child),
            drain: None,
            active: true,
            log,
            port,
            config,
            username: whoami::username()
                .unwrap_or_else(|_| "unknown-user".to_owned())
                .to_lowercase(),
        };
        let mut reader = BufReader::new(stderr);
        let mut startup = Vec::new();
        loop {
            let mut line = String::new();
            assert_ne!(
                reader
                    .read_line(&mut line)
                    .expect("owned server startup log"),
                0,
                "SSH_AGENT_SETUP: server exited: {startup:?}"
            );
            let ready = line.contains(&format!("Server listening on 127.0.0.1 port {port}"));
            startup.push(line);
            if ready {
                break;
            }
        }
        endpoint.drain = Some(thread::spawn(move || {
            startup.extend(reader.lines().map(|line| line.expect("owned server log")));
            startup
        }));
        success(
            endpoint
                .probe(fixture)
                .arg("-i")
                .arg(&correct)
                .args(["-o", "IdentityAgent=none", "-o", "IdentitiesOnly=yes"])
                .arg(format!("{}@127.0.0.1", endpoint.username))
                .arg("probe")
                .output()
                .expect("owned direct SSH key probe"),
            "correct-key endpoint probe",
        );
        fs::remove_file(ssh.join("id_rsa")).expect("remove owned default private key");
        fs::remove_file(ssh.join("id_rsa.pub")).expect("remove owned default public key");
        fs::write(
            &endpoint.config,
            format!(
                "Host *\n  IdentityFile none\n  IdentitiesOnly no\n  StrictHostKeyChecking yes\n  UserKnownHostsFile {}\n  GlobalKnownHostsFile {}\n",
                quote(&known), quote(&empty)
            ),
        )
        .expect("owned agent-only configuration");
        endpoint
    }

    pub fn probe(&self, fixture: &DisposableFixture) -> Command {
        let mut command = Command::new(ssh_tool("ssh"));
        command
            .arg("-F")
            .arg(&self.config)
            .args(["-o", "BatchMode=yes", "-p"])
            .arg(self.port.to_string())
            .env("HOME", &fixture.home)
            .env("USERPROFILE", &fixture.home)
            .env("LOCALAPPDATA", &fixture.home);
        command
    }

    pub fn url(&self) -> String {
        let mut encoded = String::new();
        for byte in self.username.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                encoded.push(char::from(byte));
            } else {
                encoded.push_str(&format!("%{byte:02X}"));
            }
        }
        format!("ssh://{encoded}@127.0.0.1:{}/remote.git", self.port)
    }

    pub fn stop(&mut self) -> Value {
        let (kill, wait) = self.child.stop();
        self.active = false;
        let logs = self
            .drain
            .take()
            .map(|drain| drain.join().expect("owned server log completion"));
        assert!(
            kill.is_ok() && wait.is_ok(),
            "SSH_AGENT_SETUP: endpoint cleanup"
        );
        json!({"kill": kill, "wait": wait, "logs": logs})
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        if self.active {
            let (kill, wait) = self.child.stop();
            let logs = self.drain.take().map(|drain| drain.join());
            eprintln!("SSH_AGENT_SETUP: unwind cleanup: {kill:?} {wait:?} {logs:?}");
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn owned_endpoint_setup_failure_reaps_child() {
        let pid = AtomicU32::new(0);
        let result = catch_unwind(AssertUnwindSafe(|| {
            let mut child_command = Command::new("node");
            child_command
                .args(["-e", "setInterval(() => {}, 1000)"])
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            hide_console(&mut child_command);
            let owner = OwnedChild::new(child_command.spawn().expect("start setup-failure child"));
            pid.store(owner.id().expect("owned setup child pid"), Ordering::SeqCst);
            panic!("simulated owned endpoint setup failure");
        }));
        assert!(result.is_err());
        let pid_text = pid.load(Ordering::SeqCst).to_string();
        let output = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid_text}"), "/FO", "CSV", "/NH"])
            .output()
            .expect("query setup-failure child");
        assert!(
            !String::from_utf8_lossy(&output.stdout).contains(&pid_text),
            "owned setup child still exists after panic: pid={pid_text}"
        );
    }
}
