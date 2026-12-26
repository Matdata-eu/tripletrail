//! The user guide from this server (`--docs-dir`, #2064), for a server without internet access: the
//! files of the documentation site, which each release has as an archive, served at `/$/docs/`. They
//! hold no data, so they need no credentials, as the files of the web UI.

use crate::{HttpError, Reply};
use std::path::{Path, PathBuf};

/// Where the site is served, and where the web UI's documentation links then point.
pub const PATH: &str = "/$/docs";

/// Its pages ask this server only. The theme is set by a script in the page, before it is drawn.
const CSP: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' \
                   'unsafe-inline'; img-src 'self' data:; object-src 'none'; \
                   frame-ancestors 'self'; base-uri 'self'; form-action 'self'";

/// The other files, opened on their own: an SVG must not run a script as this server's page.
const FILE_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";

/// The folder of `--docs-dir`, checked: it has the site's home page.
pub fn folder(dir: &Path) -> Result<PathBuf, String> {
    let bad = |why: &str| {
        format!(
            "--docs-dir {}: {why}. It takes the folder unpacked from a release's \
             tripletrail-docs-VERSION.tar.gz",
            dir.display()
        )
    };
    let real = dir.canonicalize().map_err(|e| bad(&e.to_string()))?;
    if !real.join("index.html").is_file() {
        return Err(bad("it has no index.html"));
    }
    Ok(real)
}

/// Answers `GET /$/docs/…`: `path` is what follows, as it is in the URL.
pub(crate) fn serve(folder: &Path, url: &str, path: &[&str]) -> Result<Reply, HttpError> {
    // The home page's links are relative: they need the final slash.
    if url.split('?').next() == Some(PATH) {
        let mut reply = Reply::empty(302);
        reply.headers.push(("Location", format!("{PATH}/")));
        return Ok(reply);
    }
    let missing = || {
        HttpError(
            404,
            format!("The user guide has no such page; it starts at {PATH}/"),
        )
    };
    let (file, is_folder) = find(folder, path).ok_or_else(missing)?;
    // A folder's page has relative links too: they need the final slash as well.
    if is_folder && !url.split('?').next().is_some_and(|u| u.ends_with('/')) {
        let mut reply = Reply::empty(302);
        reply
            .headers
            .push(("Location", format!("{PATH}/{}/", path.join("/"))));
        return Ok(reply);
    }
    let bytes = std::fs::read(&file).map_err(|_| missing())?;
    let media = media_type(&file);
    let mut reply = Reply::bytes(200, media, bytes);
    let page = media.starts_with("text/html");
    let csp = if page { CSP } else { FILE_CSP };
    reply
        .headers
        .push(("Content-Security-Policy", csp.to_owned()));
    // The pages name their style and scripts with a hash; a page itself changes with a release.
    let cache = if page {
        "no-cache"
    } else {
        "public, max-age=3600"
    };
    reply.headers.push(("Cache-Control", cache.to_owned()));
    Ok(reply)
}

/// The file of `path` in `folder`: itself, a folder's `index.html`, or the page without its
/// `.html`, as docs.tripletrail.eu writes its links, and whether it is a folder's page. Nothing
/// outside the folder, by a link either.
fn find(folder: &Path, path: &[&str]) -> Option<(PathBuf, bool)> {
    let mut at = folder.to_path_buf();
    for segment in path {
        let name = crate::ogc::percent_decode(segment)?;
        // No `..`, no hidden files, and nothing a path would read as more than one name.
        if name.starts_with('.') || name.contains(['/', '\\', ':', '\0']) {
            return None;
        }
        at.push(name);
    }
    let is_folder = at.is_dir();
    if is_folder {
        at.push("index.html");
    } else if !at.is_file() {
        let mut page = at.into_os_string();
        page.push(".html");
        at = page.into();
    }
    let real = at.canonicalize().ok()?;
    (real.starts_with(folder) && real.is_file()).then_some((real, is_folder))
}

fn media_type(file: &Path) -> &'static str {
    match file.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("ttl") => "text/turtle; charset=utf-8",
        Some("txt" | "md" | "csv") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
