use super::*;
use git2::transport::{Service, SmartSubtransport, SmartSubtransportStream, Transport};
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};

impl PublicationEndpoint {
    pub(crate) fn apply_redirect_policy(
        &mut self,
        repository: &GitRepository,
    ) -> Result<(), GitRepositoryError> {
        if !self.url.split_once("://").is_some_and(|(scheme, _)| {
            scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
        }) {
            return Ok(());
        }
        let config = repository
            .native_repository()
            .config()
            .map_err(map_remote_error)?;
        self.no_redirects = match config.get_bool("soda.noRedirects") {
            Ok(enabled) => enabled,
            Err(error) if error.code() == git2::ErrorCode::NotFound => false,
            Err(error) => return Err(map_remote_error(error)),
        };
        self.id = self.transport_id(&self.url);
        Ok(())
    }

    // A lease from strict inspection must not authorize a non-strict push.
    pub(super) fn transport_id(&self, address: &str) -> Option<String> {
        let id = endpoint_id(address)?;
        if self.no_redirects {
            Some(history_and_refs::digest_to_hex(&Sha256::digest(
                format!("no-redirect:{id}").as_bytes(),
            )))
        } else {
            Some(id)
        }
    }
}

pub(super) fn configure(
    endpoint: Option<&PublicationEndpoint>,
    callbacks: &mut RemoteCallbacks<'_>,
) {
    if endpoint.is_some_and(|ep| ep.no_redirects) {
        callbacks.transport(|remote| Transport::smart(remote, true, StrictHttp));
    }
}

// libgit2's redirect setting still allows changes to the port and path.
// Keep its Git protocol and negotiation, but own every HTTP request in strict mode.
struct StrictHttp;

impl SmartSubtransport for StrictHttp {
    fn action(
        &self,
        url: &str,
        action: Service,
    ) -> Result<Box<dyn SmartSubtransportStream>, git2::Error> {
        let service = match action {
            Service::UploadPackLs | Service::UploadPack => "git-upload-pack",
            Service::ReceivePackLs | Service::ReceivePack => "git-receive-pack",
        };
        let discovery = matches!(action, Service::UploadPackLs | Service::ReceivePackLs);
        let base = url.trim_end_matches('/');
        let url = if discovery {
            format!("{base}/info/refs?service={service}")
        } else {
            format!("{base}/{service}")
        };
        Ok(Box::new(Request {
            url,
            service,
            discovery,
            body: Vec::new(),
            response: None,
        }))
    }
    fn close(&self) -> Result<(), git2::Error> {
        Ok(())
    }
}

struct Request {
    url: String,
    service: &'static str,
    discovery: bool,
    body: Vec<u8>,
    response: Option<ureq::BodyReader<'static>>,
}

impl Write for Request {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.body.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for Request {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(response) = &mut self.response {
            return response.read(buf);
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .into();
        let kind = if self.discovery {
            "advertisement"
        } else {
            "result"
        };
        let accept = format!("application/x-{}-{kind}", self.service);
        let response = if self.discovery {
            agent.get(&self.url).header("Accept", &accept).call()
        } else {
            agent
                .post(&self.url)
                .header("Accept", &accept)
                .header(
                    "Content-Type",
                    format!("application/x-{}-request", self.service),
                )
                .send(std::mem::take(&mut self.body))
        }
        .map_err(|_| io::Error::other("strict HTTP request failed"))?;
        if response.status().is_redirection() {
            return Err(io::Error::other(
                "HTTP redirect refused by soda.noRedirects",
            ));
        }
        if response.status() != 200
            || !response
                .headers()
                .get("Content-Type")
                .is_some_and(|value| value == accept.as_str())
        {
            return Err(io::Error::other(format!(
                "invalid smart HTTP response ({})",
                response.status()
            )));
        }
        self.response
            .insert(response.into_body().into_reader())
            .read(buf)
    }
}
