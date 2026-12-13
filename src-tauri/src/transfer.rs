use super::*;
use anyhow::bail;
use tokio::{
    fs::{File, OpenOptions},
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, SeekFrom},
};
const SIZE: u64 = 4 * 1024 * 1024;
fn digest(bytes: &[u8]) -> String {
    B64.encode(blake3::hash(bytes).as_bytes())
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Offer {
    id: String,
    name: String,
    size: u64,
    hashes: Vec<String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Job {
    offer: Offer,
    peer: String,
    mine: bool,
    path: PathBuf,
    part: PathBuf,
    status: String,
    done: u64,
    notify: bool,
    error: String,
}
impl Job {
    fn new(offer: Offer, peer: String, mine: bool, path: PathBuf) -> Self {
        Self {
            offer,
            peer,
            mine,
            path,
            part: PathBuf::new(),
            status: if mine { "ofreciendo" } else { "pendiente" }.into(),
            done: 0,
            notify: false,
            error: String::new(),
        }
    }
    pub fn view(&self) -> Value {
        json!({"id":self.offer.id,"name":self.offer.name,"size":self.offer.size,"peer":self.peer,"mine":self.mine,"status":self.status,"done":self.done,"error":self.error})
    }
}
impl Node {
    pub async fn offer(&self, peer: String, path: PathBuf) -> Result<()> {
        self.contact(&peer)?;
        let mut f = File::open(&path).await?;
        let meta = f.metadata().await?;
        ensure!(meta.is_file(), "Selecciona un archivo");
        let size = meta.len();
        ensure!(
            size.div_ceil(SIZE) <= 160000,
            "El manifiesto supera el límite de esta versión"
        );
        let mut hashes = vec![];
        let mut buf = vec![0; SIZE as usize];
        for offset in (0..size).step_by(SIZE as usize) {
            let b = &mut buf[..(size - offset).min(SIZE) as usize];
            f.read_exact(b).await?;
            hashes.push(digest(b));
        }
        let id = token();
        let o = Offer {
            id: id.clone(),
            name: path
                .file_name()
                .context("Nombre inválido")?
                .to_string_lossy()
                .into(),
            size,
            hashes,
        };
        let mut db = self.db.lock().unwrap();
        db.data.jobs.insert(id, Job::new(o, peer, true, path));
        db.save()
    }
    pub fn receive_offer(&self, peer: String, o: Offer) -> Result<()> {
        ensure!(
            o.name.len() <= 1024
                && !o.name.contains(['/', '\\', ':', '\0'])
                && !matches!(o.name.as_str(), "" | "." | ".."),
            "Nombre inválido"
        );
        ensure!(
            o.id.len() == 32
                && B64.decode(&o.id)?.len() == 24
                && o.size.div_ceil(SIZE) == o.hashes.len() as u64
                && o.hashes.iter().all(|h| h.len() == 43),
            "Manifiesto inválido"
        );
        let mut db = self.db.lock().unwrap();
        if let Some(j) = db.data.jobs.get(&o.id) {
            ensure!(!j.mine && j.peer == peer, "Conflicto");
            return Ok(());
        }
        db.data
            .jobs
            .insert(o.id.clone(), Job::new(o, peer, false, PathBuf::new()));
        db.save()
    }
    pub fn remote_status(&self, peer: &str, id: &str, status: &str) -> Result<()> {
        let mut db = self.db.lock().unwrap();
        let j = db.data.jobs.get_mut(id).context("No existe")?;
        ensure!(
            j.peer == peer && (j.mine || status == "cancelado"),
            "No autorizado"
        );
        if !matches!(j.status.as_str(), "listo" | "cancelado") {
            j.status = status.into();
            if status == "listo" {
                j.done = j.offer.size;
            }
            let remove = !j.mine && !j.part.as_os_str().is_empty();
            let part = j.part.clone();
            db.save()?;
            if remove {
                let _ = std::fs::remove_file(part);
            }
        }
        Ok(())
    }
    pub async fn block(&self, peer: &str, id: &str, index: u64) -> Result<Vec<u8>> {
        let (path, len, hash) = {
            let db = self.db.lock().unwrap();
            let j = db.data.jobs.get(id).context("No existe")?;
            ensure!(
                j.peer == peer
                    && j.mine
                    && matches!(j.status.as_str(), "ofreciendo" | "enviando")
                    && index < (j.offer.hashes.len() as u64),
                "Bloque no disponible"
            );
            (
                j.path.clone(),
                (j.offer.size - index * SIZE).min(SIZE),
                j.offer.hashes[index as usize].clone(),
            )
        };
        let mut f = File::open(path).await?;
        f.seek(SeekFrom::Start(index * SIZE)).await?;
        let mut b = vec![0; len as usize];
        f.read_exact(&mut b).await?;
        ensure!(digest(&b) == hash, "El origen cambió");
        if let Some(j) = self.db.lock().unwrap().data.jobs.get_mut(id) {
            j.done = index * SIZE;
        }
        // Suffix distinguishes binary data from short control replies.
        b.push(1);
        Ok(b)
    }
    pub fn control(&self, op: &str, id: &str, path: String) -> Result<()> {
        let mut db = self.db.lock().unwrap();
        let j = db.data.jobs.get_mut(id).context("No existe")?;
        ensure!(
            !matches!(j.status.as_str(), "listo" | "cancelado"),
            "Ya finalizó"
        );
        match op {
            "accept" if j.status == "pendiente" => {
                let dest = PathBuf::from(path);
                ensure!(
                    dest.is_absolute() && !dest.try_exists()?,
                    "Elige un nombre nuevo; el destino ya existe"
                );
                let part = dest.with_file_name(format!(".directlink-{}.part", token()));
                std::fs::File::create_new(&part)?;
                j.path = dest;
                j.part = part;
                j.status = "recibiendo".into();
            }
            "pause" if j.status != "pendiente" => j.status = "pausado".into(),
            "resume" if j.status == "pausado" => {
                j.status = if j.mine { "ofreciendo" } else { "recibiendo" }.into()
            }
            "cancel" => {
                j.status = "cancelado".into();
                j.notify = true;
            }
            _ => bail!("Operación no disponible"),
        }
        j.error.clear();
        let cleanup = op == "cancel" && !j.mine && !j.part.as_os_str().is_empty();
        let part = j.part.clone();
        db.save()?;
        if cleanup {
            let _ = std::fs::remove_file(part);
        }
        Ok(())
    }
    pub fn schedule(self: &Arc<Self>) {
        let ids = self
            .db
            .lock()
            .unwrap()
            .data
            .jobs
            .iter()
            .filter(|(_, j)| {
                (j.notify || matches!(j.status.as_str(), "ofreciendo" | "recibiendo"))
                    && self.live.lock().unwrap().online.contains(&j.peer)
            })
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in ids {
            if !self.live.lock().unwrap().running.insert(id.clone()) {
                continue;
            }
            let n = self.clone();
            tokio::spawn(async move {
                if let Err(e) = n.process(&id).await {
                    let mut db = n.db.lock().unwrap();
                    if let Some(j) = db.data.jobs.get_mut(&id) {
                        j.error = e.to_string();
                    }
                }
                n.live.lock().unwrap().running.remove(&id);
            });
        }
    }
    async fn process(&self, id: &str) -> Result<()> {
        let j = self.db.lock().unwrap().data.jobs[id].clone();
        if j.status == "recibiendo" {
            return self.download(&j).await;
        }
        let req = match j.status.as_str() {
            "ofreciendo" => Request::Offer(j.offer.clone()),
            "cancelado" => Request::Cancel(id.into()),
            "listo" => Request::Done(id.into()),
            _ => return Ok(()),
        };
        ensure!(
            self.rpc(&j.peer, req).await? == b"ok",
            "Solicitud rechazada"
        );
        let mut db = self.db.lock().unwrap();
        let current = db.data.jobs.get_mut(id).unwrap();
        if current.status == j.status {
            if j.mine && j.status == "ofreciendo" {
                current.status = "enviando".into();
            }
            current.notify = false;
            current.error.clear();
            db.save()?;
        }
        Ok(())
    }
    async fn download(&self, j: &Job) -> Result<()> {
        let id = &j.offer.id;
        let mut f = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&j.part)
            .await?;
        let existing = f.metadata().await?.len();
        let mut buf = vec![0; SIZE as usize];
        for (i, hash) in j.offer.hashes.iter().enumerate() {
            if self.db.lock().unwrap().data.jobs[id].status != "recibiendo" {
                return Ok(());
            }
            let offset = i as u64 * SIZE;
            let len = (j.offer.size - offset).min(SIZE);
            // Revalidate disk contents after a restart, including writes made before a crash.
            let b = &mut buf[..len as usize];
            let valid = if existing >= offset + len {
                f.seek(SeekFrom::Start(offset)).await?;
                f.read_exact(b).await?;
                digest(b) == *hash
            } else {
                false
            };
            if !valid {
                let mut bytes = self
                    .rpc(&j.peer, Request::Block(id.clone(), i as u64))
                    .await?;
                ensure!(
                    bytes.pop() == Some(1)
                        && bytes.len() == len as usize
                        && digest(&bytes) == *hash,
                    "Bloque no disponible o dañado; reintentando"
                );
                f.seek(SeekFrom::Start(offset)).await?;
                f.write_all(&bytes).await?;
                f.flush().await?;
                f.sync_data().await?;
            }
            let mut db = self.db.lock().unwrap();
            let current = db.data.jobs.get_mut(id).unwrap();
            current.done = current.done.max(offset + len);
            if !valid {
                current.error.clear();
                db.save()?;
            }
        }
        f.set_len(j.offer.size).await?;
        f.sync_all().await?;
        drop(f);
        let mut db = self.db.lock().unwrap();
        let current = db.data.jobs.get_mut(id).unwrap();
        if current.status == "recibiendo" {
            std::fs::hard_link(&j.part, &j.path)
                .context("No se pudo publicar el archivo; verifica el destino")?;
            current.status = "listo".into();
            current.notify = true;
            current.error.clear();
            db.save()?;
            let _ = std::fs::remove_file(&j.part);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[tokio::test]
    async fn disconnect_and_reconnect_over_quic() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let a = Node::start(Store::open(&dir.path().join("a"), [7; 32])?, true).await?;
        let b = Node::start(Store::open(&dir.path().join("b"), [8; 32])?, true).await?;
        let aid = a.ep.id().to_string();
        let bid = b.ep.id().to_string();
        let denial = b
            .request(a.ep.addr(), Request::Chat(token(), "no autorizado".into()))
            .await?;
        assert_eq!(denial, b"error");
        assert!(a.db.lock().unwrap().data.messages.is_empty());
        for (from, to) in [(&a, &b), (&b, &a)] {
            from.db.lock().unwrap().data.contacts.insert(
                to.ep.id().to_string(),
                Contact {
                    addr: to.ep.addr(),
                    name: "test".into(),
                },
            );
        }
        let src = dir.path().join("original");
        let dst = dir.path().join("received");
        let original = vec![31; SIZE as usize * 3 + 99];
        fs::write(&src, &original)?;
        a.offer(bid, src).await?;
        let id =
            a.db.lock()
                .unwrap()
                .data
                .jobs
                .keys()
                .next()
                .unwrap()
                .clone();
        a.process(&id).await?;
        b.control("accept", &id, dst.to_string_lossy().into())?;
        let break_link = async {
            while b.db.lock().unwrap().data.jobs[&id].done == 0 {
                tokio::task::yield_now().await;
            }
            b.live.lock().unwrap().conns[&aid].close(0u32.into(), b"disconnect");
        };
        let (interrupted, _) = timeout(Duration::from_secs(10), async {
            tokio::join!(b.process(&id), break_link)
        })
        .await?;
        assert!(interrupted.is_err());
        assert!(!dst.exists());
        let worker = tokio::spawn(b.clone().run());
        timeout(Duration::from_secs(15), async {
            while !dst.exists() {
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await?;
        worker.abort();
        assert!(fs::read(dst)? == original);
        Ok(())
    }
    #[tokio::test]
    async fn pair_chat_restart_resume() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("b.db");
        let a = Node::start(Store::open(&tmp.path().join("a.db"), [1; 32])?, true).await?;
        let b = Node::start(Store::open(&path, [2; 32])?, true).await?;
        let aid = a.ep.id().to_string();
        let bid = b.ep.id().to_string();
        let code = a.invite("")?;
        let expiry = a.live.lock().unwrap().invite.as_ref().unwrap().1;
        assert!(expiry >= now() + 86395);
        assert!(b.join(&code, "Equipo A".into()).await?.is_none());
        timeout(Duration::from_secs(1), a.incoming.notified()).await?;
        assert_eq!(a.view()["pending"][0], bid);
        a.approve(bid.clone(), "Equipo B".into())?;
        assert_eq!(b.join(&code, "Equipo A".into()).await?, Some(aid));
        assert!(a.live.lock().unwrap().invite.is_none());
        perform(&a, "chat", bid.clone(), "mensaje privado".into()).await?;
        let src = tmp.path().join("src.bin");
        let dst = tmp.path().join("dst.bin");
        let original = vec![5; SIZE as usize + 1234];
        fs::write(&src, &original)?;
        a.offer(bid.clone(), src.clone()).await?;
        let id =
            a.db.lock()
                .unwrap()
                .data
                .jobs
                .keys()
                .next()
                .unwrap()
                .clone();
        a.process(&id).await?;
        b.control("accept", &id, dst.to_string_lossy().into())?;
        // Lose access to the last block mid-transfer.
        fs::write(&src, &original[..SIZE as usize])?;
        assert!(b.process(&id).await.is_err());
        assert_eq!(b.db.lock().unwrap().data.jobs[&id].done, SIZE);
        assert!(!dst.exists());
        b.ep.close().await;
        drop(b);
        assert!(Store::open(&path, [3; 32]).is_err());
        assert!(!String::from_utf8_lossy(&fs::read(&path)?).contains("mensaje privado"));
        let b = Node::start(Store::open(&path, [2; 32])?, true).await?;
        assert_eq!(b.ep.id().to_string(), bid);
        assert_eq!(
            b.db.lock().unwrap().data.messages[0].text,
            "mensaje privado"
        );
        // Block zero is now unavailable at the sender. Completion proves it was reused.
        let mut changed = original.clone();
        changed[0] = 99;
        fs::write(&src, changed)?;
        b.process(&id).await?;
        b.process(&id).await?;
        assert_eq!(a.db.lock().unwrap().data.jobs[&id].status, "listo");
        assert!(fs::read(dst)? == original);
        Ok(())
    }
}
