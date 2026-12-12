//! Relay the peer's owner-format SSE frames without disclosing its bearer.
use super::*;

enum Subscriber<'a> {
    Rpc(&'a crate::rpc::Stream),
    Native(&'a tokio::sync::mpsc::Sender<Result<Value, String>>),
}

impl crate::Workspace {
    /// The view owns the subscription. Closing it drops the receiver, even if
    /// the server has no new events and the socket is idle.
    pub fn follow_peer(&self, input: Value) -> tokio::sync::mpsc::Receiver<Result<Value, String>> {
        let (tx, rx) = tokio::sync::mpsc::channel(2);
        let host = self.0.clone();
        tokio::spawn(async move {
            let id = s(&input, "environmentId");
            loop {
                tokio::select! {
                    _=tx.closed()=>break,
                    result=read(&host,id,"peerLinks.subscribeThread",&input,Some(Subscriber::Native(&tx)))=>{
                        if let Err(e)=result{let _=tx.send(Err(e.to_string())).await;break;}
                    }
                }
                // A peer using incremental events needs a fresh authoritative
                // projection after changes. Coalesce an active token stream.
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        });
        rx
    }
}

pub(super) async fn thread(
    host: &Host,
    method: &str,
    input: &Value,
    stream: Option<&crate::rpc::Stream>,
) -> Result<Value> {
    let id = required(input, "environmentId")?;
    let label = stored(host, id)
        .ok()
        .and_then(|l| l["label"].as_str().map(String::from));
    match read(host, id, method, input, stream.map(Subscriber::Rpc)).await {
        Err(error) => match error.downcast::<Problem>() {
            Ok(mut p) => {
                p.label = label;
                Err(p.into())
            }
            Err(_) => {
                let mut p = unreachable();
                p.label = label;
                Err(p.into())
            }
        },
        ok => ok,
    }
}

async fn read(
    host: &Host,
    id: &str,
    method: &str,
    input: &Value,
    stream: Option<Subscriber<'_>>,
) -> Result<Value> {
    let remote = resolve(host, id).await?;
    ensure!(
        remote.descriptor["capabilities"]["linkThreadStream"] == true,
        incompatible()
    );
    let thread = required(input, "threadId")?;
    let mut query = vec![("thread", thread)];
    let path = match method {
        "peerLinks.threadItem" => {
            query.push(("item", required(input, "itemId")?));
            "item"
        }
        "peerLinks.threadHistoryPage" => {
            query.push(("cursor", required(input, "cursor")?));
            "history"
        }
        _ => {
            if flag(input, "acceptCompactTurnItems") {
                query.push(("compactTurnItems", "1"));
            }
            if flag(input, "acceptDedupedBodies") {
                query.push(("dedupeBodies", "1"));
            }
            "stream"
        }
    };
    let mut records = host.database.record_changes.subscribe();
    let req = remote
        .client
        .get(format!("{}/api/links/thread/{path}", remote.base))
        .query(&query)
        .bearer_auth(&remote.token);
    let reply = tokio::time::timeout(TIMEOUT, req.send())
        .await
        .map_err(|_| unreachable())?
        .map_err(|_| unreachable())?;
    match reply.status() {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND => bail!(problem(
            "thread_not_found",
            "The linked thread could not be found."
        )),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => bail!(rejected()),
        _ => bail!(unreachable()),
    }
    remote.record(host, reply.headers())?;
    if path != "stream" {
        let v = tokio::time::timeout(TIMEOUT, events::json(reply, MAX_RESPONSE))
            .await
            .map_err(|_| unreachable())?
            .map_err(|_| incompatible())?;
        remote.check(host)?;
        return Ok(v);
    }
    let mut data = events::Events::new(reply, MAX_RESPONSE);
    let mut first = true;
    loop {
        let waiting = data.next();
        tokio::pin!(waiting);
        let timer = tokio::time::sleep(if first {
            TIMEOUT
        } else {
            Duration::from_secs(30)
        });
        tokio::pin!(timer);
        let item = loop {
            tokio::select! {
                _=host.shutdown.cancelled()=>bail!(unreachable()),
                _=&mut timer=>{
                    ensure!(!first,unreachable());
                    remote.check(host)?;
                    timer.as_mut().reset(tokio::time::Instant::now()+Duration::from_secs(30));
                }
                change=records.changed()=>{change?;remote.check(host)?;}
                value=&mut waiting=>break value.map_err(|_|unreachable())?,
            }
        };
        remote.check(host)?;
        if item["kind"] == "snapshot" {
            ensure!(item["projection"]["thread"]["id"] == thread, incompatible());
        }
        match &stream {
            Some(Subscriber::Rpc(tx)) => tx.one(item).await?,
            Some(Subscriber::Native(tx)) => match s(&item, "kind") {
                "snapshot" => tx.send(Ok(item)).await?,
                "synchronized" => continue,
                _ => return Ok(Value::Null),
            },
            None => return Ok(item),
        }
        first = false;
    }
}
