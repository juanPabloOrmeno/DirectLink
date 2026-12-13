use super::Data;
use aes_gcm_siv::{Aes256GcmSiv, KeyInit, aead::Aead};
use anyhow::{Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::Connection;
use std::path::Path;

pub fn local_key(path: &Path) -> Result<[u8; 32]> {
    let entry = keyring::Entry::new("local.directlink.desktop", "database-v1")?;
    match entry.get_password() {
        Ok(s) => STANDARD
            .decode(s)?
            .try_into()
            .map_err(|_| anyhow!("Clave inválida")),
        Err(keyring::Error::NoEntry) => {
            ensure!(!path.exists(), "No se encontró la clave de la base local");
            let key = rand::random::<[u8; 32]>();
            entry.set_password(&STANDARD.encode(key))?;
            Ok(key)
        }
        Err(e) => Err(e.into()),
    }
}

pub struct Store {
    db: Connection,
    cipher: Aes256GcmSiv,
    pub data: Data,
}
impl Store {
    pub fn open(path: &Path, key: [u8; 32]) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS local(id INTEGER PRIMARY KEY, value BLOB NOT NULL);",
        )?;
        let cipher = Aes256GcmSiv::new(&key.into());
        let mut s = Self {
            db,
            cipher,
            data: Data::default(),
        };
        let value =
            s.db.prepare("SELECT value FROM local WHERE id=1")?
                .query_map([], |r| r.get::<_, Vec<u8>>(0))?
                .next()
                .transpose()?;
        if let Some(v) = value {
            ensure!(v.len() >= 28, "Base local dañada");
            let plain = s
                .cipher
                .decrypt(v[..12].into(), &v[12..])
                .map_err(|_| anyhow!("No se pudo descifrar la base local"))?;
            s.data = serde_json::from_slice(&plain)?;
        } else {
            s.data.secret = rand::random();
            s.save()?;
        }
        Ok(s)
    }
    pub fn save(&self) -> Result<()> {
        let nonce = rand::random::<[u8; 12]>();
        let mut v = nonce.to_vec();
        v.extend(
            self.cipher
                .encrypt(&nonce.into(), serde_json::to_vec(&self.data)?.as_slice())
                .map_err(|_| anyhow!("Error de cifrado"))?,
        );
        self.db
            .execute("INSERT OR REPLACE INTO local VALUES(1,?)", [v])?;
        Ok(())
    }
}
