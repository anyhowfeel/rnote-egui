# Collaboration and workspace security review

Local checks on Windows, 17 December 2026. This is a targeted review using selected areas of [OWASP ASVS 5.0.0](https://owasp.org/www-project-application-security-verification-standard/). Full ASVS coverage, independent audit and production deployment verification remain outstanding.

## Live collaboration

### Verify a peer

The desktop uses temporary Noise identities by default. Local network announcements are off. Hosts can opt in under **Device identity and privacy** before starting. This advertises the host name, session name, port, session ID and participant count. The invite stays private. Disabling announcements does not restrict the TCP listener to a single interface. Only expose the port to intended peers.

1. For repeat sessions, choose **Load or create key in system credential store** on each device. Re-enable it after restarting Rnote. The system vault protects the private key under the current user account. Its access, synchronization and backup settings apply. Linux needs an unlocked Secret Service. Reusing the key makes sessions linkable.
2. Compare the entire public key in person or through a separate authenticated channel. The QR contains only the public key. An external QR reader can display the text. On the Join tab, paste the verified host key under **Device identity and privacy**. This optional pin is stored in the local app profile and applies to all joins until changed or cleared. Protect the profile from modification. A mismatch stops the join before network access.
3. Send the invite privately. The host compares the guest public key with the expected key and checks the six-digit code with the guest before granting access. Display names are self-selected. Guest verification is manual. A saved key grants no automatic access to a new session.

### Remove access or recover

- **Revoke invite** closes unused and pending admissions. Approved keys may still reconnect with their existing permissions. Under **Approved devices**, remove the key to disconnect that device and block its return for the rest of the session. A person with a different key can still request admission with a valid invite.
- **Reset access and start fresh** ends the old session, disconnects guests and hosts the local canvas with a new temporary identity, default ten-minute single-use invite and LAN announcements off. Check for unsent changes first. Verify the replacement key with every guest independently. Copies already shared remain outside your control.
- If an endpoint was compromised, first secure it or switch to a clean device. Retire the affected credential in the system vault and replace peer pins over an independent channel. Resetting a session leaves the saved credential intact. Symmetric rekeying alone does not provide automatic post-compromise recovery. A new authenticated handshake introduces fresh ephemeral key material.

### P2P control checklist

Review criteria include the [IETF threat analysis guidelines](https://www.rfc-editor.org/rfc/rfc3552), [privacy and correlation guidance](https://www.rfc-editor.org/rfc/rfc6973), [libp2p Noise identity binding](https://github.com/libp2p/specs/blob/master/noise/README.md), [OWASP key management](https://cheatsheetseries.owasp.org/cheatsheets/Key_Management_Cheat_Sheet.html) and [Signal's break-in recovery definition](https://signal.org/docs/specifications/doubleratchet/). Rnote uses its own framing and the host relays edits to guests. The host can read or change the shared document. There is no libp2p interoperability or Signal protocol claim.

| Control | Evidence in rnote-collab | Remaining trust |
| --- | --- | --- |
| Host identity and encrypted transport | [Noise](https://noiseprotocol.org/noise.html) XX with host public key from the invite. Tests include `mitm_with_wrong_host_key_is_rejected_by_the_guest`, `replayed_and_reordered_frames_are_rejected` and `rekey_keeps_the_stream_working_in_both_directions`. | Deliver invitations privately and compare the six-digit check code on a separate authenticated channel. The host can see the shared content. |
| Admission and removal | `pending_guest_gets_no_data_until_approved`, `expired_invite_is_rejected`, `single_use_invite_burns_but_sessions_survive`, `restored_identity_and_offline_revocation` | Expiring an invitation leaves existing approvals intact. Remove the peer separately. |
| Permissions and availability | `read_only_guest_cannot_mutate_strokes_or_meta`, `spoofed_author_is_rejected_and_evicted`, `idle_unauthenticated_connections_are_capped`, `guest_frame_limit_rejects_oversized_header_before_allocating` | Limits reduce resource use. Network saturation and compromised endpoints remain possible. |

### Why the invite is long

The generator samples 26 independent symbols from a 32-character alphabet, giving 26 × 5 = 130 random bits, up from 100. This uses the [OWASP custom session identifier recommendation](https://cheatsheetseries.owasp.org/cheatsheets/Session_Management_Cheat_Sheet.html) of at least 128 bits as a benchmark. It applies to generated tokens only.

The test fixture with host 192.168.1.42, port 48210 and no display name produces 180 characters. The prefix uses six characters. The rest encodes 130 bytes of JSON in unpadded base64url, including a 43-character host key, endpoint, field names and token. Only the token contributes secret randomness. A compact encoding could save space but requires compatible decoders. Preserve the host key when changing formats.

## Shared workspace

| Control | Evidence in server/tests | Remaining trust |
| --- | --- | --- |
| Server authentication | `private_workspace_trust` uses temporary OpenSSL certificates. Accepts matching IP SAN and dedicated CA. Rejects another CA, wrong hostname, a different configured URL, HTTP, certificate bundles and partial settings. See [RFC 9525](https://www.rfc-editor.org/rfc/rfc9525.html) and [setup](README.md#restrict-trust-to-a-private-ca). | The reverse proxy sees the bearer token. Protect the client configuration and CA file. This does not authenticate individual clients. |
| Access and storage | `health_probe_and_authentication`, `encrypted_workspace`, `legacy` and `randomized_folder_names` cover authentication, folder operations, concurrent revision conflicts, restart and legacy storage. | All token holders can replace files. Restrict HTTP to the private proxy hop. Legacy mode permits plaintext. |
| Document integrity | `snapshot_round_trips` checks randomized encryption, modified ciphertext, wrong key, path and revision. | Names and sizes remain visible. A server can roll back a whole snapshot and its revision. Shared keys provide neither forward secrecy nor individual attribution. |
| Deployment | Trivy 0.77.0 passed 27 Dockerfile checks. Separate static Compose checks covered UID, loopback, read-only filesystem, capabilities, no-new-privileges, secret file, volume and CPU, memory and process limits. See [OWASP Docker guidance](https://cheatsheetseries.owasp.org/cheatsheets/Docker_Security_Cheat_Sheet.html). | TCP health verifies a listening socket only. Verify effective runtime settings, proxy TLS, backups and rotation on the deployment host. |

## Reproduce

Run from the repository root with Rust, OpenSSL 3 and Trivy available.

```sh
cargo test --locked -p rnote-collab
cargo test --locked -p rnote-egui --bin rnote collab
# Windows only, creates and deletes a disposable credential
cargo test --locked -p rnote-egui --bin rnote windows_device_store_round_trip -- --ignored
cargo test --locked -p rnote-collab --test security_tests generated_tokens -- --nocapture
cargo test --locked --manifest-path server/Cargo.toml
cargo clippy --locked --manifest-path server/Cargo.toml --all-targets -- -D warnings
trivy config server
trivy fs --scanners secret --skip-dirs server/target server
trivy fs --scanners secret crates/rnote-collab
trivy fs --scanners secret crates/rnote-egui/src
```

105 collaboration library tests and six workspace tests passed. On Windows, 147 desktop tests passed, including 18 collaboration checks. The extra credential store test passed separately. The Linux and macOS vault backends have not been tested here. The three secret scans reported no findings. The checks do not include a dependency vulnerability assessment or coverage-guided fuzzing. Randomized regression tests only cover their stated properties.

### Docker runtime

Docker Desktop with Linux Engine 29.10.2 and Compose 5.8.1 ran the scratch image locally. Inspection confirmed healthy status, UID/GID 65532, a read-only root filesystem, unprivileged mode with all capabilities dropped, no-new-privileges, loopback-only publishing, CPU/memory/PID limits, a writable named data volume and a read-only secret mount. The test token was absent from the container environment and logs.

The two phases of `packaged_workspace` passed against a disposable volume. The service returned 401 without authorization, 415 for plaintext and 409 for a stale revision. After forced container recreation, the desktop encryption module decrypted the stored snapshot and verified its contents at revision 1. The [workspace-server CI job](../.github/workflows/ci.yml) contains the reproduction steps. Use a fresh project and volume because this test writes data. The local run used loopback HTTP. The certificate tests ran separately.
