#[path = "../../crates/rnote-egui/src/workspace_crypto.rs"]
mod crypto;
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
};
const TOKEN: &str = "temporary-workspace-test-token";

// CI passes the disposable Compose secret on stdin so it stays out of argv and logs.
#[test]
#[ignore = "requires an isolated Compose project with a disposable volume"]
fn packaged_workspace() {
    let phase = std::env::var("RNOTE_TEST_PHASE").unwrap();
    let mut token = String::new();
    std::io::stdin().read_line(&mut token).unwrap();
    assert_eq!(token.trim().len(), 64);
    let auth = format!("Bearer {}", token.trim());
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(std::time::Duration::from_secs(10)))
        .build()
        .into();
    let base = "http://127.0.0.1:8787/v1/";
    let path = "persistence.rnote";
    let url = format!("{base}{}", hex::encode(path));
    let key = crypto::parse(&"ad".repeat(32)).unwrap();
    let data = b"temporary encrypted snapshot";
    assert!(matches!(
        agent.get(base).call(),
        Err(ureq::Error::StatusCode(401))
    ));
    match phase.as_str() {
        "write" => {
            let mut list = agent
                .get(base)
                .header("Authorization", &auth)
                .call()
                .unwrap();
            assert_eq!(list.body_mut().read_to_string().unwrap(), "[]");
            let put = || {
                agent
                    .put(&url)
                    .header("Authorization", &auth)
                    .header("X-Revision", "0")
            };
            assert!(matches!(
                put().send(data.as_slice()),
                Err(ureq::Error::StatusCode(415))
            ));
            let sealed = crypto::seal(&key, path, 1, data.to_vec()).unwrap();
            assert_eq!(put().send(&sealed[..]).unwrap().status(), 200);
            assert!(matches!(
                put().send(&sealed[..]),
                Err(ureq::Error::StatusCode(409))
            ));
        }
        "read" => {
            let mut response = agent
                .get(&url)
                .header("Authorization", &auth)
                .call()
                .unwrap();
            assert_eq!(response.headers()["x-revision"], "1");
            let bytes = response.body_mut().read_to_vec().unwrap();
            assert_eq!(crypto::open(&key, path, 1, bytes).unwrap(), data);
        }
        _ => panic!("expected write or read"),
    }
}

struct Server(Child, String);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Server {
    fn start(dir: &std::path::Path, legacy: bool) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rnote-workspace"))
            .current_dir(dir)
            .env_remove("RNOTE_TOKEN_FILE")
            .env("RNOTE_TOKEN", TOKEN)
            .env("PORT", "0")
            .env("RNOTE_BIND", "127.0.0.1")
            .env("RNOTE_LEGACY", if legacy { "1" } else { "0" })
            .env("RNOTE_DB", "test.sqlite")
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stderr.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let addr = line
            .trim()
            .strip_prefix("Workspace listening on ")
            .expect(&line);
        Self(child, format!("http://{addr}/v1/"))
    }
    fn url(&self, path: &str) -> String {
        format!("{}{}", self.1, hex::encode(path))
    }
    fn get(&self, path: &str) -> ureq::http::Response<ureq::Body> {
        ureq::get(self.url(path))
            .header("Authorization", format!("Bearer {TOKEN}"))
            .call()
            .unwrap()
    }
    fn put(&self, path: &str, rev: Option<u64>, body: &[u8]) -> u16 {
        let mut r = ureq::put(self.url(path)).header("Authorization", format!("Bearer {TOKEN}"));
        r = if let Some(v) = rev {
            r.header("X-Revision", v.to_string())
        } else {
            r.header("X-Folder", "1")
        };
        match r.send(body) {
            Ok(r) => r.status().as_u16(),
            Err(ureq::Error::StatusCode(code)) => code,
            Err(e) => panic!("{e}"),
        }
    }
}
#[test]
fn health_probe_and_authentication() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), false);
    let port = s.1.parse::<ureq::http::Uri>().unwrap().port_u16().unwrap();
    assert!(
        Command::new(env!("CARGO_BIN_EXE_rnote-workspace"))
            .arg("--healthcheck")
            .env("PORT", port.to_string())
            .env_remove("RNOTE_TOKEN")
            .env_remove("RNOTE_TOKEN_FILE")
            .status()
            .unwrap()
            .success()
    );
    assert!(matches!(
        ureq::get(s.url(""))
            .header("Authorization", "Bearer incorrect")
            .call(),
        Err(ureq::Error::StatusCode(401))
    ));
}

#[test]
fn encrypted_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), false);
    assert!(matches!(
        ureq::get(s.url("")).call(),
        Err(ureq::Error::StatusCode(401))
    ));
    assert_eq!(s.put("Équipe", None, b""), 201);
    assert_eq!(s.put("Équipe", None, b""), 409);
    assert_eq!(s.put("missing/sub", None, b""), 404);
    let path = "Équipe/test.rnote";
    assert_eq!(s.put(path, Some(0), b"plain"), 415);
    let key = crypto::parse(&"01".repeat(32)).unwrap();
    let seal = |rev, b: &[u8]| crypto::seal(&key, path, rev, b.to_vec()).unwrap();
    assert_eq!(s.put(path, Some(0), &seal(1, b"first")), 200);
    let list: serde_json::Value =
        serde_json::from_str(&s.get("Équipe").body_mut().read_to_string().unwrap()).unwrap();
    assert_eq!(list, serde_json::json!([{"name":"test.rnote","rev":1}]));
    let results = std::thread::scope(|scope| {
        let a = scope.spawn(|| s.put(path, Some(1), &seal(2, b"alice")));
        let b = s.put(path, Some(1), &seal(2, b"bob"));
        [a.join().unwrap(), b]
    });
    assert!(matches!(results, [200, 409] | [409, 200]));
    drop(s);
    let s = Server::start(dir.path(), false);
    let mut r = s.get(path);
    assert_eq!(r.headers()["x-revision"], "2");
    let data = r.body_mut().read_to_vec().unwrap();
    let expected: &[u8] = if results[0] == 200 { b"alice" } else { b"bob" };
    assert_eq!(crypto::open(&key, path, 2, data).unwrap(), expected);
}
#[test]
fn legacy() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), true);
    assert_eq!(s.put("notes.rnote", Some(0), b"example"), 200);
    assert_eq!(
        s.get("notes.rnote").body_mut().read_to_string().unwrap(),
        "example"
    );
}

#[test]
fn randomized_folder_names() {
    use chacha20poly1305::{XNonce, aead::Generate};
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), false);
    let mut names = Vec::new();
    for _ in 0..32 {
        let name = format!("共同 Équipe 🖊 {}", hex::encode(XNonce::generate()));
        assert_eq!(s.put(&name, None, b""), 201);
        names.push(name);
    }
    names.sort();
    let list: Vec<serde_json::Value> =
        serde_json::from_str(&s.get("").body_mut().read_to_string().unwrap()).unwrap();
    assert_eq!(
        list.iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        names
    );
}
