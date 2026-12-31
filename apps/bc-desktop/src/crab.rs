//! The crab's text model (`bc-crab`): downloaded the first time the chat is opened, then
//! run here. Until it is ready, or if it cannot be had, the chat reads by keywords.

use std::sync::{Arc, Mutex};

use bc_crab::link::{link, Computer};
use bc_crab::pack::PACK;
use bc_crab::read::{Choice, Reader, Said, PRIORITY, USE};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::{err_chain, AppState, CmdResult};

#[derive(Default)]
pub struct CrabState {
    reader: Arc<Mutex<Option<Reader>>>,
    status: Arc<Mutex<Status>>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Status {
    #[default]
    Absent,
    Downloading {
        percent: u64,
    },
    Ready,
    Failed {
        why: String,
    },
}

fn tell(app: &AppHandle, status: &Mutex<Status>, to: Status) {
    let mut now = status.lock().unwrap();
    if *now != to {
        *now = to.clone();
        let _ = app.emit("crab-model", to);
    }
}

/// Where the model stands, starting its download when it is not here. A failed one is
/// tried again the next time this is asked.
#[tauri::command]
pub fn crab_model(app: AppHandle, state: State<'_, AppState>, crab: State<'_, CrabState>) -> Status {
    let mut now = crab.status.lock().unwrap();
    if matches!(*now, Status::Ready | Status::Downloading { .. }) {
        return now.clone();
    }
    *now = Status::Downloading { percent: 0 };
    let started = now.clone();
    drop(now);
    let (home, status, reader) = (state.home.clone(), crab.status.clone(), crab.reader.clone());
    tauri::async_runtime::spawn(async move {
        let progress = |done: u64, total: u64| {
            if total > 0 {
                tell(&app, &status, Status::Downloading { percent: (done * 100 / total).min(99) });
            }
        };
        let loaded = async {
            PACK.fetch(&home, progress).await?;
            let dir = PACK.dir(&home);
            tokio::task::spawn_blocking(move || Reader::load(&dir)).await?
        }
        .await;
        match loaded {
            Ok(model) => {
                *reader.lock().unwrap() = Some(model);
                tell(&app, &status, Status::Ready);
            }
            Err(e) => {
                crate::log(format_args!("crab model: {e:#}"));
                tell(&app, &status, Status::Failed { why: err_chain(e) });
            }
        }
    });
    started
}

/// What a typed reply means, as far as the model was asked.
#[derive(Default, Serialize)]
pub struct Read {
    r#use: Option<Said>,
    priority: Option<Said>,
    computers: Option<Choice>,
}

/// `asked` is the question on screen: "use", "priority", "computers", or "" for a message
/// that answers none, which is tried as each. `None` while the model is not ready.
#[tauri::command]
pub async fn crab_read(asked: String, reply: String, computers: Vec<Computer>, crab: State<'_, CrabState>) -> CmdResult<Option<Read>> {
    let reader = crab.reader.clone();
    tokio::task::spawn_blocking(move || {
        let mut reader = reader.lock().unwrap();
        let Some(model) = reader.as_mut() else { return Ok(None) };
        let mut read = Read::default();
        // The computers are judged when asked about, or when a phrase of the reply means one.
        if !computers.is_empty() && (asked == "computers" || !link(&reply, &computers).is_empty()) {
            read.computers = Some(model.computers(&reply, &computers)?);
        }
        if asked == "use" || asked.is_empty() {
            read.r#use = Some(model.text(USE.0, USE.1, &reply)?);
        }
        if asked == "priority" || asked.is_empty() {
            read.priority = Some(model.text(PRIORITY.0, PRIORITY.1, &reply)?);
        }
        anyhow::Ok(Some(read))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(err_chain)
}
