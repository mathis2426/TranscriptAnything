//! Web page sources: downloaded once, when the user adds the link to a
//! project (a user-requested download), then read locally
//! ([`ta_docs::extract_html`]). No cookie, no script, no other request
//! (images, styles); at most [`MAX_PAGE_BYTES`].

use std::io::Read;
use std::time::Duration;

use ta_core::cancel::CancelToken;

/// Largest page read.
pub const MAX_PAGE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_REDIRECTS: u32 = 5;

/// Checks a web link: `http(s)://` and a public host name (no loopback or
/// private address: the local AI engine listens on loopback).
pub fn validate_url(input: &str) -> Result<String, String> {
    let url = input.trim();
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .ok_or("lien non reconnu (il doit commencer par https://)")?;
    let host_port = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = host_port.rsplit('@').next().unwrap_or(host_port);
    let host = if let Some(v6) = host_port.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    if host.is_empty() || !host.contains(['.', ':']) {
        return Err("adresse de site invalide".into());
    }
    if is_local_host(host) {
        return Err("adresse locale refusée (seules les pages publiques sont acceptées)".into());
    }
    if url.chars().any(char::is_whitespace) {
        return Err("un lien par ligne, sans espace".into());
    }
    Ok(url.to_owned())
}

fn is_local_host(host: &str) -> bool {
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") {
        return true;
    }
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => {
            ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified()
        }
        Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Err(_) => false,
    }
}

/// Downloads a page and extracts its readable text.
pub fn fetch(url: &str, cancel: &CancelToken) -> Result<ta_docs::ExtractedDocument, String> {
    let url = validate_url(url).map_err(|e| format!("Lien refusé : {e}."))?;
    let config = ureq::Agent::config_builder()
        .tls_config(ta_models::download::https_tls_config())
        .max_redirects(MAX_REDIRECTS)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(60)))
        .user_agent("Mozilla/5.0 (compatible; TranscriptAnything)")
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let response = agent
        .get(&url)
        .header("Accept", "text/html,application/xhtml+xml,text/plain;q=0.8")
        .call()
        .map_err(|e| format!("La page n'a pas pu être téléchargée ({e})."))?;
    if cancel.is_cancelled() {
        return Err("Annulé.".into());
    }
    let status = response.status().as_u16();
    if status >= 400 {
        return Err(format!("Le site a répondu par une erreur ({status})."));
    }
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("text/html")
        .to_ascii_lowercase();
    if !(content_type.contains("html") || content_type.contains("text/plain")) {
        return Err(format!(
            "Ce lien n'est pas une page web ({}) : téléchargez le fichier et ajoutez-le au projet.",
            content_type.split(';').next().unwrap_or("")
        ));
    }
    let mut body = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(MAX_PAGE_BYTES)
        .read_to_end(&mut body)
        .map_err(|e| format!("La page n'a pas pu être lue ({e})."))?;
    let text = String::from_utf8_lossy(&body);
    let mut doc = if content_type.contains("text/plain") {
        ta_docs::extract_text(&text, false)
    } else {
        ta_docs::extract_html(&text)
    };
    doc.kind = ta_docs::DocKind::Html;
    if doc.chunks.is_empty() {
        return Err(
            "Aucun texte lisible sur cette page (elle est peut-être faite en JavaScript ou réservée aux abonnés)."
                .into(),
        );
    }
    if doc.title.is_none() {
        doc.title = Some(url.clone());
    }
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_web_links_are_accepted() {
        assert_eq!(
            validate_url(" https://example.org/a?b=c ").unwrap(),
            "https://example.org/a?b=c"
        );
        assert!(validate_url("http://blog.example.com").is_ok());
        for bad in [
            "ftp://example.org",
            "example.org",
            "https://localhost:8080/x",
            "http://127.0.0.1/",
            "http://192.168.1.2/",
            "http://[::1]/",
            "https://intranet/",
            "https://exa mple.org",
        ] {
            assert!(validate_url(bad).is_err(), "{bad}");
        }
    }
}
