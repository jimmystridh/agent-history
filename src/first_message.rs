use agent_history_lib::{SessionLocator, Transcript};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use crate::message_format::first_nonempty_text;
use crate::session_source::SessionSource;

pub(crate) struct FirstMsgRequest {
    pub(crate) locator: SessionLocator,
}

pub(crate) struct FirstMsgResult {
    pub(crate) id: String,
    pub(crate) first_msg: Option<String>,
    pub(crate) messages: Transcript,
}

pub(crate) fn spawn_first_msg_loader(
    source: SessionSource,
) -> (Sender<FirstMsgRequest>, Receiver<FirstMsgResult>) {
    let (req_tx, req_rx) = mpsc::channel::<FirstMsgRequest>();
    let (res_tx, res_rx) = mpsc::channel::<FirstMsgResult>();
    thread::spawn(move || {
        while let Ok(req) = req_rx.recv() {
            let result = {
                let id = req.locator.id().to_string();
                match source.get_transcript_for(&req.locator) {
                    Ok(messages) => {
                        let first_msg = first_nonempty_text(&messages);
                        FirstMsgResult {
                            id,
                            first_msg,
                            messages,
                        }
                    }
                    Err(_) => FirstMsgResult {
                        id,
                        first_msg: None,
                        messages: Transcript::default(),
                    },
                }
            };
            if res_tx.send(result).is_err() {
                break;
            }
        }
    });
    (req_tx, res_rx)
}
