//! Small durable documents ancillary to the orchestration projections.
//! One SQLite transaction per edit. Idle chat windows don't reload on UI saves.
use super::*;

pub(crate) fn read(conn: &Connection, group: &str, key: &str) -> Result<Option<Value>> {
    let row = conn
        .query_row(
            "SELECT value FROM records WHERE namespace=? AND key=?",
            (group, key),
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    Ok(row.map(|s| serde_json::from_str(&s)).transpose()?)
}

pub(crate) fn put(conn: &Connection, group: &str, key: &str, value: &Value) -> Result<()> {
    conn.execute(
        "INSERT INTO records(namespace,key,value,updated) VALUES(?,?,?,?)
        ON CONFLICT(namespace,key) DO UPDATE SET value=excluded.value,updated=excluded.updated",
        params![group, key, value.to_string(), now()],
    )?;
    Ok(())
}

pub(crate) fn delete(conn: &Connection, group: &str, key: &str) -> Result<bool> {
    Ok(conn.execute(
        "DELETE FROM records WHERE namespace=? AND key=?",
        (group, key),
    )? > 0)
}

pub(crate) fn list(conn: &Connection, group: &str) -> Result<Vec<Value>> {
    let mut stmt = conn.prepare_cached(
        "SELECT value FROM records WHERE namespace=? ORDER BY updated DESC,rowid DESC",
    )?;
    let items = stmt.query_map([group], |r| r.get::<_, String>(0))?;
    items.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
}

impl Database {
    pub fn record(&self, group: &str, key: &str) -> Result<Option<Value>> {
        self.read(|db| read(db, group, key))
    }
    pub fn list(&self, group: &str) -> Result<Vec<Value>> {
        self.read(|db| list(db, group))
    }
    pub fn put(&self, group: &str, key: &str, value: &Value) -> Result<()> {
        self.edit_records(|db| put(db, group, key, value))
    }
    pub fn delete(&self, group: &str, key: &str) -> Result<bool> {
        self.edit_records(|db| delete(db, group, key))
    }
    pub fn edit_records<T>(&self, work: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let mut db = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("Database unavailable"))?;
        let tx = db.transaction()?;
        let result = work(&tx)?;
        tx.commit()?;
        self.record_changes.send_modify(|n| *n += 1);
        Ok(result)
    }
}
