//! Native HTTP transport shared by provider and research clients.

use athena_core::{
    network::{detect_unsupported_proxy_auth, invalid_extra_ca, read_extra_ca_cert, NetworkPolicy},
    EngineError,
};
use reqwest::{header, redirect, Certificate, Client, ClientBuilder, Proxy, Response, StatusCode};
use rustls::pki_types::{pem::PemObject, CertificateDer};
use std::{error::Error, time::Duration};

pub fn build_client_builder(policy: &NetworkPolicy) -> Result<ClientBuilder, EngineError> {
    let mut builder = Client::builder()
        .no_proxy()
        .redirect(redirect::Policy::none());
    for (scheme, config) in [
        ("http", policy.http_proxy()),
        ("https", policy.https_proxy()),
    ] {
        let Some(config) = config else { continue };
        let address = config.address().clone();
        let policy = policy.clone();
        let mut proxy = Proxy::custom(move |target| {
            (target.scheme() == scheme && policy.proxy_for(target).is_some())
                .then(|| address.clone())
        });
        if let Some((user, password)) = config.basic_auth() {
            proxy = proxy.basic_auth(user, password);
        }
        builder = builder.proxy(proxy);
    }
    let mut validated_roots = rustls::RootCertStore::empty();
    for path in policy.extra_ca_cert_paths() {
        let data = read_extra_ca_cert(path)?;
        let mut certificates = CertificateDer::pem_slice_iter(&data)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| invalid_extra_ca())?;
        if certificates.is_empty() {
            certificates.push(CertificateDer::from(data));
        }
        for certificate in certificates {
            let root = Certificate::from_der(&certificate).map_err(|_| invalid_extra_ca())?;
            validated_roots
                .add(certificate)
                .map_err(|_| invalid_extra_ca())?;
            builder = builder.add_root_certificate(root);
        }
    }
    Ok(builder)
}

pub fn build_client_with_timeout(
    policy: &NetworkPolicy,
    timeout: Duration,
) -> Result<Client, EngineError> {
    build_client_builder(policy)?
        .timeout(timeout)
        .build()
        .map_err(|_| EngineError::new("network_client", "Could not create the native HTTP client."))
}

pub fn proxy_response_error(response: &Response) -> Option<EngineError> {
    if response.status() != StatusCode::PROXY_AUTHENTICATION_REQUIRED {
        return None;
    }
    response
        .headers()
        .get_all(header::PROXY_AUTHENTICATE)
        .iter()
        .find_map(|value| {
            let challenge = String::from_utf8_lossy(value.as_bytes());
            detect_unsupported_proxy_auth(response.status().as_u16(), &[&challenge])
        })
}

pub fn proxy_transport_error(error: &reqwest::Error) -> Option<EngineError> {
    // shortcut: reqwest drops CONNECT 407 headers, use the challenge once its connector exposes them.
    if error.is_connect() {
        let mut source = error.source();
        while let Some(error) = source {
            if error.to_string() == "tunnel error: proxy authorization required" {
                return Some(EngineError::new(
                    "proxy_auth_required",
                    "The proxy rejected HTTPS tunnel authentication. Its authentication scheme is unavailable.",
                ));
            }
            source = error.source();
        }
    }
    None
}
