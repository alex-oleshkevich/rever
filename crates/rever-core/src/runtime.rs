use std::{path::PathBuf, sync::Arc};

use rever_model::{Effect, Msg, State, UiMsg, update};
use tokio::{
    select,
    sync::{mpsc, oneshot, watch},
    task::spawn_blocking,
};

use crate::{keymap, settings, store};

const RESULTS_CAPACITY: usize = 64;

pub async fn run(
    mut state: State,
    state_tx: watch::Sender<Arc<State>>,
    mut ui: mpsc::UnboundedReceiver<UiMsg>,
    mut stop: oneshot::Receiver<()>,
    settings_path: PathBuf,
    layout_path: PathBuf,
    keymap_path: PathBuf,
) {
    let (results_tx, mut results) = mpsc::channel(RESULTS_CAPACITY);
    let (effects_tx, effects_rx) = mpsc::unbounded_channel();
    let effects_task = tokio::spawn(effects_task(
        settings_path,
        layout_path,
        keymap_path,
        effects_rx,
        results_tx,
    ));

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
    effects_task.await.ok();
}

async fn effects_task(
    settings_path: PathBuf,
    layout_path: PathBuf,
    keymap_path: PathBuf,
    mut effects: mpsc::UnboundedReceiver<Effect>,
    results: mpsc::Sender<Msg>,
) {
    while let Some(effect) = effects.recv().await {
        let settings_path = settings_path.clone();
        let layout_path = layout_path.clone();
        let keymap_path = keymap_path.clone();
        let msg = spawn_blocking(move || match effect {
            Effect::LoadSettings => Some(Msg::Settings(settings::load(&settings_path))),
            Effect::LoadKeymap => Some(Msg::Keymap(keymap::load(&keymap_path))),
            Effect::WriteSetting(setting) => settings::write(&settings_path, setting)
                .err()
                .map(Msg::SettingsWriteFailed),
            Effect::SaveLayout(layout) => {
                store::save_layout(&layout_path, layout);
                None
            }
        })
        .await
        .ok()
        .flatten();
        if let Some(msg) = msg {
            results.send(msg).await.ok();
        }
    }
}
