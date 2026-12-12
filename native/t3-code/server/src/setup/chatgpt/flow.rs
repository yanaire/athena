use super::*;
use axum::{
    Router,
    http::{StatusCode, header},
    routing::get,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use tokio::net::TcpListener;

fn random() -> String {
    crate::auth::secret()
}

fn query(url: &Url) -> Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    for (k, v) in url.query_pairs() {
        ensure!(
            map.insert(k.into_owned(), v.into_owned()).is_none(),
            "Duplicate sign-in parameter"
        );
    }
    Ok(map)
}

fn callback(input: &str, expected: &str, state: &str) -> Result<BTreeMap<String, String>> {
    ensure!(input.len() <= 16384, "Callback too long");
    let link = Url::parse(input)?;
    ensure!(
        link.username().is_empty() && link.password().is_none() && link.fragment().is_none(),
        "Invalid callback"
    );
    ensure!(
        input.split('?').next() == Some(expected) && link.path() == "/auth/callback",
        "Unexpected callback address"
    );
    let params = query(&link)?;
    ensure!(
        params.get("state").is_some_and(|v| v == state)
            && (params.contains_key("code") || params.contains_key("error")),
        "Unexpected sign-in state"
    );
    Ok(params)
}

pub(crate) fn validate_input(form: &Value, input: &str) -> Result<()> {
    let q = query(&Url::parse(required(form, "url")?)?)?;
    callback(
        input,
        q.get("redirect_uri").context("Missing callback")?,
        q.get("state").context("Missing state")?,
    )?;
    Ok(())
}

pub(super) struct Flow {
    provider: Provider,
    listener: Option<TcpListener>,
    redirect: String,
    state: String,
    nonce: String,
    verifier: String,
    previous: Value,
    pub interaction: Value,
}

impl Flow {
    pub async fn begin(
        environment: &str,
        selected: &Value,
        local: bool,
        key: &str,
    ) -> Result<Self> {
        let provider = Provider::open().await?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let redirect = format!(
            "http://127.0.0.1:{}/auth/callback",
            listener.local_addr()?.port()
        );
        let (state, nonce, verifier) = (random(), random(), random());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut url = provider.authorization()?;
        let previous = if selected["redirectUri"]
            .as_str()
            .is_some_and(|s| s.starts_with("http://localhost:"))
        {
            Value::Null
        } else {
            selected.clone()
        };
        {
            url.set_query(None);
            let mut q = url.query_pairs_mut();
            if let Some(client) = previous["clientId"].as_str() {
                q.append_pair("client_id", oidc::client_id(client)?);
                if let Some(email) = previous["email"].as_str() {
                    q.append_pair("login_hint", email);
                }
                if let Some(hint) = previous["idTokenHint"].as_str() {
                    q.append_pair("id_token_hint", hint);
                }
                if previous["sharingEnabled"] == false {
                    q.append_pair("prompt", "consent");
                }
            } else {
                q.append_pair("client_id", "dynamic_agent_client")
                    .append_pair("agent_name_hint", "T3 Code");
            }
            q.append_pair("ext_agent_host_id", &format!("urn:uuid:{environment}"))
                .append_pair("response_type", "code")
                .append_pair("redirect_uri", &redirect)
                .append_pair(
                    "scope",
                    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct",
                )
                .append_pair("resource", oidc::RESOURCE)
                .append_pair("state", &state)
                .append_pair("nonce", &nonce)
                .append_pair("code_challenge_method", "S256")
                .append_pair("code_challenge", &challenge);
        }
        ensure!(url.as_str().len() <= 16384, "Sign-in link too long");
        let interaction = json!({"type":"browser","id":key,"url":url.as_str(),"requiresConsent":false,"acceptsCallback":true});
        Ok(Self {
            provider,
            listener: local.then_some(listener),
            redirect,
            state,
            nonce,
            verifier,
            previous,
            interaction,
        })
    }

