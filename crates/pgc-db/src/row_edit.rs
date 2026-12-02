//! Editing one row of a result set (D-076): an `UPDATE` by primary key through the
//! query tab's own session, then the row is read back by key.

use tokio_postgres::Client;

use crate::connection::bind;
use crate::query::{ServerMessage, TxStatus, Value};

/// The statements of one row edit; pgtc writes them, the values are text bind
/// parameters.
#[derive(Debug, Clone)]
pub struct RowEditRequest {
    pub key: u64,
    /// `UPDATE … SET … WHERE <pk> = …`.
    pub update: String,
    pub update_params: Vec<Option<String>>,
    /// `SELECT <columns as text> … WHERE <pk> = …`.
    pub select: String,
    pub select_params: Vec<Option<String>>,
    /// Auto commit off: `BEGIN` first when no transaction is open (D-019).
    pub auto_begin: bool,
    /// Auto rollback on error: `ROLLBACK` after an error inside a transaction.
    pub auto_rollback: bool,
}

/// How a row edit ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowEditOutcome {
    /// Updated; the row as it is now (text values).
    Updated(Vec<Value>),
    /// Updated, but the key no longer finds the row (a trigger changed or removed it).
    Gone,
    /// The `UPDATE` found no row.
    NotFound,
}

/// Answer to a [`RowEditRequest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowEdited {
    pub result: Result<RowEditOutcome, ServerMessage>,
    /// Transaction status of the session afterwards.
    pub status: TxStatus,
    /// What pgtc did on its own (`BEGIN` for auto commit off, auto rollback).
    pub notes: Vec<String>,
}

pub(crate) async fn edit_row(client: &Client, req: &RowEditRequest) -> RowEdited {
    let mut notes = Vec::new();
    let result = async {
        if req.auto_begin && TxStatus::from(client.transaction_status()) == TxStatus::Idle {
            client.batch_execute("BEGIN").await?;
            notes.push("BEGIN (auto commit is off)".to_owned());
        }
        let n = client
            .execute(&req.update, &bind(&req.update_params))
            .await?;
        if n == 0 {
            return Ok(RowEditOutcome::NotFound);
        }
        let row = client
            .query_opt(&req.select, &bind(&req.select_params))
            .await?;
        let Some(row) = row else {
            return Ok(RowEditOutcome::Gone);
        };
        let mut values: Vec<Value> = Vec::with_capacity(row.len());
        for i in 0..row.len() {
            values.push(row.try_get::<_, Option<String>>(i)?.map(Box::from));
        }
        Ok::<_, tokio_postgres::Error>(RowEditOutcome::Updated(values))
    }
    .await
    .map_err(|e| ServerMessage::from_error(&e));
    if result.is_err() {
        // the transaction status after the error is read with the next round trip
        let _ = client.simple_query("").await;
        if req.auto_rollback && TxStatus::from(client.transaction_status()) != TxStatus::Idle {
            match client.batch_execute("ROLLBACK").await {
                Ok(()) => notes.push("ROLLBACK (auto rollback on error)".to_owned()),
                Err(e) => tracing::warn!("auto rollback after a row edit: {}", crate::describe(&e)),
            }
        }
    }
    RowEdited {
        result,
        status: client.transaction_status().into(),
        notes,
    }
}
