//! Shared documents are opened as separate tabs. Local saves and publishing are independent.
use crate::{
    document::{Document, DocumentId},
    job::{self, Job},
};
use eframe::egui;
use futures::executor::block_on;
use rnote_engine::engine::EngineSnapshot;
use sha2::Digest;
#[path = "workspace_crypto.rs"]
mod crypto;
#[path = "workspace_tls.rs"]
mod tls;
fn key_id(key: Option<&crypto::Secret>) -> Option<[u8; 32]> {
    key.map(|k| sha2::Sha256::digest(&**k).into())
}

#[derive(Clone)]
pub struct Link {
    base: String,
    path: String,
    key_id: Option<[u8; 32]>,
    rev: u64,
}
impl Link {
    pub fn name(&self) -> &str {
        self.path
            .rsplit('/')
            .next()
            .unwrap()
            .trim_end_matches(".rnote")
    }
    pub fn location(&self) -> String {
        format!("{}/{} · v{}", self.base, self.path, self.rev)
    }
}

#[derive(serde::Deserialize)]
struct Entry {
    name: String,
    rev: u64,
}
enum Reply {
    Listing(String, Vec<Entry>),
    Loaded(Link, Box<EngineSnapshot>),
    Published(DocumentId, Link, u64),
}
#[derive(Default)]
pub struct Workspace {
    pub open: bool,
    base: String,
    token: String,
    key_input: String,
    legacy: bool,
    key: Option<crypto::Secret>,
    folder: String,
    name: String,
    entries: Vec<Entry>,
    status: String,
    pending: Option<Job<Reply>>,
    connected: bool,
}
fn endpoint(base: &str, path: &str) -> anyhow::Result<String> {
    let uri = base.parse::<ureq::http::Uri>()?;
    anyhow::ensure!(
        uri.host().is_some()
            && uri.query().is_none()
            && !base.contains('@')
            && (uri.scheme_str() == Some("https")
                || (uri.scheme_str() == Some("http")
                    && matches!(uri.host(), Some("localhost" | "127.0.0.1")))),
        "Use HTTPS or HTTP on localhost"
    );
    let encoded: String = path.bytes().map(|b| format!("{b:02x}")).collect();
    Ok(format!("{base}/v1/{encoded}"))
}
fn child(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.into()
    } else {
        format!("{folder}/{name}")
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.token.zeroize();
        self.key_input.zeroize();
    }
}
impl Workspace {
    fn connect(&mut self, ctx: &egui::Context) {
        use zeroize::Zeroize;
        self.key = if self.legacy {
            None
        } else {
            if self
                .key_input
                .trim()
                .eq_ignore_ascii_case(self.token.trim())
            {
                self.status = "Use separate access and document keys".into();
                return;
            }
            match crypto::parse(self.key_input.trim()) {
                Ok(k) => Some(k),
                Err(e) => {
                    self.status = e.to_string();
                    return;
                }
            }
        };
        self.list(ctx, String::new(), None);
        self.key_input.zeroize();
    }
    fn run(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce(ureq::Agent, String, String) -> anyhow::Result<Reply> + Send + 'static,
    ) {
        let base = self.base.trim().trim_end_matches('/').to_owned();
        self.base = base.clone();
        let auth = format!("Bearer {}", self.token.trim());
        self.status = "Working…".into();
        self.pending = Some(job::spawn(ctx, move || {
            let agent = tls::agent(
                &base,
                std::env::var_os("RNOTE_WORKSPACE_URL"),
                std::env::var_os("RNOTE_WORKSPACE_CA"),
            )?;
            work(agent, base, auth)
        }));
    }
    fn list(&mut self, ctx: &egui::Context, folder: String, create: Option<String>) {
        self.run(ctx, move |agent, base, auth| {
            if let Some(name) = create {
                let url = endpoint(&base, &child(&folder, &name))?;
                let response = agent
                    .put(url)
                    .header("Authorization", &auth)
                    .header("X-Folder", "1")
                    .send_empty()?;
                anyhow::ensure!(response.status().as_u16() == 201, "Folder creation failed");
            }
            let mut r = agent
                .get(endpoint(&base, &folder)?)
                .header("Authorization", auth)
                .call()?;
            anyhow::ensure!(r.status().as_u16() == 200, "Unexpected server response");
            let entries: Vec<Entry> =
                serde_json::from_slice(&r.body_mut().with_config().limit(4 << 20).read_to_vec()?)?;
            anyhow::ensure!(
                entries
                    .iter()
                    .all(|e| !e.name.contains('/') && !e.name.is_empty()),
                "Invalid folder listing"
            );
            Ok(Reply::Listing(folder, entries))
        });
    }
    fn download(&mut self, ctx: &egui::Context, path: String) {
        let key = self.key.clone();
        self.run(ctx, move |agent, base, auth| {
            let mut r = agent
                .get(endpoint(&base, &path)?)
                .header("Authorization", auth)
                .call()?;
            anyhow::ensure!(r.status().as_u16() == 200, "Unexpected server response");
            let rev = r
                .headers()
                .get("X-Revision")
                .ok_or_else(|| anyhow::anyhow!("Missing revision"))?
                .to_str()?
                .parse()?;
            let bytes = r
                .body_mut()
                .with_config()
                .limit((128 << 20) + 48)
                .read_to_vec()?;
            let bytes = match &key {
                Some(k) => crypto::open(k, &path, rev, bytes)?,
                None => {
                    anyhow::ensure!(
                        !bytes.starts_with(b"RNOTE-E1"),
                        "Reconnect using the document key"
                    );
                    bytes
                }
            };
            Ok(Reply::Loaded(
                Link {
                    base,
                    path,
                    rev,
                    key_id: key_id(key.as_ref()),
                },
                Box::new(block_on(EngineSnapshot::load_from_rnote_bytes(bytes))?),
            ))
        });
    }
    fn publish(&mut self, ctx: &egui::Context, doc: &Document, path: String, rev: u64) {
        let Some(engine) = doc.engine() else { return };
        let key = self.key.clone();
        let id = doc.id();
        let revision = engine.revision();
        let bytes = engine
            .engine()
            .save_as_rnote_bytes(path.rsplit('/').next().unwrap().to_string());
        self.run(ctx, move |agent, base, auth| {
            let bytes = block_on(bytes)??;
            let next = rev
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("Invalid revision"))?;
            let bytes = match &key {
                Some(k) => crypto::seal(k, &path, next, bytes)?,
                None => bytes,
            };
            let response = agent
                .put(endpoint(&base, &path)?)
                .header("Authorization", auth)
                .header("X-Revision", rev.to_string())
                .send(&bytes)?;
            anyhow::ensure!(response.status().as_u16() == 200, "Publish failed");
            Ok(Reply::Published(
                id,
                Link {
                    base,
                    path,
                    rev: next,
                    key_id: key_id(key.as_ref()),
                },
                revision,
            ))
        });
    }
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        docs: &mut [Document],
        active: usize,
    ) -> Option<(EngineSnapshot, Link)> {
        if let Some(result) = self.pending.as_ref().and_then(Job::poll) {
            self.pending = None;
            self.status.clear();
            match result {
                Ok(Reply::Listing(folder, entries)) => {
                    self.connected = true;
                    self.folder = folder;
                    self.entries = entries;
                }
                Ok(Reply::Loaded(link, snapshot)) => {
                    self.open = false;
                    return Some((*snapshot, link));
                }
                Ok(Reply::Published(id, link, revision)) => {
                    if let Some(doc) = docs.iter_mut().find(|d| d.id() == id) {
                        if doc.path.is_none()
                            && let Some(engine) = doc.engine_mut()
                        {
                            engine.mark_saved(revision);
                        }
                        doc.shared = Some(link);
                    }
                    self.list(ctx, self.folder.clone(), None);
                    self.status = "Published. Refreshing…".into();
                }
                Err(e) => {
                    self.open = true;
                    self.status=match e.downcast_ref::<ureq::Error>(){
                    Some(ureq::Error::StatusCode(409))=>"Name taken or changed by another editor. Open the latest version or publish under a new name.".into(),
                    _=>e.to_string(),
                }
                }
            }
        }
        if !self.open {
            return None;
        }
        let mut open = true;
        egui::Window::new("Shared Workspace").open(&mut open).default_width(390.).show(ctx,|ui|{
            ui.add_enabled_ui(self.pending.is_none(),|ui|{
                if !self.connected{
                    ui.label("Self-hosted Rnote server");
                    ui.add(egui::TextEdit::singleline(&mut self.base).hint_text("https://notes.example.org"));
                    ui.add(egui::TextEdit::singleline(&mut self.token).password(true).hint_text("Workspace token"));
                    ui.checkbox(&mut self.legacy,"Legacy workspace (unencrypted documents)");
                    if !self.legacy {
                        ui.add(egui::TextEdit::singleline(&mut self.key_input).password(true).hint_text("Document key (64 hex digits)"));
                        ui.weak("Keep the document key separate. Names and revisions are visible to the server.");
                    }
                    if ui.button("Connect").clicked(){self.connect(ctx)}
                    return
                }
                ui.horizontal(|ui|{
                    ui.label(&self.base);
                    if ui.button("Disconnect").clicked(){*self=Self::default();self.open=true;}
                });
                if !self.connected{return}
                ui.horizontal(|ui|{
                    if ui.add_enabled(!self.folder.is_empty(),egui::Button::new("Up")).clicked(){
                        self.list(ctx,self.folder.rsplit_once('/').map_or("",|p|p.0).into(),None);
                    }
                    if ui.button("Refresh").clicked(){self.list(ctx,self.folder.clone(),None)}
                    ui.label(format!("/{}",self.folder));
                });
                let mut clicked=None;
                egui::ScrollArea::vertical().max_height(240.).show(ui,|ui|{
                    if self.entries.is_empty(){ui.weak("Empty folder");}
                    for e in &self.entries{
                        let label=if e.rev==0{format!("{}/",e.name)}else{format!("{}   ·   v{}",e.name,e.rev)};
                        if ui.button(label).clicked(){clicked=Some((child(&self.folder,&e.name),e.rev));}
                    }
                });
                if let Some((path,rev))=clicked{
                    if rev==0{self.list(ctx,path,None)}else{self.download(ctx,path)}
                }
                ui.separator();
                let doc=&docs[active];
                ui.label(format!("Active tab · {}",doc.name()));
                if let Some(link)=&doc.shared && link.base==self.base && link.key_id==key_id(self.key.as_ref()){
                    ui.label(link.location());
                    if ui.button("Publish changes").clicked(){self.publish(ctx,doc,link.path.clone(),link.rev)}
                }
                ui.add(egui::TextEdit::singleline(&mut self.name).hint_text("New file or folder name"));
                let name=self.name.trim().to_owned();
                ui.add_enabled_ui(!name.is_empty() && !name.contains(['/', '\\']),|ui|{
                    ui.horizontal(|ui|{
                        if ui.button("New folder").clicked(){self.list(ctx,self.folder.clone(),Some(name.clone()))}
                        if ui.add_enabled(doc.engine().is_some(),egui::Button::new("Publish as new")).clicked(){
                            let name=format!("{}.rnote",name.trim_end_matches(".rnote"));
                            self.publish(ctx,doc,child(&self.folder,&name),0)
                        }
                    });
                });
                ui.weak("Publish to share a snapshot. Use Collaboration for live drawing. Ctrl+S saves locally.");
            });
            ui.label(&self.status);
        });
        self.open = open;
        None
    }
}
