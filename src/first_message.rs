use agent_history_lib::{Harness, Message};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use crate::message_format::first_nonempty_text;
use crate::session_source::SessionSource;

pub(crate) struct FirstMsgRequest {
    pub(crate) id: String,
    pub(crate) file_path: String,
    pub(crate) harness: Harness,
    pub(crate) is_mission: bool,
}

pub(crate) struct FirstMsgResult {
    pub(crate) id: String,
    pub(crate) first_msg: Option<String>,
    pub(crate) messages: Vec<Message>,
}

pub(crate) fn spawn_first_msg_loader(
    source: SessionSource,
) -> (Sender<FirstMsgRequest>, Receiver<FirstMsgResult>) {
    let (req_tx, req_rx) = mpsc::channel::<FirstMsgRequest>();
    let (res_tx, res_rx) = mpsc::channel::<FirstMsgResult>();
    thread::spawn(move || {
        while let Ok(req) = req_rx.recv() {
            let file_path = PathBuf::from(&req.file_path);
            let result =
                match source.get_messages_for(req.harness, req.is_mission, &req.id, &file_path) {
                    Ok(messages) => {
                        let first_msg = first_nonempty_text(&messages);
                        FirstMsgResult {
                            id: req.id,
                            first_msg,
                            messages,
                        }
                    }
                    Err(_) => FirstMsgResult {
                        id: req.id,
                        first_msg: None,
                        messages: Vec::new(),
                    },
                };
            if res_tx.send(result).is_err() {
                break;
            }
        }
    });
    (req_tx, res_rx)
}