    pub async fn callback(&mut self, manual: &mut mpsc::Receiver<Value>) -> Result<String> {
        let supplied = async {
            let answer = manual.recv().await.context("Sign-in stopped")?;
            Ok::<_, anyhow::Error>(required(&answer, "callback")?.to_owned())
        };
        let Some(listener) = self.listener.take() else {
            return supplied.await;
        };
        let (send, mut receive) = mpsc::channel::<String>(1);
        let expected = self.redirect.clone();
        let nonce = self.state.clone();
        let app = Router::new().route(
            "/auth/callback",
            get(move |uri: axum::http::Uri| {
                let (send, expected, nonce) = (send.clone(), expected.clone(), nonce.clone());
                async move {
                    let candidate = format!("{expected}?{}", uri.query().unwrap_or_default());
                    let headers = [
                        (header::CACHE_CONTROL, "no-store"),
                        (header::REFERRER_POLICY, "no-referrer"),
                        (
                            header::CONTENT_SECURITY_POLICY,
                            "default-src 'none'; frame-ancestors 'none'",
                        ),
                    ];
                    if callback(&candidate, &expected, &nonce).is_err() {
                        return (
                            StatusCode::BAD_REQUEST,
                            headers,
                            "This redirect does not belong to the current sign-in.",
                        );
                    }
                    let _ = send.try_send(candidate);
                    (
                        StatusCode::OK,
                        headers,
                        "Sign-in response received. Return to T3 Code to check the result.",
                    )
                }
            }),
        );
        let stop = CancellationToken::new();
        let assembled =
            axum::serve(listener, app).with_graceful_shutdown(stop.clone().cancelled_owned());
        let server = std::future::IntoFuture::into_future(assembled);
        tokio::pin!(server);
        let result = tokio::select! {
            _=&mut server=>bail!("Callback server stopped"),
            answer=supplied=>answer?,
            value=receive.recv()=>value.context("Sign-in stopped")?,
        };
        stop.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(1), server).await;
        Ok(result)
    }

    pub async fn exchange(&self, answer: &str) -> Result<Value> {
        let values = callback(answer, &self.redirect, &self.state)?;
        ensure!(!values.contains_key("error"), "Sign-in declined");
        let code = values
            .get("code")
            .filter(|c| !c.is_empty())
            .context("Missing authorization code")?;
        let returned = values.get("client_id").map(String::as_str);
        let client = oidc::client_id(
            self.previous["clientId"]
                .as_str()
                .or(returned)
                .context("Missing registration")?,
        )?;
        ensure!(
            returned.is_none_or(|v| v == client),
            "Registration mismatch"
        );
        let issued = oidc::now_ms();
        let token = self
            .provider
            .exchange(&[
                ("grant_type", "authorization_code"),
                ("client_id", client),
                ("code", code),
                ("code_verifier", &self.verifier),
                ("redirect_uri", &self.redirect),
                ("resource", oidc::RESOURCE),
            ])
            .await?;
        let identity = self
            .provider
            .verify(required(&token, "id_token")?, client, Some(&self.nonce))
            .await?;
        ensure!(
            self.previous["subject"].is_null() || self.previous["subject"] == identity["sub"],
            "Account changed"
        );
        let mut credentials = json!({"clientId":client,"idToken":token["id_token"],"issuer":oidc::ISSUER,"subject":identity["sub"],"email":identity["email"]});
        oidc::merge_tokens(&mut credentials, &token, issued)?;
        let label = self.previous["connectionLabel"]
            .as_str()
            .unwrap_or("T3 Code");
        let registration = json!({"clientId":client,"subject":identity["sub"],"email":identity["email"],"redirectUri":self.redirect,"sharingEnabled":true,"connectionLabel":label});
        Ok(json!({"credentials":credentials,"registration":registration}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn callback_is_bound_to_one_address_and_one_state() {
        let uri = "http://127.0.0.1:42346/auth/callback";
        for query in [
            "code=1",
            "state=old&code=1",
            "state=abc&state=old&code=1",
            "code=1&code=2&state=abc",
            "state=abc&code=2#test",
        ] {
            assert!(callback(&format!("{uri}?{query}"), uri, "abc").is_err());
        }
        assert!(
            callback(
                "http://localhost:42346/auth/callback?state=abc&code=1",
                uri,
                "abc"
            )
            .is_err()
        );
        assert_eq!(
            callback(&format!("{uri}?state=abc&code=1"), uri, "abc").unwrap()["code"],
            "1"
        );
    }
}
