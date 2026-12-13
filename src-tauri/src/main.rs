#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod store;
mod transfer;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use iroh::{
    Endpoint, EndpointAddr, SecretKey,
    endpoint::{Connection, presets},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use store::Store;
use tauri::{Emitter, Manager};
use tokio::time::{sleep, timeout};
use transfer::{Job, Offer};

const ALPN: &[u8] = b"directlink/1";
const LIMIT: usize = 8 * 1024 * 1024;
const INVITE_TTL: u64 = 24 * 60 * 60;
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn token() -> String {
    B64.encode(rand::random::<[u8; 24]>())
}

#[derive(Serialize, Deserialize, Clone)]
struct Contact {
    addr: EndpointAddr,
    name: String,
}
#[derive(Serialize, Deserialize, Clone)]
struct Message {
    peer: String,
    mine: bool,
    text: String,
    time: u64,
    id: String,
}
#[derive(Default, Serialize, Deserialize)]
struct Data {
    #[serde(default)]
    relay: bool,
    secret: [u8; 32],
    contacts: HashMap<String, Contact>,
    messages: Vec<Message>,
    jobs: HashMap<String, Job>,
}
#[derive(Serialize, Deserialize)]
struct Invite {
    addr: EndpointAddr,
    token: String,
    expires: u64,
}
#[derive(Deserialize, Serialize)]
enum Request {
    Join(EndpointAddr, String),
    Ping,
    Chat(String, String),
    Offer(Offer),
    Block(String, u64),
    Done(String),
    Cancel(String),
}
#[derive(Default)]
struct Live {
    invite: Option<(String, u64)>,
    pending: HashMap<String, EndpointAddr>,
    conns: HashMap<String, Connection>,
    running: HashSet<String>,
    online: HashSet<String>,
}
struct Node {
    incoming: tokio::sync::Notify,
    ep: Endpoint,
    db: Mutex<Store>,
    live: Mutex<Live>,
    weak: std::sync::Weak<Node>,
    direct: bool,
}
type Shared = Arc<Node>;
impl Node {
    async fn start(db: Store, direct: bool) -> Result<Shared> {
        let builder = Endpoint::builder(presets::N0)
            .secret_key(SecretKey::from_bytes(&db.data.secret))
            .alpns(vec![ALPN.to_vec()]);
        let builder = if direct {
            builder
                .clear_address_lookup()
                .relay_mode(iroh::RelayMode::Disabled)
        } else {
            builder
        };
        let builder = if cfg!(test) {
            builder
        } else {
            builder.bind_addr("0.0.0.0:48576")?
        };
        let ep = builder.bind().await?;
        let n = Arc::new_cyclic(|weak| Self {
            incoming: Default::default(),
            ep,
            db: Mutex::new(db),
            live: Default::default(),
            weak: weak.clone(),
            direct,
        });
        let weak = Arc::downgrade(&n);
        let ep = n.ep.clone();
        tokio::spawn(async move {
            while let Some(incoming) = ep.accept().await {
                let weak = weak.clone();
                tokio::spawn(async move {
                    let Ok(c) = incoming.await else { return };
                    Self::serve(weak, c).await;
                });
            }
        });
        Ok(n)
    }
    // Serve streams in both directions so only one side needs an accessible UDP port.
    async fn serve(weak: std::sync::Weak<Self>, c: Connection) {
        let slots = Arc::new(tokio::sync::Semaphore::new(4));
        while let Ok((mut tx, mut rx)) = c.accept_bi().await {
            let Some(n) = weak.upgrade() else { return };
            let peer = c.remote_id().to_string();
            let permit = slots.clone().acquire_owned().await.unwrap();
            let link = c.clone();
            tokio::spawn(async move {
                let _permit = permit;
                let _ = timeout(Duration::from_secs(90), async {
                    let bytes = rx.read_to_end(LIMIT).await?;
                    let req = serde_json::from_slice(&bytes)?;
                    let body = n
                        .handle(peer.clone(), req)
                        .await
                        .unwrap_or_else(|_| b"error".to_vec());
                    if n.contact(&peer).is_ok() {
                        let mut live = n.live.lock().unwrap();
                        live.conns.insert(peer.clone(), link);
                        live.online.insert(peer);
                    }
                    tx.write_all(&body).await?;
                    tx.finish()?;
                    Ok::<_, anyhow::Error>(())
                })
                .await;
            });
        }
    }
    fn contact(&self, id: &str) -> Result<EndpointAddr> {
        Ok(self
            .db
            .lock()
            .unwrap()
            .data
            .contacts
            .get(id)
            .context("Contacto desconocido")?
            .addr
            .clone())
    }
    async fn request(&self, addr: EndpointAddr, req: Request) -> Result<Vec<u8>> {
        let id = addr.id.to_string();
        let cached = self.live.lock().unwrap().conns.get(&id).cloned();
        let result = timeout(Duration::from_secs(60), async {
            let c = match cached {
                Some(c) if c.close_reason().is_none() => c,
                _ => {
                    let c = timeout(Duration::from_secs(12), self.ep.connect(addr, ALPN)).await??;
                    tokio::spawn(Self::serve(self.weak.clone(), c.clone()));
                    self.live
                        .lock()
                        .unwrap()
                        .conns
                        .insert(id.clone(), c.clone());
                    c
                }
            };
            let (mut tx, mut rx) = c.open_bi().await?;
            tx.write_all(&serde_json::to_vec(&req)?).await?;
            tx.finish()?;
            Ok::<_, anyhow::Error>(rx.read_to_end(LIMIT).await?)
        })
        .await;
        if !matches!(result, Ok(Ok(_))) {
            self.live.lock().unwrap().conns.remove(&id);
        }
        result?
    }
    async fn rpc(&self, id: &str, req: Request) -> Result<Vec<u8>> {
        self.request(self.contact(id)?, req).await
    }
    async fn handle(&self, peer: String, req: Request) -> Result<Vec<u8>> {
        if let Request::Join(addr, t) = req {
            ensure!(addr.id.to_string() == peer, "Identidad incorrecta");
            if self.contact(&peer).is_ok() {
                return Ok(b"ok".to_vec());
            }
            let mut l = self.live.lock().unwrap();
            ensure!(
                matches!(&l.invite,Some((key,exp)) if key==&t && *exp>now()),
                "Invitación inválida"
            );
            ensure!(
                l.pending.is_empty() || l.pending.contains_key(&peer),
                "Ocupado"
            );
            if l.pending.insert(peer, addr).is_none() {
                self.incoming.notify_one();
            }
            return Ok(b"pending".to_vec());
        }
        self.contact(&peer)?;
        match req {
            Request::Ping => {}
            Request::Chat(id, text) => {
                ensure!(text.len() <= 8192 && id.len() <= 64, "Mensaje inválido");
                self.message(peer, false, id, text)?;
            }
            Request::Offer(o) => self.receive_offer(peer, o)?,
            Request::Block(id, index) => return self.block(&peer, &id, index).await,
            Request::Done(id) => self.remote_status(&peer, &id, "listo")?,
            Request::Cancel(id) => self.remote_status(&peer, &id, "cancelado")?,
            Request::Join(..) => unreachable!(),
        }
        Ok(b"ok".to_vec())
    }
    fn message(&self, peer: String, mine: bool, id: String, text: String) -> Result<()> {
        let mut db = self.db.lock().unwrap();
        if !db
            .data
            .messages
            .iter()
            .any(|m| m.peer == peer && m.id == id && m.mine == mine)
        {
            db.data.messages.push(Message {
                peer,
                mine,
                text,
                time: now(),
                id,
            });
            db.save()?;
        }
        Ok(())
    }
    fn invite(&self, external: &str) -> Result<String> {
        let mut addr = self.ep.addr();
        if !external.trim().is_empty() {
            addr = addr.with_ip_addr(
                external
                    .trim()
                    .parse()
                    .context("Usa el formato IP:puerto")?,
            );
        }
        let inv = Invite {
            addr,
            token: token(),
            expires: now() + INVITE_TTL,
        };
        let mut l = self.live.lock().unwrap();
        l.pending.clear();
        l.invite = Some((inv.token.clone(), inv.expires));
        Ok(format!(
            "directlink:{}",
            B64.encode(serde_json::to_vec(&inv)?)
        ))
    }
    fn approve(&self, id: String, name: String) -> Result<()> {
        let addr = {
            let mut l = self.live.lock().unwrap();
            ensure!(
                l.invite.as_ref().is_some_and(|i| i.1 > now()),
                "Invitación vencida"
            );
            let addr = l.pending.remove(&id).context("Solicitud inexistente")?;
            l.invite = None;
            addr
        };
        let mut db = self.db.lock().unwrap();
        db.data.contacts.insert(id, Contact { addr, name });
        db.save()
    }
    // Only a confirmed "pending" reply means the remote has a request to display.
    async fn join(&self, code: &str, name: String) -> Result<Option<String>> {
        ensure!(code.len() < 16384, "Código inválido");
        let inv: Invite = serde_json::from_slice(
            &B64.decode(
                code.trim()
                    .strip_prefix("directlink:")
                    .context("Código inválido")?,
            )?,
        )?;
        ensure!(inv.addr.id != self.ep.id(), "Este código es tuyo");
        let id = inv.addr.id.to_string();
        ensure!(now() < inv.expires, "Invitación vencida. Pide una nueva.");
        let reply = timeout(Duration::from_secs(20),self.request(
                    inv.addr.clone(),
                    Request::Join(self.ep.addr(), inv.token.clone()),
                )).await.map_err(anyhow::Error::from).and_then(|r|r)
                .context(if self.direct {
                    "El otro equipo no confirmó la solicitud. Comprueba que DirectLink esté abierto, permite UDP 48576 o activa el modo Internet en ambos equipos y genera otra invitación."
                } else {
                    "Sin respuesta. Comprueba Internet y que ambos equipos estén en modo Internet. Genera otra invitación en el equipo remoto."
                })?;
        if reply == b"ok" {
            let mut db = self.db.lock().unwrap();
            db.data.contacts.insert(
                id.clone(),
                Contact {
                    addr: inv.addr,
                    name,
                },
            );
            db.save()?;
            return Ok(Some(id));
        }
        ensure!(reply == b"pending", "Invitación rechazada o vencida");
        Ok(None)
    }
    fn view(&self) -> Value {
        let db = self.db.lock().unwrap();
        let mut live = self.live.lock().unwrap();
        if live.invite.as_ref().is_some_and(|i| i.1 <= now()) {
            live.pending.clear();
            live.invite = None;
        }
        let contacts = db
            .data
            .contacts
            .iter()
            .map(|(id, c)| json!({"id":id,"name":c.name,"online":live.online.contains(id)}))
            .collect::<Vec<_>>();
        let jobs = db.data.jobs.values().map(Job::view).collect::<Vec<_>>();
        json!({"id":self.ep.id().to_string(),"direct":self.direct,"relayNext":db.data.relay,"contacts":contacts,"pending":live.pending.keys().collect::<Vec<_>>(),"messages":db.data.messages,"jobs":jobs})
    }
    async fn run(self: Shared) {
        loop {
            let peers = self
                .db
                .lock()
                .unwrap()
                .data
                .contacts
                .keys()
                .cloned()
                .collect::<Vec<_>>();
            for id in peers {
                let n = self.clone();
                let key = format!("ping:{id}");
                if self.live.lock().unwrap().running.insert(key.clone()) {
                    tokio::spawn(async move {
                        let up = n.rpc(&id, Request::Ping).await.is_ok_and(|b| b == b"ok");
                        let mut l = n.live.lock().unwrap();
                        if up {
                            l.online.insert(id);
                        } else {
                            l.online.remove(&id);
                        }
                        l.running.remove(&key);
                    });
                }
            }
            self.schedule();
            sleep(Duration::from_secs(3)).await;
        }
    }
}

#[tauri::command]
async fn action(
    node: tauri::State<'_, Shared>,
    op: String,
    id: String,
    value: String,
) -> Result<Value, String> {
    perform(&node, &op, id, value)
        .await
        .map_err(|e| e.to_string())
}
async fn perform(n: &Shared, op: &str, id: String, value: String) -> Result<Value> {
    match op {
        "view" => return Ok(n.view()),
        "relay" => {
            let mut db = n.db.lock().unwrap();
            db.data.relay = value == "on";
            db.save()?;
        }
        "invite" => {
            if !n.direct {
                timeout(Duration::from_secs(12), n.ep.online())
                    .await
                    .context("No se pudo contactar con el relay de Iroh. Comprueba Internet.")?;
            }
            return Ok(json!(n.invite(&value)?));
        }
        "join" => return Ok(json!(n.join(&value, id).await?)),
        "approve" => n.approve(id, value)?,
        "reject" => {
            let mut l = n.live.lock().unwrap();
            l.pending.clear();
            l.invite = None;
        }
        "chat" => {
            ensure!(
                !value.trim().is_empty() && value.len() <= 8192,
                "Mensaje vacío o demasiado largo"
            );
            let key = token();
            ensure!(
                n.rpc(&id, Request::Chat(key.clone(), value.clone()))
                    .await?
                    == b"ok",
                "No entregado"
            );
            n.message(id, true, key, value)?;
        }
        "file" => n.offer(id, PathBuf::from(value)).await?,
        _ => n.control(op, &id, value)?,
    }
    Ok(Value::Null)
}
fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let dir = app.path().app_local_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let path = dir.join("local.db");
            let db = Store::open(&path, store::local_key(&path)?)?;
            let direct = !db.data.relay && std::env::var("DIRECTLINK_RELAY").as_deref() != Ok("1");
            let n = tauri::async_runtime::block_on(Node::start(db, direct))?;
            app.manage(n.clone());
            let handle = app.handle().clone();
            let receiver = n.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    receiver.incoming.notified().await;
                    if let Some(w) = handle.get_webview_window("main") {
                        let _ = w.show();
                        let _ = w.unminimize();
                        let _ =
                            w.request_user_attention(Some(tauri::UserAttentionType::Informational));
                        let _ = w.emit("incoming-request", ());
                    }
                }
            });
            tauri::async_runtime::spawn(n.run());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![action])
        .run(tauri::generate_context!())
        .expect("No se pudo iniciar DirectLink");
}
