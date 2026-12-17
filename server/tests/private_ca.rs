#[path = "../../crates/rnote-egui/src/workspace_tls.rs"]
mod tls;

use std::process::{Child, Command, Stdio};

struct Listener(Child);
impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn private_workspace_trust() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("openssl.cnf");
    std::fs::write(&config, "[req]\ndistinguished_name=dn\n[dn]\n").unwrap();
    let openssl = || {
        let mut cmd = Command::new("openssl");
        cmd.current_dir(dir.path()).env("OPENSSL_CONF", &config);
        cmd
    };
    for ca in ["trusted", "unrelated"] {
        assert!(
            openssl()
                .args([
                    "req",
                    "-new",
                    "-x509",
                    "-newkey",
                    "ec",
                    "-pkeyopt",
                    "ec_paramgen_curve:P-256",
                    "-nodes",
                    "-days",
                    "1",
                    "-subj",
                    &format!("/CN={ca}"),
                    "-addext",
                    "basicConstraints=critical,CA:TRUE,pathlen:0",
                    "-keyout",
                    &format!("{ca}.key"),
                    "-out",
                    &format!("{ca}.pem")
                ])
                .status()
                .unwrap()
                .success()
        );
    }
    assert!(
        openssl()
            .args([
                "req",
                "-new",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:P-256",
                "-nodes",
                "-subj",
                "/CN=localhost",
                "-keyout",
                "leaf.key",
                "-out",
                "leaf.csr"
            ])
            .status()
            .unwrap()
            .success()
    );
    std::fs::write(dir.path().join("ext"),"subjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\nbasicConstraints=critical,CA:FALSE\n").unwrap();
    assert!(
        openssl()
            .args([
                "x509",
                "-req",
                "-in",
                "leaf.csr",
                "-CA",
                "trusted.pem",
                "-CAkey",
                "trusted.key",
                "-CAcreateserial",
                "-days",
                "1",
                "-extfile",
                "ext",
                "-out",
                "leaf.pem"
            ])
            .status()
            .unwrap()
            .success()
    );
    let addr = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let _server = Listener(
        openssl()
            .args([
                "s_server",
                "-accept",
                &addr.to_string(),
                "-cert",
                "leaf.pem",
                "-key",
                "leaf.key",
                "-www",
                "-quiet",
            ])
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    for _ in 0..100 {
        if std::net::TcpStream::connect(addr).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    let url = format!("https://{addr}");
    let root = || Some(dir.path().join("trusted.pem").into_os_string());
    let origin = || Some(url.clone().into());
    assert!(
        tls::agent(&url, origin(), root())
            .unwrap()
            .get(&url)
            .call()
            .is_ok()
    );
    let unrelated = Some(dir.path().join("unrelated.pem").into_os_string());
    assert!(
        tls::agent(&url, origin(), unrelated)
            .unwrap()
            .get(&url)
            .call()
            .is_err()
    );
    let wrong = format!("https://localhost:{}", addr.port());
    assert!(tls::agent(&wrong, origin(), root()).is_err());
    assert!(
        tls::agent(&wrong, Some(wrong.clone().into()), root())
            .unwrap()
            .get(&wrong)
            .call()
            .is_err()
    );
    assert!(tls::agent(&url, origin(), None).is_err());
    assert!(tls::agent(&url, None, root()).is_err());
    let plain = format!("http://{addr}");
    assert!(tls::agent(&plain, Some(plain.clone().into()), root()).is_err());
    let bundle = dir.path().join("bundle.pem");
    let pem = std::fs::read_to_string(dir.path().join("trusted.pem")).unwrap();
    std::fs::write(&bundle, format!("{pem}\n{pem}")).unwrap();
    assert!(tls::agent(&url, origin(), Some(bundle.into_os_string())).is_err());
}
