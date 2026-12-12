//! Private one-shot protocol. No worker-supplied Decision is ever deserialized.
//! One UTF-8 line per frame, with a fixed binding and a single JSON payload.
use super::*;
use std::sync::mpsc::Sender;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
    sync::oneshot,
};

const LIMIT: usize = 64 * 1024;
pub(super) enum Request {
    Read(oneshot::Sender<Value>),
    Recheck(oneshot::Sender<bool>),
}

struct Pipe {
    binding: String,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Pipe {
    async fn send(&mut self, tag: &str, payload: &[u8]) -> Option<()> {
        let prefix = format!("{} {tag} ", self.binding);
        if prefix.len() + payload.len() + 1 > LIMIT {
            return None;
        }
        self.input.write_all(prefix.as_bytes()).await.ok()?;
        self.input.write_all(payload).await.ok()?;
        self.input.write_all(b"\n").await.ok()?;
        self.input.flush().await.ok()
    }

    async fn receive(&mut self) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        (&mut self.output)
            .take(LIMIT as u64)
            .read_until(b'\n', &mut bytes)
            .await
            .ok()?;
        if bytes.pop()? != b'\n' {
            return None;
        }
        Some(bytes)
    }
}

fn body<'a>(line: &'a [u8], binding: &str, tag: &str) -> Option<&'a [u8]> {
    line.strip_prefix(binding.as_bytes())?
        .strip_prefix(b" ")?
        .strip_prefix(tag.as_bytes())?
        .strip_prefix(b" ")
}

fn exact_snapshot(bytes: &[u8], expected: &Value) -> bool {
    // A list of pairs keeps duplicate names visible. Check every scalar
    // against the original, including casing and the type of approved.
    let Ok(pairs) = serde_json::from_slice::<Vec<(String, Value)>>(bytes) else {
        return false;
    };
    let Some(mut fields) = expected.as_object().cloned() else {
        return false;
    };
    pairs
        .into_iter()
        .all(|(key, value)| fields.remove(&key) == Some(value))
        && fields.is_empty()
}

pub(super) async fn exchange(
    input: ChildStdin,
    output: ChildStdout,
    pid: u32,
    operation: Uuid,
    decision: &Decision,
    owner: Sender<Request>,
) -> Option<Response> {
    let raw = serde_json::to_vec(decision).ok()?;
    let expected = serde_json::to_value(decision).ok()?;
    let mut pipe = Pipe {
        binding: format!("{} {operation} {pid} {}", Uuid::new_v4(), hash(&raw)),
        input,
        output: BufReader::new(output),
    };
    pipe.send("1 init", &raw).await?;
    let mut approved = None;
    for step in 0..=2 {
        let line = pipe.receive().await?;
        if let Some(bytes) = body(&line, &pipe.binding, "6 result") {
            let result = serde_json::from_slice::<Response>(bytes).ok()?;
            match result {
                Response::OwnershipRecorded { .. } if approved != Some(true) => return None,
                Response::Declined {} if approved == Some(true) => return None,
                _ => {}
            }
            // A second terminal frame, incidental output or a dangling writer
            // invalidates even a syntactically correct receipt.
            drop(pipe.input);
            return (pipe.output.read(&mut [0]).await.ok()? == 0).then_some(result);
        }
        let tag = match step {
            0 => "2 readEvidence",
            1 => "4 recheck",
            _ => return None,
        };
        if !exact_snapshot(body(&line, &pipe.binding, tag)?, &expected) {
            return None;
        }
        if step == 0 {
            let (reply, answer) = oneshot::channel();
            owner.send(Request::Read(reply)).ok()?;
            pipe.send("3 evidence", &serde_json::to_vec(&answer.await.ok()?).ok()?)
                .await?;
        } else {
            let (reply, answer) = oneshot::channel();
            owner.send(Request::Recheck(reply)).ok()?;
            let accept = answer.await.ok()?;
            approved = Some(accept);
            pipe.send("5 authority", if accept { b"true" } else { b"false" })
                .await?;
        }
    }
    None
}

#[cfg(test)]
#[test]
fn defensive_frame_parsing() {
    let snapshot = json!({"a":"exact","approved":true});
    assert!(exact_snapshot(
        br#"[["a","exact"],["approved",true]]"#,
        &snapshot
    ));
    for bytes in [
        r#"[["a","exact"],["a","exact"]]"#,
        r#"[["a","exact"],["approved",1]]"#,
        r#"[["a","different"],["approved",true]]"#,
        "{}",
        "null",
        "[",
    ] {
        assert!(!exact_snapshot(bytes.as_bytes(), &snapshot));
    }
    assert!(body(b"stale 4 recheck []", "current", "4 recheck").is_none());
    assert!(body(b"current 4 recheckExtra []", "current", "4 recheck").is_none());
}
