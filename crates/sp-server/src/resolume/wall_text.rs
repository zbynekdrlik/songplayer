//! #451: what belongs on the wall now, in words: the song's title while it is
//! to be shown, and the lyric lines. wall-bridge reads it over
//! `GET /api/v1/wall/text/ws` (`api/wall_text_ws.rs`) in the place of Arena.
//!
//! The engine decides it command by command and sends every command on one
//! channel. [`forward_commands`] folds each into the one [`WallText`] before
//! it copies it to Arena's hosts, so both learn it at the same moment, and
//! the text is there with no host set up.

use serde::Serialize;
use tokio::sync::{mpsc, watch};

use super::{ResolumeCommand, ResolumeRegistry, handlers::format_title_text};

/// The words on the wall. An empty line shows nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct WallText {
    /// The title to be shown now, `None` while none is.
    pub title: Option<String>,
    /// The line sung now, and the one after it.
    pub line: String,
    pub next_line: String,
    /// Their Slovak.
    pub line_sk: String,
    pub next_line_sk: String,
}

impl WallText {
    /// The words after `cmd`.
    fn after(&self, cmd: &ResolumeCommand) -> Self {
        let titled = |title: Option<String>| Self {
            title: title.filter(|text| !text.is_empty()),
            ..self.clone()
        };
        match cmd {
            ResolumeCommand::ShowTitle { song, artist } => {
                titled(Some(format_title_text(song, artist)))
            }
            ResolumeCommand::HideTitle => titled(None),
            ResolumeCommand::Resync { title } => titled(title.clone()),
            ResolumeCommand::ShowSubtitles {
                en,
                next_en,
                sk,
                next_sk,
                suppress_en,
            } => {
                // As Arena's clips: no English beside the video's own.
                let english = |text: &String| match suppress_en {
                    true => String::new(),
                    false => text.clone(),
                };
                Self {
                    title: self.title.clone(),
                    line: english(en),
                    next_line: english(next_en),
                    line_sk: sk.clone().unwrap_or_default(),
                    next_line_sk: next_sk.clone().unwrap_or_default(),
                }
            }
            ResolumeCommand::HideSubtitles => Self {
                title: self.title.clone(),
                ..Self::default()
            },
            ResolumeCommand::RefreshMapping => self.clone(),
        }
    }
}

/// Every command of the engine, until its channel closes: into the wall's
/// words, then to every host. Never waits for a slow host: its full queue
/// drops the command.
pub async fn forward_commands(
    hosts: Vec<mpsc::Sender<ResolumeCommand>>,
    wall: watch::Sender<WallText>,
    mut commands: mpsc::Receiver<ResolumeCommand>,
) {
    while let Some(cmd) = commands.recv().await {
        wall.send_if_modified(|text| {
            let next = text.after(&cmd);
            let changed = next != *text;
            *text = next;
            changed
        });
        for tx in &hosts {
            if let Err(e) = tx.try_send(cmd.clone()) {
                tracing::debug!(%e, "Resolume command dropped (channel full or closed)");
            }
        }
    }
}

impl ResolumeRegistry {
    /// #451: the words on the wall now, and each change of them.
    pub fn wall_text(&self) -> watch::Receiver<WallText> {
        self.wall_text.subscribe()
    }

    /// The task that takes the engine's `commands` ([`forward_commands`]).
    pub fn forward(
        &self,
        commands: mpsc::Receiver<ResolumeCommand>,
    ) -> impl Future<Output = ()> + Send + 'static {
        forward_commands(self.host_senders(), self.wall_text.clone(), commands)
    }
}

#[cfg(test)]
#[path = "wall_text_tests.rs"]
mod tests;
