use crate::ledger::{BudgetError, Spend, Unit};
use rusqlite::{Connection, TransactionBehavior, params};
use std::{
    path::Path,
    sync::{Mutex, MutexGuard},
    time::Duration,
};

pub(crate) struct Daily(Mutex<Connection>);

fn storage<T>(value: rusqlite::Result<T>) -> Result<T, BudgetError> {
    value.map_err(|_| BudgetError::Storage)
}

fn number(value: u64) -> Result<i64, BudgetError> {
    value.try_into().map_err(|_| BudgetError::Storage)
}

fn unit_key(unit: Unit) -> i64 {
    match unit {
        Unit::NanoUsd => 0,
        Unit::MicroCredit => 1,
    }
}

impl Daily {
    pub fn open(path: &Path) -> Result<Self, BudgetError> {
        let connection = storage(Connection::open(path))?;
        storage(connection.busy_timeout(Duration::from_secs(2)))?;
        storage(connection.execute_batch(
            "PRAGMA synchronous=FULL;
             CREATE TABLE IF NOT EXISTS spend_lease (
                 id INTEGER PRIMARY KEY,
                 day INTEGER NOT NULL,
                 unit INTEGER NOT NULL,
                 amount INTEGER NOT NULL CHECK(amount >= 0),
                 status INTEGER NOT NULL CHECK(status BETWEEN 0 AND 2)
             ) STRICT;
             CREATE INDEX IF NOT EXISTS spend_lease_day ON spend_lease(day, unit);
             CREATE TABLE IF NOT EXISTS spend_verified (
                 day INTEGER NOT NULL,
                 unit INTEGER NOT NULL,
                 count INTEGER NOT NULL,
                 PRIMARY KEY(day, unit)
             ) STRICT;
             CREATE TABLE IF NOT EXISTS spend_blocked (blocked INTEGER NOT NULL PRIMARY KEY) STRICT;",
        ))?;
        Ok(Self(Mutex::new(connection)))
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>, BudgetError> {
        self.0.lock().map_err(|_| BudgetError::Storage)
    }

    pub fn expire_realtime_leases(&self) -> Result<(), BudgetError> {
        // Preserve potentially billed usage from dead sessions as an estimate.
        storage(
            self.lock()?
                .execute("UPDATE spend_lease SET status=2 WHERE status=0", []),
        )?;
        Ok(())
    }

    pub fn reserve(&self, day: u64, unit: Unit, amount: u64, cap: u64) -> Result<i64, BudgetError> {
        let (day, unit, amount, cap) =
            (number(day)?, unit_key(unit), number(amount)?, number(cap)?);
        let mut connection = self.lock()?;
        let tx = storage(connection.transaction_with_behavior(TransactionBehavior::Immediate))?;
        let blocked: bool = storage(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM spend_blocked)",
            [],
            |row| row.get(0),
        ))?;
        let used: i64 = storage(tx.query_row(
            "SELECT COALESCE(SUM(amount), 0) FROM spend_lease WHERE day=?1 AND unit=?2",
            params![day, unit],
            |row| row.get(0),
        ))?;
        if blocked || used.checked_add(amount).is_none_or(|sum| sum > cap) {
            return Err(BudgetError::HardCap);
        }
        storage(tx.execute(
            "INSERT INTO spend_lease(day,unit,amount,status) VALUES (?1,?2,?3,0)",
            params![day, unit, amount],
        ))?;
        let id = tx.last_insert_rowid();
        storage(tx.commit())?;
        Ok(id)
    }

    pub fn settle(
        &self,
        id: i64,
        amount: u64,
        reported: bool,
        exceeded: bool,
    ) -> Result<(), BudgetError> {
        let mut connection = self.lock()?;
        let tx = storage(connection.transaction_with_behavior(TransactionBehavior::Immediate))?;
        let changed = if amount == 0 {
            storage(tx.execute("DELETE FROM spend_lease WHERE id=?1 AND status=0", [id]))?
        } else {
            storage(tx.execute(
                "UPDATE spend_lease SET amount=?2,status=?3 WHERE id=?1 AND status=0",
                params![id, number(amount)?, if reported { 1 } else { 2 }],
            ))?
        };
        if changed != 1 {
            return Err(BudgetError::Storage);
        }
        if exceeded {
            storage(tx.execute("INSERT OR IGNORE INTO spend_blocked VALUES (1)", []))?;
        }
        storage(tx.commit())
    }

    pub fn read(&self, day: u64, unit: Unit) -> Result<Spend, BudgetError> {
        storage(self.lock()?.query_row(
            "SELECT COALESCE(SUM(CASE WHEN status=1 THEN amount ELSE 0 END),0),
                    COALESCE(SUM(CASE WHEN status=2 THEN amount ELSE 0 END),0),
                    COALESCE(SUM(CASE WHEN status=0 THEN amount ELSE 0 END),0),
                    COALESCE((SELECT count FROM spend_verified WHERE day=?1 AND unit=?2),0)
             FROM spend_lease WHERE day=?1 AND unit=?2",
            params![number(day)?, unit_key(unit)],
            |row| {
                let count = |index| {
                    let value = row.get::<_, i64>(index)?;
                    u64::try_from(value)
                        .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(index, value))
                };
                Ok(Spend {
                    provider: count(0)?,
                    estimated: count(1)?,
                    reserved: count(2)?,
                    verified_completions: count(3)?,
                })
            },
        ))
    }

    pub fn verified(&self, day: u64, unit: Unit) -> Result<(), BudgetError> {
        storage(self.lock()?.execute(
            "INSERT INTO spend_verified VALUES(?1,?2,1)
             ON CONFLICT(day,unit) DO UPDATE SET count=count+1",
            params![number(day)?, unit_key(unit)],
        ))
        .map(|_| ())
    }
}
