# Shared workspace

The native Rust server stores snapshots in SQLite. The updated desktop app encrypts document contents before upload. For Rnote 0.15.1 clients see **Legacy workspaces** below.

## Set up a group

Generate two independent random values, each 32 bytes encoded as 64 hex digits. Use one as the access token and one as the document key. Run this twice on a trusted client and store each result in a password manager.

```powershell
[Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(32))
```

On Linux use `openssl rand -hex 32`. Put only the access token on the server, in a one-line file. Share both values privately with the group. Use a fresh document key for every workspace. Losing it makes encrypted files unreadable.

## Docker Compose

Run from the repository root on Linux. The secret file must be readable by container UID 65532. With ordinary rootful Docker, install the token in a private directory as shown below. For rootless Docker use the corresponding mapped UID.

```sh
sudo install -d -m 0700 /etc/rnote
sudo install -o 65532 -g 65532 -m 0400 /path/to/access-token /etc/rnote/token
sudo env RNOTE_TOKEN_PATH=/etc/rnote/token docker compose -f server/compose.yaml up -d --build
```

To use the prebuilt AMD64 archive, run `sudo docker load -i rnote-workspace-linux-amd64.tar` and replace `--build` above with `--no-build --pull never`. The service runs from a read-only scratch image with no Linux capabilities, a named data volume and a loopback port. Back up the volume while stopped. Keep the token and backups out of the build context.

## Native server

Run from the repository root with a file readable only by the service account.

```powershell
$env:RNOTE_TOKEN_FILE = Join-Path $HOME 'workspace.token'
$env:RNOTE_DB = Join-Path $HOME 'workspace.sqlite'
cargo run --manifest-path server/Cargo.toml --release --locked
```

The compiled executable is in `server/target/release`. Defaults are `127.0.0.1:8787` and `workspace.sqlite`. Override with `RNOTE_BIND`, `PORT` and `RNOTE_DB`. Set exactly one of `RNOTE_TOKEN_FILE` or `RNOTE_TOKEN`.

For remote access, terminate HTTPS at a reverse proxy on the same host. Forward GET and PUT with Authorization, X-Folder and X-Revision, preserve response X-Revision, disable caching and limit request rates. Allow 128 MiB plus 48 bytes per upload. Restrict proxy logs because request paths encode document names. Keep the plain HTTP listener private.

## Restrict trust to a private CA

The updated desktop client can restrict workspace connections to one HTTPS base URL and one dedicated CA. Without these settings the client uses its normal HTTPS roots. This option only affects workspace requests. Live collaboration verifies the host key in the invitation separately.

1. Keep the dedicated CA signing key offline. Issue a short-lived server certificate with a DNS subject alternative name matching the workspace hostname (or an IP subject alternative name for an IP address) and serverAuth usage. Configure the reverse proxy with the server key and certificate chain.
2. Give each client only the public CA certificate as one PEM file. Compare `openssl x509 -in workspace-ca.pem -noout -fingerprint -sha256` with the administrator over an independent channel. Protect the file and launch configuration against replacement. No system trust store changes are needed.
3. Start a new desktop process with both settings. Enter the same URL in Shared Workspace, without a trailing slash.

```powershell
$env:RNOTE_WORKSPACE_URL = 'https://notes.example.org'
$env:RNOTE_WORKSPACE_CA = 'C:\Rnote\workspace-ca.pem'
& .\target\release\rnote.exe
```

Either setting alone blocks connections. Private mode disables environment proxies, excludes public roots and still checks the certificate name. Redirects are disabled in both modes. Renew the server certificate under the same CA before expiry. For CA replacement, coordinate a cutover and verify the replacement fingerprint independently. No online revocation check is guaranteed. If a key leaks, replace affected credentials immediately. See the [security review](SECURITY.md).

## In Rnote

Open **Shared Workspace** and enter the HTTPS address (or `http://127.0.0.1:8787` locally), access token and document key. Choose **New folder** or **Publish as new**. Click a file to open a tab. **Publish changes** updates the server copy. **Ctrl+S** saves locally. Simultaneous publishes against one revision yield one success and one conflict. Preserve the second edit under another name and reconcile manually. Use Collaboration separately for live drawing.

## Privacy and limits

- All token holders can list and replace data. All key holders can decrypt and author snapshots. The client uses XChaCha20-Poly1305 with a fresh random nonce and authenticates the path and revision. The server checks the envelope format only. It can observe names, sizes, revisions, timing and clients. It can delete data or replay an older snapshot with its original revision.
- This shared key design has no forward secrecy, device identity verification or individual revocation. It does not implement the Signal protocol. To remove an editor, create a new workspace with fresh credentials and republish trusted local copies. Previously shared copies remain accessible to former members.
- Four concurrent connections, one storage operation at a time, 10 seconds for headers, 120 seconds per connection, 2048 entries per folder and 2,097,152 SQLite pages (8 GiB at 4 KiB per page). Use a host disk quota to cover journals and backups.

## Legacy workspaces

Back up the old SQLite file before startup. Set `RNOTE_LEGACY=1` for the Node-era database and select **Legacy workspace** in the updated client. This mode stores plaintext and accepts the 0.15.1 desktop app. For migration, open and save local copies, then publish them to a new encrypted database with legacy mode off. The server records each database's mode and rejects mismatched startup settings.

## Development

Run `cargo test --locked --manifest-path server/Cargo.toml` from the repository root with OpenSSL 3 on PATH. Integration tests exercise the desktop encryption and TLS modules and launch isolated servers on ephemeral loopback ports. Test certificates are temporary.
