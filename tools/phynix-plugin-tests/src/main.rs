//! Bots that a test script plays with. It writes one JSON object per line to stdin, such as
//! `{"id": 1, "bot": "Ann", "do": "join", "address": "127.0.0.1:25565"}`. Each gets one line back,
//! `{"id": 1, "ok": ...}` or `{"id": 1, "error": "..."}`. What happens to a bot in between comes
//! as lines with an `event`.

mod chunk;
mod commands;
mod session;
mod view;

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::mpsc::{UnboundedSender, unbounded_channel},
};

use crate::session::{Action, Output};

#[derive(Deserialize)]
struct Request {
    id: u64,
    bot: String,
    #[serde(flatten)]
    action: Action,
}

#[tokio::main]
async fn main() {
    let (lines, mut written) = unbounded_channel::<Value>();
    tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(line) = written.recv().await {
            if stdout
                .write_all(format!("{line}\n").as_bytes())
                .await
                .is_err()
            {
                break;
            }
            let _ = stdout.flush().await;
        }
    });

    let mut bots: HashMap<String, UnboundedSender<(u64, Action)>> = HashMap::new();
    let mut requests = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = requests.next_line().await {
        let request: Request = match serde_json::from_str(&line) {
            Ok(request) => request,
            Err(err) => {
                let _ =
                    lines.send(json!({"event": "bad_request", "text": format!("{err}: {line}")}));
                continue;
            }
        };
        let Request { id, bot, action } = request;
        let running = bots.get(&bot).filter(|requests| !requests.is_closed());
        let refused = if let Some(requests) = running {
            requests.send((id, action)).is_err()
        } else if let Action::Join {
            address,
            view_distance,
        } = action
        {
            let (sender, receiver) = unbounded_channel();
            bots.insert(bot.clone(), sender);
            let output = Output {
                bot,
                lines: lines.clone(),
            };
            tokio::spawn(session::run(id, address, view_distance, receiver, output));
            false
        } else {
            true
        };
        if refused {
            let _ = lines.send(json!({"id": id, "error": "This bot is not on the server"}));
        }
    }
}
