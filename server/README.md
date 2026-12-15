# Shared Workspace for Rnote 0.15.1

Run one Node.js 24+ process per trusted group. The server uses built-in SQLite and listens on 127.0.0.1, port 8787. No npm install is needed.

From the repository root in PowerShell, run

```powershell
$env:RNOTE_TOKEN = node -p "require('node:crypto').randomBytes(32).toString('hex')"
$env:RNOTE_DB = Join-Path $HOME 'rnote-workspace.sqlite'
$env:RNOTE_TOKEN
node server/workspace.mjs
```

Keep the generated token private and reuse it on restart. The default database is workspace.sqlite in the working directory. PORT overrides the listening port. Back up the database while the server is stopped. Run `node --test server/workspace.test.mjs` to test an isolated in-memory workspace.

Open **Shared Workspace** in the application menu. Enter `http://127.0.0.1:8787` and the token. For other computers, put an HTTPS reverse proxy in front of the loopback server and use its HTTPS URL. Forward the Authorization, X-Folder and X-Revision headers and allow PUT and GET. The document limit is 128 MiB. Everyone with the token can read and write the entire workspace. Only share it with trusted collaborators.

- Enter a folder name and click **New folder**. Click folders to browse and **Up** to go back.
- Enter a document name and click **Publish as new** to upload the current tab.
- Click a document to open a separate tab. Use **Publish changes** to update its shared copy. **Ctrl+S** saves a local file.
- **Refresh** lists the latest revision. Reopen to load it. If two people edit the same revision, the second publish is rejected. Keep the edits by publishing under a new name, then reconcile the copies manually. The database holds only the latest version.
- For simultaneous drawing, one editor opens the document and hosts a live Collaboration session. That editor publishes the result. The storage server does not relay live strokes.

The client remembers the token only while connected in the running process. Disconnect before leaving a shared computer.
