//! Consent lives on the requesting turn. Only the user's answer supplies the
//! destination and credential. Never persist that answer in command receipts.
use super::*;
use crate::{db::Projection, worker::Turn};

fn outcome(card: &Value) -> Value {
    match s(card, "linkStatus") {
        "pending" => json!({"status":"pending","turnItemId":card["id"]}),
        "linked" => {
            json!({"status":"linked","environmentId":card["linkedEnvironmentId"],"label":card["linkedLabel"],"access":card["linkedAccess"]})
        }
        "failed" => json!({"status":"failed","message":card["failure"]}),
        status => json!({"status":status}),
    }
}
pub(crate) fn ask(turn: &Turn, input: &Value, key: &str) -> Result<Value> {
    let host = &turn.host;
    ensure!(host.links_enabled(), disabled());
    ensure!(
        !(input["url"].is_string() && input["environmentId"].is_string()),
        "Specify an environment ID or URL"
    );
    let item = format!("link-request:{}", crate::digest(key));
    host.database.transaction(|db,_|{
        let mut p=Projection::load(db,&turn.thread)?;
        if let Ok(card)=p.row("turnItems",&item){return Ok(outcome(card));}
        if let Some(id)=input["environmentId"].as_str()&&let Some(link)=records::read(db,LINKS,id)?.filter(active){
            return Ok(json!({"status":"linked","environmentId":id,"label":link["label"],"access":link["access"]}));
        }
        ensure!(p.row("runs",&turn.run)?["completedAt"].is_null(),"Run ended");
        ensure!(p.rows("turnItems").iter().filter(|v|v["linkStatus"]=="pending").count()<8,"Too many pending requests");
        let mut card=json!({"type":"link_request","linkStatus":"pending","reason":s(input,"reason").chars().take(1000).collect::<String>()});
        for key in ["environmentId","hint","requestedAccess"]{
            if let Some(value)=input[key].as_str(){card[key]=json!(value.chars().take(512).collect::<String>());}
        }
        if let Some(url)=input["url"].as_str(){card["url"]=json!(origin(url)?);}
        p.item(&turn.run,&item,"waiting",card)?;
        p.save(db)?;
        Ok(outcome(p.row("turnItems",&item)?))
    })
}
pub(crate) fn cancel_pending(p: &mut Projection) -> Result<()> {
    let pending = p
        .rows("turnItems")
        .iter()
        .filter(|v| v["linkStatus"] == "pending")
        .map(|v| (s(v, "runId").to_owned(), s(v, "id").to_owned()))
        .collect::<Vec<_>>();
    for (run, key) in pending {
        p.item(&run, &key, "cancelled", json!({"linkStatus":"cancelled"}))?;
    }
    Ok(())
}
fn pending(p: &Projection, key: &str) -> Result<String> {
    let card = p
        .row("turnItems", key)
        .map_err(|_| problem("not_found", "Request not found"))?;
    ensure!(
        card["type"] == "link_request" && card["linkStatus"] == "pending",
        problem("already_answered", "Request has closed")
    );
    Ok(required(card, "runId")?.to_owned())
}
async fn decide(host: &Host, answer: &Value) -> Result<Option<Value>> {
    match s(answer, "type") {
        "decline" => Ok(None),
        "use-existing" => {
            let existing = stored(host, required(answer, "environmentId")?)?;
            ensure!(active(&existing), expired());
            Ok(Some(existing))
        }
        "link" => {
            let (primary, alternate) = rows(answer, "urls")
                .split_first()
                .context("Enter an address")?;
            let input = json!({"url":primary,"alternateUrls":alternate,"access":answer["access"],"pairingCode":answer["pairingCode"],
                "expectedEnvironmentId":answer["environmentId"],"expectedLabel":answer["label"]});
            Ok(Some(oauth::link(host, &input, true).await?))
        }
        _ => bail!("Invalid decision"),
    }
}
pub(super) async fn answer(host: &Host, input: &Value) -> Result<Value> {
    let thread = required(input, "threadId")?;
    let key = required(input, "turnItemId")?;
    let _lock = host.link_answers.lock().await;
    let run = host
        .database
        .read(|db| pending(&Projection::load(db, thread)?, key))?;
    let (fields, text) = match decide(host, &input["answer"]).await {
        Ok(Some(link)) => (
            json!({"linkStatus":"linked","linkedEnvironmentId":link["environmentId"],"linkedLabel":link["label"],"linkedAccess":link["access"]}),
            format!(
                "The user linked environment {} with {} access.",
                link["environmentId"],
                s(&link, "access")
            ),
        ),
        Ok(None) => (
            json!({"linkStatus":"declined"}),
            "The user declined the link. Do not ask again.".into(),
        ),
        Err(error) => {
            let message = error
                .downcast_ref::<Problem>()
                .map_or("Could not create the link.", |e| e.message.as_str());
            (
                json!({"linkStatus":"failed","failure":message}),
                format!("The link failed. {message}"),
            )
        }
    };
    host.database.transaction(|db,_|{
        let mut p=Projection::load(db,thread)?;
        pending(&p,key)?;
        p.item(&run,key,"completed",fields)?;
        if p.0["thread"]["archivedAt"].is_null(){
            p.enqueue(db,&json!({"messageId":format!("message:{key}"),"text":text,"attachments":[],"watchEvent":true,
                "creationSource":"server","dispatchMode":{"type":"queue_after_active"}}),&Value::Null)?;
        }
        p.save(db)
    })?;
    host.jobs.notify_one();
    Ok(Value::Null)
}
