pub mod credentials;
use anyhow::{Context, Result, ensure};
use ferry_core::{Job, Location, Profile};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{from_str, to_string};
use std::collections::BTreeMap;
use std::path::Path;

pub struct Store(Connection);

#[derive(Default)]
pub struct Settings {
    pub profiles: Vec<Profile>,
    pub bookmarks: Vec<Location>,
    pub jobs: Vec<Job>,
    pub dark: Option<bool>,
    pub pins: BTreeMap<String, String>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
          CREATE TABLE IF NOT EXISTS settings (name TEXT PRIMARY KEY,value TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS hosts (address TEXT PRIMARY KEY, fingerprint TEXT NOT NULL);",
        )?;
        Ok(Self(db))
    }

    fn get(&self, k: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row("SELECT value FROM settings WHERE name=?1", [k], |r| {
                r.get(0)
            })
            .optional()?)
    }
    pub fn load(&self) -> Result<Settings> {
        let mut stmt = self.0.prepare("SELECT address,fingerprint FROM hosts")?;
        let pins = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Settings {
            profiles: from_str(&self.get("profiles")?.unwrap_or_else(|| "[]".into()))?,
            bookmarks: from_str(&self.get("bookmarks")?.unwrap_or_else(|| "[]".into()))?,
            jobs: from_str(&self.get("jobs")?.unwrap_or_else(|| "[]".into()))?,
            dark: self.get("dark")?.map(|s| from_str(&s)).transpose()?,
            pins,
        })
    }
    pub fn save(
        &mut self,
        profiles: &[Profile],
        bookmarks: &[Location],
        jobs: &[Job],
        dark: bool,
    ) -> Result<()> {
        let tx = self.0.transaction()?;
        for (name, value) in [
            ("profiles", to_string(profiles)?),
            ("bookmarks", to_string(bookmarks)?),
            ("jobs", to_string(jobs)?),
            ("dark", to_string(&dark)?),
        ] {
            tx.execute("INSERT INTO settings(name,value) VALUES (?1,?2) ON CONFLICT(name) DO UPDATE SET value=excluded.value", params![name,value])?;
        }
        tx.commit().context("保存 Ferry 数据失败")
    }
    pub fn trust(&self, address: &str, fp: &str) -> Result<()> {
        self.0.execute(
            "INSERT OR IGNORE INTO hosts VALUES(?1,?2)",
            params![address, fp],
        )?;
        let pinned: String = self.0.query_row(
            "SELECT fingerprint FROM hosts WHERE address=?1",
            [address],
            |r| r.get(0),
        )?;
        ensure!(fp == pinned, "目标主机的指纹已变更，已阻止连接");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_profiles_preserve_credentials_and_identity() -> Result<()> {
        let db = Store::open(Path::new(":memory:"))?;
        let raw = r#"[{"id":"old-id","host":"test.example","user":"demo","name":"existing","group":"SSH Config","port":22,"key":"","jump":"","home":".","remember":true}]"#;
        db.0.execute(
            "INSERT INTO settings(name,value) VALUES('profiles',?1)",
            [raw],
        )?;
        let entry = &db.load()?.profiles[0];
        assert!(entry.bastion_alias.is_none() && entry.auth.is_none() && entry.remember);
        assert_eq!(entry.identity(), "old-id|demo@test.example:22||");
        Ok(())
    }

    #[test]
    fn bastion_alias_round_trips_separately_from_label() -> Result<()> {
        let mut db = Store::open(Path::new(":memory:"))?;
        let profile = Profile {
            name: "测试资产".into(),
            bastion_alias: Some("lab-jump".into()),
            ..Profile::default()
        };
        db.save(std::slice::from_ref(&profile), &[], &[], false)?;
        assert_eq!(db.load()?.profiles, [profile]);
        Ok(())
    }

    #[test]
    fn store_round_trip_and_pin() {
        let mut db = Store::open(Path::new(":memory:")).unwrap();
        let p = Profile {
            name: "dev's server".into(),
            ..Profile::default()
        };
        db.save(std::slice::from_ref(&p), &[], &[], true).unwrap();
        db.trust("host", "fp1").unwrap();
        assert!(db.trust("host", "fp2").is_err());
        let s = db.load().unwrap();
        assert_eq!(s.profiles[0], p);
        assert_eq!(s.dark, Some(true));
        assert_eq!(s.pins["host"], "fp1");
    }
}
