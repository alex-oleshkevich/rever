use std::{path::PathBuf, sync::Arc};

use rever_model::{Effect, Msg, State, UiMsg, update};
use tokio::{
    select,
    sync::{mpsc, oneshot, watch},
    task::spawn_blocking,
};

use crate::settings;

const RESULTS_CAPACITY: usize = 64;

pub async fn run(
    mut state: State,
    state_tx: watch::Sender<Arc<State>>,
    mut ui: mpsc::UnboundedReceiver<UiMsg>,
    mut stop: oneshot::Receiver<()>,
    settings_path: PathBuf,
) {
    let (results_tx, mut results) = mpsc::channel(RESULTS_CAPACITY);
    let (effects_tx, effects_rx) = mpsc::unbounded_channel();
    let settings_task = tokio::spawn(settings_task(settings_path, effects_rx, results_tx));

    loop {
        let msg = select! {
            biased;
            Some(msg) = ui.recv() => Msg::Ui(msg),
            _ = &mut stop => break,
            Some(msg) = results.recv() => msg,
        };
        let effects = update(&mut state, msg);
        state_tx.send_replace(Arc::new(state.clone()));
        for effect in effects {
            effects_tx.send(effect).ok();
        }
    }

    drop(effects_tx);
    drop(results);
    settings_task.await.ok();
}

async fn settings_task(
    path: PathBuf,
    mut effects: mpsc::UnboundedReceiver<Effect>,
    results: mpsc::Sender<Msg>,
) {
    while let Some(effect) = effects.recv().await {
        let path = path.clone();
        let msg = spawn_blocking(move || match effect {
            Effect::LoadSettings => Some(Msg::Settings(settings::load(&path))),
            Effect::WriteSetting(setting) => settings::write(&path, setting)
                .err()
                .map(Msg::SettingsWriteFailed),
        })
        .await
        .ok()
        .flatten();
        if let Some(msg) = msg {
            results.send(msg).await.ok();
        }
    }
}
